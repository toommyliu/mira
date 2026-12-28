use std::collections::HashMap;
use std::iter;
use std::time::{Duration, Instant};

use mira_protocol::packet::Aim;
use mira_protocol::{EntityId, MonMapId, flex};
use serde::Deserialize;
use serde_json::Value;

use crate::REPLY_TIMEOUT;
use crate::aura::{self, Actor, AuraValue};
use crate::player::{Me, Skill, SkillTarget};
use crate::room::{CombatState, Room};

pub const AUTO_ATTACK: &str = "aa";
pub const ITEM_SLOT: &str = "i1";
pub const RESPAWN_DELAY: Duration = Duration::from_secs(10);
const GLOBAL_COOLDOWN_MS: u32 = 1500;
const SKILL_GAP: Duration = Duration::from_millis(700);
const AUTO_GAP: Duration = Duration::from_millis(300);
const MIN_ONE_WAY: Duration = Duration::from_millis(20);
const AUTO_SLACK: Duration = Duration::from_millis(100);
const DISABLED_RETRY: Duration = Duration::from_millis(500);
pub const BACKOFF_STEP: Duration = Duration::from_millis(300);
const MAX_BACKOFF: Duration = Duration::from_millis(2400);
const BACKOFF_QUIET: Duration = Duration::from_secs(60);
const LAST_ACT: u8 = 250;
const DISABLING: [&str; 5] = ["stun", "stone", "paralyze", "disable", "disabled"];
const SLOW_DOWN: [&str; 3] = ["slow down", "too soon", "spamming"];

#[derive(Default)]
struct Backoff {
    extra: Duration,
    since: Option<Instant>,
}

impl Backoff {
    fn now(&self, now: Instant) -> Duration {
        let Some(since) = self.since else {
            return Duration::ZERO;
        };
        let quiet = now.saturating_duration_since(since).as_secs() / BACKOFF_QUIET.as_secs();
        let quiet = u32::try_from(quiet).unwrap_or(u32::MAX);
        self.extra
            .saturating_sub(BACKOFF_STEP.saturating_mul(quiet))
    }

    fn bump(&mut self, now: Instant) {
        self.extra = (self.now(now) + BACKOFF_STEP).min(MAX_BACKOFF);
        self.since = Some(now);
    }
}

#[derive(Default)]
pub struct Combat {
    next_act: u8,
    last_packet: Option<Instant>,
    global_from: Option<Instant>,
    item_lock: Option<Instant>,
    clocks: HashMap<String, Clock>,
    auto: Option<Auto>,
    auto_rest: Option<Instant>,
    auto_last: bool,
    backoff: Backoff,
    respawn_at: Option<Instant>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct CastStamp {
    at: Instant,
    cooldown_ms: u32,
}

#[derive(Default)]
struct Clock {
    last: Option<CastStamp>,
    shot: Shot,
}

#[derive(Default)]
enum Shot {
    #[default]
    Idle,
    Flying {
        act: u8,
        sent: Instant,
        cooldown_ms: u32,
        before: Option<CastStamp>,
    },
    Settled {
        act: u8,
        outcome: Outcome,
    },
}

impl Clock {
    fn sent(&self) -> Option<Instant> {
        match self.shot {
            Shot::Flying { sent, .. } => Some(sent),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Landed,
    Refused,
    Lost,
}

struct Auto {
    target: MonMapId,
    due: Instant,
    running: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Readiness {
    Ready,
    At(Instant),
    Casting,
    Dead,
    Disabled,
    NoMana,
    Locked,
}

#[derive(Deserialize)]
pub struct ActionResult {
    #[serde(
        rename = "actID",
        default = "unmatched",
        deserialize_with = "flex::int"
    )]
    pub act: i64,
    #[serde(rename = "cInf", default)]
    pub caster: String,
    #[serde(rename = "iRes", default = "unmatched", deserialize_with = "flex::int")]
    pub result: i64,
    #[serde(rename = "a", default)]
    pub targets: Vec<Hit>,
}

#[derive(Deserialize)]
pub struct Hit {
    #[serde(rename = "tInf", default)]
    pub target: String,
    #[serde(default)]
    pub hp: Value,
}

#[derive(Deserialize)]
pub struct SaraEntry {
    #[serde(rename = "actionResult", default)]
    pub action: Option<SaraAction>,
    #[serde(rename = "actID", default, deserialize_with = "flex::opt_int")]
    pub act: Option<i64>,
    #[serde(rename = "iRes", default, deserialize_with = "flex::opt_int")]
    pub result: Option<i64>,
}

#[derive(Deserialize)]
pub struct SaraAction {
    #[serde(rename = "actID", default, deserialize_with = "flex::opt_int")]
    pub act: Option<i64>,
    #[serde(rename = "cInf", default)]
    pub caster: String,
    #[serde(rename = "tInf", default)]
    pub target: Option<String>,
    #[serde(default)]
    pub hp: Value,
    #[serde(rename = "ct", default, deserialize_with = "flex::opt_int")]
    pub cast_time_ms: Option<u64>,
}

impl SaraEntry {
    pub fn into_result(self) -> Option<ActionResult> {
        let action = self.action?;
        let result = self.result?;
        let act = if result == 0 {
            self.act.or(action.act)?
        } else {
            action.act.or(self.act)?
        };
        let targets = action
            .target
            .into_iter()
            .map(|target| Hit {
                target,
                hp: action.hp.clone(),
            })
            .collect();
        Some(ActionResult {
            act,
            caster: action.caster,
            result,
            targets,
        })
    }

    pub fn monster_cast_time(&self) -> Option<(MonMapId, Duration)> {
        let action = self.action.as_ref()?;
        let ms = action.cast_time_ms.filter(|&ms| ms > 0)?;
        let Actor::Monster(id) = aura::target(&action.caster)? else {
            return None;
        };
        Some((id, Duration::from_millis(ms)))
    }
}

fn is_player_caster(caster: &str, eid: EntityId) -> bool {
    caster
        .strip_prefix("p:")
        .and_then(|id| id.parse::<i64>().ok())
        == Some(eid.0)
}

impl ActionResult {
    pub fn monster_hit(&self, eid: EntityId) -> Option<MonMapId> {
        if self.result != 1 || !is_player_caster(&self.caster, eid) {
            return None;
        }
        self.targets
            .iter()
            .filter(|t| t.hp.is_null() || t.hp.as_f64().is_some_and(|hp| hp > 0.0))
            .find_map(|t| match aura::target(&t.target) {
                Some(Actor::Monster(id)) => Some(id),
                _ => None,
            })
    }
}

fn unmatched() -> i64 {
    -1
}

impl Combat {
    pub fn sent(&mut self, now: Instant) {
        self.last_packet = Some(now);
    }

    pub fn gate(&self, me: &Me, skill: &Skill, now: Instant) -> Readiness {
        self.gate_paced(me, skill, now, true)
    }

    pub fn readiness(&self, me: &Me, skill: &Skill, now: Instant) -> Readiness {
        self.gate_paced(me, skill, now, false)
    }

    fn gate_paced(&self, me: &Me, skill: &Skill, now: Instant, paced: bool) -> Readiness {
        if me.state == CombatState::Dead {
            return Readiness::Dead;
        }
        if !skill.unlocked
            || skill.details.skill_lock
            || skill.details.locked
            || (skill.slot == ITEM_SLOT && me.item_slot.is_none())
            || skill_locked_by_aura(me, skill, now)
        {
            return Readiness::Locked;
        }
        if !affordable(me, skill) {
            return Readiness::NoMana;
        }
        if disabled(me, now) {
            return Readiness::Disabled;
        }
        let clock = self.clocks.get(&skill.slot);
        if clock.is_some_and(|c| c.sent().is_some()) {
            return Readiness::Casting;
        }
        let own = self.cooldown(me, skill);
        let global = self.global_cooldown(me);
        let gap = self.gap(SKILL_GAP, now).filter(|_| paced);
        let item = self.item_lock.filter(|_| skill.slot == ITEM_SLOT);
        match [own, global, gap, item].into_iter().flatten().max() {
            Some(at) if at > now => Readiness::At(at),
            _ => Readiness::Ready,
        }
    }

    pub fn lock_item_slot(&mut self, now: Instant) {
        self.item_lock = Some(now + Duration::from_secs(5));
    }

    pub fn unlock_item_slot(&mut self) {
        self.item_lock = None;
    }

    pub fn set_last_use(&mut self, slot: &str, at: Option<Instant>, cooldown_ms: u32) {
        let stamp = at.map(|at| CastStamp { at, cooldown_ms });
        let clock = self.clocks.entry(slot.to_owned()).or_default();
        clock.last = stamp;
        if let Shot::Flying { before, .. } = &mut clock.shot {
            *before = stamp;
        }
    }

    pub fn last_use(&self, slot: &str) -> Option<Instant> {
        self.clocks
            .get(slot)
            .and_then(|clock| clock.last.map(|stamp| stamp.at))
    }

    pub fn cooldown(&self, me: &Me, skill: &Skill) -> Option<Instant> {
        self.clocks
            .get(&skill.slot)
            .and_then(|clock| clock.last)
            .map(|stamp| stamp.at + scaled(stamp.cooldown_ms, me))
    }

    pub fn global_cooldown(&self, me: &Me) -> Option<Instant> {
        self.global_from
            .map(|from| from + scaled(GLOBAL_COOLDOWN_MS, me))
    }

    pub fn backoff(&self, now: Instant) -> Duration {
        self.backoff.now(now)
    }

    fn gap(&self, gap: Duration, now: Instant) -> Option<Instant> {
        self.last_packet.map(|at| at + gap + self.backoff.now(now))
    }

    pub fn restart_clock(&mut self, slot: &str) {
        if let Some(clock) = self.clocks.get_mut(slot) {
            clock.last = None;
            if let Shot::Flying { before, .. } = &mut clock.shot {
                *before = None;
            }
        }
    }

    pub fn clear_pending(&mut self) {
        for clock in self.clocks.values_mut() {
            if let Shot::Flying { act, .. } = clock.shot {
                clock.shot = Shot::Settled {
                    act,
                    outcome: Outcome::Lost,
                };
            }
        }
    }

    pub fn cooling(&self, me: &Me, skill: &Skill, now: Instant) -> bool {
        self.cooldown(me, skill).is_some_and(|at| at > now)
    }

    pub fn cast(&mut self, slot: &str, cooldown_ms: u32, now: Instant) -> u8 {
        let act = self.next_act;
        self.next_act = if act >= LAST_ACT { 0 } else { act + 1 };
        let clock = self.clocks.entry(slot.to_owned()).or_default();
        clock.shot = Shot::Flying {
            act,
            sent: now,
            cooldown_ms,
            before: clock.last,
        };
        clock.last = Some(CastStamp {
            at: now,
            cooldown_ms,
        });
        self.auto_last = slot == AUTO_ATTACK;
        if !self.auto_last {
            self.global_from = Some(now);
        }
        act
    }

    pub fn settle(&mut self, result: &ActionResult, eid: EntityId, me: &Me, now: Instant) {
        let outcome = match result.result {
            0 => Outcome::Refused,
            1 => Outcome::Landed,
            _ => return,
        };
        if !is_player_caster(&result.caster, eid) {
            return;
        }
        let Some(slot) = self
            .clocks
            .iter()
            .find_map(|(slot, clock)| match clock.shot {
                Shot::Flying { act, .. } if i64::from(act) == result.act => Some(slot.clone()),
                _ => None,
            })
        else {
            return;
        };
        self.finish(&slot, outcome, me, now);
    }

    fn finish(&mut self, slot: &str, outcome: Outcome, me: &Me, now: Instant) {
        let Some(clock) = self.clocks.get_mut(slot) else {
            return;
        };
        let Shot::Flying {
            act,
            sent,
            cooldown_ms,
            before,
        } = clock.shot
        else {
            return;
        };
        let trip = now.saturating_duration_since(sent);
        match outcome {
            Outcome::Landed => {
                clock.last = Some(CastStamp {
                    at: sent + (trip / 2).max(MIN_ONE_WAY),
                    cooldown_ms,
                });
            }
            Outcome::Refused => clock.last = before,
            Outcome::Lost => {}
        }
        clock.shot = Shot::Settled { act, outcome };
        if slot == AUTO_ATTACK && outcome == Outcome::Landed {
            let cooldown = scaled(cooldown_ms, me);
            let wait = cooldown.saturating_sub(trip.min(AUTO_SLACK));
            let due = now + wait;
            self.auto_rest = Some(due);
            if let Some(auto) = &mut self.auto {
                auto.due = due;
            }
        }
    }

    pub fn expire_casts(&mut self, me: &Me, now: Instant) -> bool {
        let expired: Vec<String> = self
            .clocks
            .iter()
            .filter_map(|(slot, clock)| {
                let sent = clock.sent()?;
                (now.saturating_duration_since(sent) >= REPLY_TIMEOUT).then(|| slot.clone())
            })
            .collect();
        let any = !expired.is_empty();
        for slot in expired {
            self.finish(&slot, Outcome::Lost, me, now);
        }
        any
    }

    pub fn outcome(&self, slot: &str, wanted: u8) -> Option<Outcome> {
        match self.clocks.get(slot)?.shot {
            Shot::Settled { act, outcome } if act == wanted => Some(outcome),
            _ => None,
        }
    }

    pub fn engage(&mut self, target: MonMapId, now: Instant) {
        match &mut self.auto {
            Some(auto) if auto.running => auto.target = target,
            _ => {
                let due = self.auto_rest.map_or(now, |rest| rest.max(now));
                self.auto = Some(Auto {
                    target,
                    due,
                    running: true,
                });
            }
        }
    }

    pub fn hold(&mut self, target: MonMapId, now: Instant) {
        self.auto = Some(Auto {
            target,
            due: now,
            running: false,
        });
    }

    pub fn auto_went_last(&self) -> bool {
        self.auto_last
    }

    pub fn defer_auto(&mut self, until: Instant) {
        if let Some(auto) = &mut self.auto {
            auto.due = auto.due.max(until);
        }
    }

    pub fn disengage(&mut self) {
        self.auto = None;
    }

    pub fn auto_target(&self) -> Option<MonMapId> {
        self.auto.as_ref().map(|auto| auto.target)
    }

    pub fn attacking(&self) -> Option<MonMapId> {
        self.auto
            .as_ref()
            .filter(|auto| auto.running)
            .map(|auto| auto.target)
    }

    fn auto_due(&self, now: Instant) -> Option<Instant> {
        let auto = self.auto.as_ref().filter(|auto| auto.running)?;
        if self
            .clocks
            .get(AUTO_ATTACK)
            .is_some_and(|c| c.sent().is_some())
        {
            return None;
        }
        Some(
            self.gap(AUTO_GAP, now)
                .map_or(auto.due, |gap| gap.max(auto.due)),
        )
    }

    pub fn auto_ready(&mut self, me: &Me, skill_waiting: bool, now: Instant) -> bool {
        if me.state == CombatState::Dead {
            return false;
        }
        if self.auto_due(now).is_none_or(|due| due > now) {
            return false;
        }
        if skill_waiting && self.auto_last {
            if let Some(until) = self.gap(SKILL_GAP, now)
                && until > now
            {
                self.defer_auto(until);
            }
            return false;
        }
        if disabled(me, now) {
            if let Some(auto) = &mut self.auto {
                let wake = disabling_expiry(me, now).unwrap_or(now + DISABLED_RETRY);
                auto.due = auto.due.max(wake);
            }
            return false;
        }
        true
    }

    pub fn wake_auto(&mut self, now: Instant) {
        if let Some(auto) = &mut self.auto
            && auto.running
        {
            let rest = self.auto_rest.map_or(now, |rest| rest.max(now));
            auto.due = auto.due.min(rest);
        }
    }

    pub fn died(&mut self, now: Instant) {
        if let Some(auto) = &mut self.auto {
            auto.running = false;
        }
        self.clear_pending();
        self.respawn_at = Some(now + RESPAWN_DELAY);
    }

    pub fn revived(&mut self) {
        self.respawn_at = None;
    }

    pub fn respawn_due(&mut self, now: Instant) -> bool {
        if self.respawn_at.is_some_and(|at| now >= at) {
            self.respawn_at = None;
            return true;
        }
        false
    }

    pub fn warned(&mut self, text: &str, now: Instant) {
        if slow_down(text) {
            self.backoff.bump(now);
        }
    }

    pub fn next_deadline(&self, now: Instant, auto: bool) -> Option<Instant> {
        let expiries = self
            .clocks
            .values()
            .filter_map(|c| c.sent().map(|sent| sent + REPLY_TIMEOUT));
        expiries
            .chain(self.auto_due(now).filter(|_| auto))
            .chain(self.respawn_at)
            .min()
    }
}

impl Me {
    pub fn cooldown(&self, skill: &Skill) -> Duration {
        scaled(skill.cooldown_ms, self)
    }
}

fn scaled(ms: u32, me: &Me) -> Duration {
    let haste = me.stats.haste.clamp(-1.0, 0.5);
    Duration::from_millis((f64::from(ms) * (1.0 - haste)).round() as u64)
}

fn affordable(me: &Me, skill: &Skill) -> bool {
    let rate = me.mana_rate.unwrap_or(1.0);
    (f64::from(skill.mana) * rate).round() <= f64::from(me.mp)
}

fn is_disabling_category(category: Option<&str>) -> bool {
    category.is_some_and(|category| {
        let normalized: String = category.split_whitespace().collect();
        DISABLING.contains(&normalized.to_lowercase().as_str())
    })
}

pub fn disabled(me: &Me, now: Instant) -> bool {
    me.auras
        .live(now)
        .any(|aura| is_disabling_category(aura.category.as_deref()))
}

pub fn disabling_expiry(me: &Me, now: Instant) -> Option<Instant> {
    let mut latest = None;
    for aura in me
        .auras
        .live(now)
        .filter(|aura| is_disabling_category(aura.category.as_deref()))
    {
        let expires = aura.expires?;
        latest = Some(latest.map_or(expires, |cur: Instant| cur.max(expires)));
    }
    latest
}

fn skill_locked_by_aura(me: &Me, skill: &Skill, now: Instant) -> bool {
    me.auras.live(now).any(|aura| {
        aura.name.eq_ignore_ascii_case("Skill Locked")
            && matches!(
                &aura.value,
                Some(AuraValue::Text(name)) if name.eq_ignore_ascii_case(&skill.name)
            )
    })
}

pub fn aims(skill: &Skill, primary: Option<Aim>, me: &Me, room: &Room, now: Instant) -> Vec<Aim> {
    let min = usize::try_from(skill.min_targets).unwrap_or(0);
    let most = usize::try_from(skill.max_targets.max(1))
        .unwrap_or(usize::MAX)
        .max(min);
    match skill.target {
        SkillTarget::Hostile => {
            let Some(Aim::Monster(primary)) = primary else {
                return Vec::new();
            };
            let primary_valid = room
                .monsters
                .iter()
                .any(|m| m.id == primary && m.cell.eq_ignore_ascii_case(&room.cell) && m.alive());
            if !primary_valid {
                return Vec::new();
            }
            if most == 1 {
                return vec![Aim::Monster(primary)];
            }
            let mut others: Vec<_> = room
                .monsters
                .iter()
                .filter(|m| {
                    m.id != primary
                        && m.cell.eq_ignore_ascii_case(&room.cell)
                        && m.alive()
                        && !m.countering(now)
                })
                .collect();
            others.sort_by_key(|m| m.hp);
            let aims: Vec<Aim> = iter::once(primary)
                .chain(others.into_iter().map(|m| m.id))
                .take(most)
                .map(Aim::Monster)
                .collect();
            if aims.len() < min { Vec::new() } else { aims }
        }
        SkillTarget::Friendly => {
            let primary = match primary {
                Some(Aim::Player(eid)) => eid,
                _ => me.id,
            };
            let primary_valid = if primary == me.id {
                me.state != CombatState::Dead
            } else {
                room.players.iter().any(|p| {
                    p.eid == primary
                        && p.cell
                            .as_deref()
                            .is_some_and(|here| here.eq_ignore_ascii_case(&room.cell))
                        && p.state != CombatState::Dead
                })
            };
            if !primary_valid {
                return Vec::new();
            }
            if most == 1 {
                return vec![Aim::Player(primary)];
            }
            let mut others: Vec<_> = room
                .players
                .iter()
                .filter(|p| {
                    p.cell
                        .as_deref()
                        .is_some_and(|here| here.eq_ignore_ascii_case(&room.cell))
                        && p.state != CombatState::Dead
                })
                .map(|p| (p.eid, p.hp))
                .chain((me.state != CombatState::Dead).then_some((me.id, me.hp)))
                .filter(|&(eid, _)| eid != primary)
                .collect();
            others.sort_by_key(|&(_, hp)| hp);
            let aims: Vec<Aim> = iter::once(primary)
                .chain(others.into_iter().map(|(eid, _)| eid))
                .take(most)
                .map(Aim::Player)
                .collect();
            if aims.len() < min { Vec::new() } else { aims }
        }
        SkillTarget::Myself => {
            if me.state == CombatState::Dead {
                Vec::new()
            } else {
                vec![Aim::Player(me.id)]
            }
        }
    }
}

pub fn slow_down(text: &str) -> bool {
    let text = text.to_ascii_lowercase();
    SLOW_DOWN.iter().any(|phrase| text.contains(phrase))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::aura::AuraChange;
    use crate::room::{MoveToArea, Room};

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn skill(slot: &str, cooldown_ms: u32) -> Skill {
        Skill {
            slot: slot.into(),
            name: slot.into(),
            cooldown_ms,
            mana: 0,
            target: SkillTarget::Hostile,
            min_targets: 1,
            max_targets: 1,
            unlocked: true,
            details: Default::default(),
        }
    }

    fn fighter() -> Me {
        Me {
            id: EntityId(7),
            hp: 100,
            max_hp: 100,
            mp: 100,
            max_mp: 100,
            state: CombatState::Idle,
            stats: crate::player::Stats {
                haste: 0.84,
                ..Default::default()
            },
            skills: vec![skill("aa", 2000), skill("a1", 4000), skill("a2", 1000)],
            ..Me::default()
        }
    }

    fn landed(act: u8) -> ActionResult {
        ActionResult {
            act: i64::from(act),
            caster: "p:7".into(),
            result: 1,
            targets: vec![],
        }
    }

    fn refused(act: u8) -> ActionResult {
        ActionResult {
            act: i64::from(act),
            caster: "p:7".into(),
            result: 0,
            targets: vec![],
        }
    }

    fn gate_at(combat: &Combat, me: &Me, slot: &str, now: Instant) -> Option<Instant> {
        let skill = me.skills.iter().find(|s| s.slot == slot).unwrap();
        match combat.gate(me, skill, now) {
            Readiness::At(at) => Some(at),
            _ => None,
        }
    }

    #[test]
    fn cooldowns_scale_with_haste_capped_at_half() {
        let (me, t0) = (fighter(), Instant::now());
        let mut combat = Combat::default();
        let act = combat.cast("a1", 4000, t0);
        combat.settle(&landed(act), EntityId(7), &me, t0 + ms(40));
        assert_eq!(
            gate_at(&combat, &me, "a1", t0 + ms(40)),
            Some(t0 + ms(2020))
        );
        assert_eq!(gate_at(&combat, &me, "a2", t0 + ms(40)), Some(t0 + ms(750)));
        let low = Me {
            stats: crate::player::Stats {
                haste: -2.0,
                ..Default::default()
            },
            ..me
        };
        assert_eq!(
            gate_at(&combat, &low, "a1", t0 + ms(40)),
            Some(t0 + ms(8020))
        );
    }

    #[test]
    fn swapped_item_retains_running_cooldown_without_affecting_next_cast() {
        let mut me = Me {
            item_slot: Some(mira_protocol::ItemId(1)),
            skills: vec![skill(ITEM_SLOT, 10_000)],
            ..fighter()
        };
        let t0 = Instant::now();
        let mut combat = Combat::default();
        let act = combat.cast(ITEM_SLOT, me.skills[0].cooldown_ms, t0);
        combat.settle(&landed(act), EntityId(7), &me, t0 + ms(40));

        let shorter: crate::player::SlotSkill =
            serde_json::from_value(json!({"cd": 3000, "mp": 0, "tgt": "s"})).unwrap();
        me.fill_item_slot(mira_protocol::ItemId(2), &shorter);
        assert_eq!(combat.cooldown(&me, &me.skills[0]), Some(t0 + ms(5020)));

        let next = combat.cast(ITEM_SLOT, me.skills[0].cooldown_ms, t0 + ms(5100));
        combat.settle(&landed(next), EntityId(7), &me, t0 + ms(5140));
        assert_eq!(combat.cooldown(&me, &me.skills[0]), Some(t0 + ms(6620)));
    }

    #[test]
    fn castability_checks_life_item_slot_mana_and_skill_lock_aura() {
        let t0 = Instant::now();
        let combat = Combat::default();
        let mut me = Me {
            mp: 0,
            mana_rate: None,
            skills: vec![
                Skill {
                    name: "Strike".into(),
                    mana: 20,
                    ..skill("a1", 2000)
                },
                skill(ITEM_SLOT, 5000),
            ],
            ..fighter()
        };
        assert_eq!(combat.readiness(&me, &me.skills[0], t0), Readiness::NoMana);
        assert_eq!(combat.readiness(&me, &me.skills[1], t0), Readiness::Locked);

        me.mp = 50;
        assert_eq!(combat.readiness(&me, &me.skills[0], t0), Readiness::Ready);

        let lock: AuraChange = serde_json::from_value(json!({
            "cmd": "aura+", "cInf": "m:1",
            "auras": [{"nam": "Skill Locked", "val": "Strike", "dur": 5}]
        }))
        .unwrap();
        me.auras.apply(&lock, t0);
        assert_eq!(combat.readiness(&me, &me.skills[0], t0), Readiness::Locked);
        assert_eq!(
            combat.readiness(&me, &me.skills[0], t0 + ms(6000)),
            Readiness::Ready
        );

        me.state = CombatState::Dead;
        assert_eq!(
            combat.readiness(&me, &me.skills[0], t0 + ms(6000)),
            Readiness::Dead
        );
    }

    #[test]
    fn aims_validates_primary_enforces_min_targets_and_skips_countering_secondaries() {
        let t0 = Instant::now();
        let area: MoveToArea = serde_json::from_value(json!({
            "areaId": 1, "areaName": "farm-1",
            "uoBranch": [{"entID": 7, "strUsername": "player1", "strFrame": "Enter", "strPad": "Spawn"}],
            "mondef": [{"MonID": 10, "strMonName": "Slime"}],
            "monmap": [
                {"MonMapID": 1, "strFrame": "Enter"},
                {"MonMapID": 2, "strFrame": "Enter"},
                {"MonMapID": 3, "strFrame": "Enter"}
            ],
            "monBranch": [
                {"MonMapID": 1, "MonID": 10, "intHP": 500, "intHPMax": 500, "intState": 1},
                {"MonMapID": 2, "MonID": 10, "intHP": 100, "intHPMax": 500, "intState": 1},
                {"MonMapID": 3, "MonID": 10, "intHP": 300, "intHPMax": 500, "intState": 1}
            ]
        }))
        .unwrap();
        let (mut room, _) = Room::arriving(area, Some(EntityId(7)), None);
        room.monsters[1].warn_counter(t0);
        let me = fighter();

        let single = skill("a1", 2000);
        assert!(aims(&single, Some(Aim::Monster(MonMapId(99))), &me, &room, t0).is_empty());
        assert_eq!(
            aims(&single, Some(Aim::Monster(MonMapId(1))), &me, &room, t0),
            [Aim::Monster(MonMapId(1))]
        );

        let multi = Skill {
            min_targets: 2,
            max_targets: 3,
            ..skill("a2", 2000)
        };
        assert_eq!(
            aims(&multi, Some(Aim::Monster(MonMapId(1))), &me, &room, t0),
            [Aim::Monster(MonMapId(1)), Aim::Monster(MonMapId(3))]
        );

        let need_three = Skill {
            min_targets: 3,
            max_targets: 3,
            ..skill("a3", 2000)
        };
        assert!(aims(&need_three, Some(Aim::Monster(MonMapId(1))), &me, &room, t0).is_empty());
    }

    #[test]
    fn auto_attack_yields_to_waiting_skills_and_wakes_on_stun_expiry() {
        let mut me = fighter();
        let t0 = Instant::now();
        let mut combat = Combat::default();
        combat.engage(MonMapId(1), t0);
        combat.warned("slow down", t0);
        combat.warned("slow down", t0);
        combat.sent(t0);
        combat.cast("aa", 2000, t0);
        combat.settle(&landed(0), EntityId(7), &me, t0 + ms(400));
        assert_eq!(
            combat.next_deadline(t0 + ms(400), true),
            Some(t0 + ms(1300))
        );
        assert!(!combat.auto_ready(&me, true, t0 + ms(1300)));
        assert!(!combat.auto_ready(&me, true, t0 + ms(5000)));
        assert!(combat.auto_ready(&me, false, t0 + ms(1300)));

        assert_eq!(combat.backoff(t0), ms(600));
        assert_eq!(combat.backoff(t0 + Duration::from_secs(60)), ms(300));
        assert_eq!(
            combat.backoff(t0 + Duration::from_secs(120)),
            Duration::ZERO
        );

        let stun: AuraChange = serde_json::from_value(json!({
            "cmd": "aura+", "cInf": "m:1",
            "auras": [{"nam": "Stun", "cat": "stun", "dur": 2, "isNew": true}]
        }))
        .unwrap();
        me.auras.apply(&stun, t0 + ms(1300));
        assert!(!combat.auto_ready(&me, false, t0 + ms(1300)));
        assert_eq!(
            combat.next_deadline(t0 + ms(1300), true),
            Some(t0 + ms(3300))
        );
    }

    #[test]
    fn sara_entries_normalize_accepted_and_refused_replies() {
        let accepted: SaraEntry = serde_json::from_value(json!({
            "actionResult": {"actID": 9, "cInf": "p:7", "tInf": "m:4"}, "iRes": 1
        }))
        .unwrap();
        let res = accepted.into_result().unwrap();
        assert_eq!(res.act, 9);
        assert_eq!(res.result, 1);
        assert_eq!(res.monster_hit(EntityId(7)), Some(MonMapId(4)));

        let refused_entry: SaraEntry = serde_json::from_value(json!({
            "actionResult": {"actID": 1, "cInf": "p:7"}, "actID": 9, "iRes": 0
        }))
        .unwrap();
        let res = refused_entry.into_result().unwrap();
        assert_eq!(res.act, 9);
        assert_eq!(res.result, 0);
    }

    #[test]
    fn refused_auto_attack_rolls_back_and_pending_clears_on_reset() {
        let (me, t0) = (fighter(), Instant::now());
        let mut combat = Combat::default();
        combat.engage(MonMapId(1), t0);
        let first = combat.cast("aa", 2000, t0);
        combat.settle(&landed(first), EntityId(7), &me, t0 + ms(40));
        let due_after_landed = combat.next_deadline(t0 + ms(40), true);

        let second = combat.cast("aa", 2000, t0 + ms(1000));
        combat.settle(&refused(second), EntityId(7), &me, t0 + ms(1040));
        assert_eq!(combat.outcome("aa", second), Some(Outcome::Refused));
        assert_eq!(combat.next_deadline(t0 + ms(1040), true), due_after_landed);

        let flying = combat.cast("a1", 4000, t0 + ms(1050));
        assert_eq!(
            combat.readiness(&me, &me.skills[1], t0 + ms(1060)),
            Readiness::Casting
        );
        combat.clear_pending();
        assert_eq!(combat.outcome("a1", flying), Some(Outcome::Lost));
        assert_ne!(
            combat.readiness(&me, &me.skills[1], t0 + ms(1060)),
            Readiness::Casting
        );
    }

    #[test]
    fn the_action_counter_wraps_after_250() {
        let (me, t0) = (fighter(), Instant::now());
        let mut combat = Combat::default();
        for expected in 0..=250 {
            assert_eq!(combat.cast("a2", 1000, t0), expected);
            combat.settle(&landed(expected), EntityId(7), &me, t0);
        }
        assert_eq!(combat.cast("a2", 1000, t0), 0);
    }

    #[test]
    fn a_death_respawns_after_ten_seconds_unless_revived_first() {
        let t0 = Instant::now();
        let mut combat = Combat::default();
        combat.engage(MonMapId(1), t0);
        combat.died(t0);
        assert_eq!(combat.auto_target(), Some(MonMapId(1)));
        assert_eq!(combat.attacking(), None);
        assert_eq!(combat.next_deadline(t0, true), Some(t0 + ms(10_000)));
        assert!(!combat.respawn_due(t0 + ms(9999)));
        assert!(combat.respawn_due(t0 + ms(10_000)));
        assert!(!combat.respawn_due(t0 + ms(20_000)));
        combat.died(t0);
        combat.revived();
        assert!(!combat.respawn_due(t0 + ms(20_000)));
    }
}
