use std::{future::pending, sync::Arc, time::Duration};

use tokio::{sync::watch, time::Instant};

use super::{
    auras::{self, Aura},
    combat::Skill,
    counter_attack::CounterAttacks,
    events::{GameEvent, GameEventKind, LoaderIdentity},
    inventory::{Row, list, row},
    profiles::{Amount, Condition, Holder, Measure, OnCooldown, Profile, ProfileLibrary, Who},
    world::MonMapId,
};
use crate::bridge::{self, BridgeError, Event, Loader, Subscription, Value};

const SLOTS: usize = 6;
const TRIGGER_WINDOW: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct Vitals {
    pub(crate) hp: f64,
    pub(crate) max_hp: f64,
    pub(crate) mp: f64,
    pub(crate) max_mp: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct SkillState {
    pub(crate) cooldown: Duration,
    pub(crate) castable: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CombatSnapshot {
    pub(crate) me: Vitals,
    pub(crate) auras: Vec<Aura>,
    pub(crate) target_auras: Vec<Aura>,
    pub(crate) allies: Vec<Vitals>,
    pub(crate) skills: [Option<SkillState>; SLOTS],
}

impl CombatSnapshot {
    fn native(client: &mira_protocol::Client, needs: &SnapshotNeeds, player_auras: bool) -> Self {
        let now = Instant::now().into_std();
        let w = &client.world;
        let vitals = |p: &mira_protocol::RoomPlayer| Vitals {
            hp: p.hp,
            max_hp: p.max_hp,
            mp: p.mp,
            max_mp: p.max_mp,
        };
        Self {
            me: vitals(&w.me),
            auras: if player_auras {
                w.me.auras.clone()
            } else {
                Vec::new()
            },
            target_auras: if needs.target_auras {
                w.room
                    .target
                    .and_then(|id| w.room.monster(id))
                    .map(|m| m.auras.clone())
                    .unwrap_or_default()
            } else {
                Vec::new()
            },
            allies: if needs.allies {
                w.room
                    .players
                    .iter()
                    .filter(|p| p.cell == w.me.cell)
                    .map(vitals)
                    .collect()
            } else {
                Vec::new()
            },
            skills: std::array::from_fn(|i| {
                if needs.skill_mask & (1 << i) == 0 || client.skill(i).is_none() {
                    return None;
                }
                Some(SkillState {
                    cooldown: client.remaining(i, now),
                    castable: client.castable(i),
                })
            }),
        }
    }

    fn from_value(value: Value) -> Option<Self> {
        let mut fields = row(value)?;
        let auras = auras::from_rows(fields.0.remove("auras").unwrap_or(Value::Null));
        let target_auras = fields
            .0
            .remove("target")
            .and_then(row)
            .and_then(|mut target| target.0.remove("auras"))
            .map(auras::from_rows)
            .unwrap_or_default();
        let allies = list(&mut fields.0, "allies")
            .into_iter()
            .filter_map(row)
            .map(|ally| vitals(&ally))
            .collect();
        let mut skills = [None; SLOTS];
        for (slot, state) in skills.iter_mut().zip(list(&mut fields.0, "skills")) {
            *slot = row(state).map(|state| SkillState {
                cooldown: Duration::from_millis(
                    state.number("cooldown").unwrap_or(0.0).max(0.0) as u64
                ),
                castable: state.flag("castable"),
            });
        }
        Some(CombatSnapshot {
            me: vitals(&fields),
            auras,
            target_auras,
            allies,
            skills,
        })
    }

    fn skill(&self, skill: Skill) -> Option<SkillState> {
        self.skills[usize::from(u8::from(skill))]
    }

    fn ready(&self, skill: Skill) -> bool {
        self.skill(skill)
            .is_some_and(|state| state.castable && state.cooldown.is_zero())
    }
}

fn vitals(row: &Row) -> Vitals {
    let number = |key: &str| row.number(key).unwrap_or(0.0);
    Vitals {
        hp: number("hp"),
        max_hp: number("maxHp"),
        mp: number("mp"),
        max_mp: number("maxMp"),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Lane {
    Priority,
    Rotation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CastSource {
    Trigger(usize),
    Step(Lane, usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Cast {
    pub(crate) skill: Skill,
    source: CastSource,
}

#[derive(Default)]
struct SnapshotNeeds {
    skill_mask: i32,
    player_auras: bool,
    target_auras: bool,
    allies: bool,
}

impl SnapshotNeeds {
    fn for_profile(profile: &Profile) -> Self {
        let mut needs = Self::default();
        let skills = profile
            .steps
            .iter()
            .map(|step| step.skill)
            .chain(profile.priority.iter().map(|step| step.skill))
            .chain(profile.triggers.iter().map(|trigger| trigger.skill));
        for skill in skills {
            needs.skill_mask |= 1 << skill.index();
        }
        let priority = profile.priority.iter().flat_map(|step| &step.when);
        let steps = profile.steps.iter().flat_map(|step| &step.when);
        for condition in priority.chain(steps) {
            match condition {
                Condition::Aura { on: Holder::Me, .. } => needs.player_auras = true,
                Condition::Aura {
                    on: Holder::Target, ..
                } => needs.target_auras = true,
                Condition::Hp {
                    of: Who::AnyAlly, ..
                } => needs.allies = true,
                Condition::Hp { of: Who::Me, .. } | Condition::Mp { .. } => {}
            }
        }
        needs
    }
}

struct TriggerState {
    includes: String,
    skill: Skill,
    pending: Option<Instant>,
}

pub(crate) struct Rotation {
    profile: Profile,
    needs: SnapshotNeeds,
    cursor: usize,
    paused_until: Option<Instant>,
    triggers: Vec<TriggerState>,
}

impl Rotation {
    pub(crate) fn new(profile: Profile) -> Self {
        Self {
            needs: SnapshotNeeds::for_profile(&profile),
            triggers: profile
                .triggers
                .iter()
                .map(|trigger| TriggerState {
                    includes: normalized(trigger.includes.as_str()),
                    skill: trigger.skill,
                    pending: None,
                })
                .collect(),
            profile,
            cursor: 0,
            paused_until: None,
        }
    }

    pub(crate) fn restart(&mut self) {
        self.cursor = 0;
    }

    pub(crate) fn hear(&mut self, text: &str, now: Instant) {
        let text = normalized(text);
        for trigger in &mut self.triggers {
            if text.contains(&trigger.includes) {
                trigger.pending = Some(now);
            }
        }
    }

    pub(crate) fn decide(&mut self, snapshot: &CombatSnapshot, now: Instant) -> Option<Cast> {
        for (index, trigger) in self.triggers.iter_mut().enumerate() {
            let Some(heard) = trigger.pending else {
                continue;
            };
            if now.saturating_duration_since(heard) > TRIGGER_WINDOW {
                trigger.pending = None;
            } else if snapshot.ready(trigger.skill) {
                return Some(Cast {
                    skill: trigger.skill,
                    source: CastSource::Trigger(index),
                });
            }
        }
        if self.paused_until.is_some_and(|until| now < until) {
            return None;
        }
        for (step, priority) in self.profile.priority.iter().enumerate() {
            if snapshot.ready(priority.skill) && holds(&priority.when, snapshot) {
                return Some(Cast {
                    skill: priority.skill,
                    source: CastSource::Step(Lane::Priority, step),
                });
            }
        }
        let count = self.profile.steps.len();
        for offset in 0..count {
            let index = (self.cursor + offset) % count;
            let step = &self.profile.steps[index];
            let Some(state) = snapshot.skill(step.skill) else {
                continue;
            };
            if !state.castable || !holds(&step.when, snapshot) {
                continue;
            }
            if state.cooldown.is_zero() {
                return Some(Cast {
                    skill: step.skill,
                    source: CastSource::Step(Lane::Rotation, index),
                });
            }
            if step.on_cooldown.unwrap_or(self.profile.on_cooldown) == OnCooldown::Wait {
                self.cursor = index;
                return None;
            }
        }
        None
    }

    pub(crate) fn cast(&mut self, cast: Cast, now: Instant) {
        let pause = match cast.source {
            CastSource::Trigger(index) => {
                self.triggers[index].pending = None;
                return;
            }
            CastSource::Step(Lane::Priority, index) => self.profile.priority[index].pause_after,
            CastSource::Step(Lane::Rotation, index) => {
                self.cursor = (index + 1) % self.profile.steps.len();
                self.profile.steps[index].pause_after
            }
        };
        self.paused_until = (!pause.is_zero()).then(|| now + Duration::from(pause));
    }
}

fn holds(when: &[Condition], snapshot: &CombatSnapshot) -> bool {
    when.iter().all(|condition| match condition {
        Condition::Hp { of: Who::Me, bound } => vital(snapshot.me.hp, snapshot.me.max_hp, *bound),
        Condition::Hp {
            of: Who::AnyAlly,
            bound,
        } => snapshot
            .allies
            .iter()
            .any(|ally| vital(ally.hp, ally.max_hp, *bound)),
        Condition::Mp { bound } => vital(snapshot.me.mp, snapshot.me.max_mp, *bound),
        Condition::Aura {
            on,
            name,
            measure,
            bound,
        } => {
            let auras = match on {
                Holder::Me => &snapshot.auras,
                Holder::Target => &snapshot.target_auras,
            };
            let measured = match auras.iter().find(|aura| aura.is_named(name.as_str())) {
                None => Some(0.0),
                Some(aura) => match measure {
                    Measure::Stacks => Some(f64::from(aura.stack())),
                    Measure::Value => aura.number(),
                },
            };
            measured.is_some_and(|measured| bound.admits(measured, |count| count.get()))
        }
    })
}

fn vital(current: f64, max: f64, bound: super::profiles::Bound<Amount>) -> bool {
    let (actual, limit) = bound.limit().of(current, max);
    bound.admits(actual, |_| limit)
}

pub(crate) fn normalized(text: &str) -> String {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

pub(crate) struct Fighter {
    rotation: Rotation,
    follows: Option<(String, watch::Receiver<Arc<ProfileLibrary>>)>,
    messages: Option<Subscription>,
}

impl Fighter {
    pub(crate) fn fixed(profile: Profile) -> Self {
        Self {
            rotation: Rotation::new(profile),
            follows: None,
            messages: None,
        }
    }

    pub(crate) fn named(
        name: String,
        mut library: watch::Receiver<Arc<ProfileLibrary>>,
    ) -> Option<Self> {
        let profile = library.borrow_and_update().get(&name)?;
        Some(Self {
            follows: Some((name, library)),
            ..Self::fixed(profile)
        })
    }

    pub(crate) fn chosen(
        name: Option<&str>,
        library: &watch::Receiver<Arc<ProfileLibrary>>,
    ) -> Self {
        let Some(name) = name else {
            return Self::fixed(Profile::generic());
        };
        let mut library = library.clone();
        let profile = library.borrow_and_update().get(name).unwrap_or_else(|| {
            tracing::warn!(profile = %name, "no combat profile has this name, so Generic is used");
            Profile::generic()
        });
        Self {
            follows: Some((name.to_owned(), library)),
            ..Self::fixed(profile)
        }
    }

    pub(crate) fn prepare(&mut self, subscribe: impl FnOnce(fn(&Event) -> bool) -> Subscription) {
        if let Some((_, library)) = &self.follows
            && library.has_changed().unwrap_or(false)
        {
            self.follow();
        }
        if !self.rotation.triggers.is_empty() {
            self.messages.get_or_insert_with(|| subscribe(wants));
        }
    }

    pub(crate) async fn listen(
        &mut self,
        loader: &impl Loader,
        subscribe: impl Fn(fn(&Event) -> bool) -> Subscription,
    ) {
        let edits = async {
            if let Some((_, library)) = &mut self.follows
                && library.changed().await.is_ok()
            {
                return;
            }
            pending::<()>().await
        };
        let messages = async {
            let Some(messages) = &self.messages else {
                return pending::<()>().await;
            };
            loop {
                if let Ok(event) = messages.next().await {
                    let now = Instant::now();
                    for text in heard(&event, loader) {
                        self.rotation.hear(&text, now);
                    }
                }
            }
        };
        tokio::select! {
            () = edits => {
                self.follow();
                self.prepare(subscribe);
            }
            () = messages => {}
        }
    }

    pub(crate) fn pause(&mut self) {
        self.messages = None;
        for trigger in &mut self.rotation.triggers {
            trigger.pending = None;
        }
    }

    pub(crate) fn restart(&mut self) {
        self.rotation.restart();
    }

    pub(super) fn engage(
        &mut self,
        loader: &impl Loader,
        cell: &str,
        id: MonMapId,
        first_attack: bool,
        counters: &CounterAttacks,
    ) -> Result<bool, BridgeError> {
        let needs = &self.rotation.needs;
        if let Some(s) = loader.session() {
            let Some(client) = s.client() else {
                return Ok(false);
            };
            let snapshot = {
                let mut c = client.borrow_mut();
                if !c.world.ready || c.world.me.cell != cell {
                    return Ok(false);
                }
                if (first_attack || c.world.room.target != Some(id))
                    && c.attack(id, Instant::now().into_std()).is_err()
                {
                    return Ok(true);
                }
                CombatSnapshot::native(&c, needs, needs.player_auras || counters.enabled())
            };
            if !counters.held_by(&snapshot.auras) {
                self.cast(loader, &snapshot)?;
            }
            return Ok(true);
        }
        let value = bridge::combat::engage_monster(
            loader,
            cell,
            f64::from(id.0),
            first_attack,
            needs.player_auras || counters.enabled(),
            needs.target_auras,
            needs.allies,
            needs.skill_mask,
        )?;
        if let Value::Object(fields) = &value
            && fields.get("interrupted") == Some(&Value::Bool(true))
        {
            return Ok(false);
        }
        if let Some(snapshot) = CombatSnapshot::from_value(value)
            && !counters.held_by(&snapshot.auras)
        {
            self.cast(loader, &snapshot)?;
        }
        Ok(true)
    }

    pub(super) fn needs_player_auras(&self) -> bool {
        self.rotation.needs.player_auras
    }

    pub(super) fn act(
        &mut self,
        loader: &impl Loader,
        player_auras: Option<Vec<Aura>>,
    ) -> Result<(), BridgeError> {
        let needs = &self.rotation.needs;
        if let Some(s) = loader.session() {
            if let Some(client) = s.client() {
                let mut snapshot = CombatSnapshot::native(
                    &client.borrow(),
                    needs,
                    needs.player_auras && player_auras.is_none(),
                );
                if let Some(auras) = player_auras {
                    snapshot.auras = auras;
                }
                self.cast(loader, &snapshot)?;
            }
            return Ok(());
        }
        #[expect(
            clippy::disallowed_methods,
            reason = "the rotation samples the profile's skills and conditions together"
        )]
        let value = bridge::combat::get_snapshot(
            loader,
            needs.player_auras && player_auras.is_none(),
            needs.target_auras,
            needs.allies,
            needs.skill_mask,
        )?;
        if let Some(mut snapshot) = CombatSnapshot::from_value(value) {
            if let Some(auras) = player_auras {
                snapshot.auras = auras;
            }
            self.cast(loader, &snapshot)?;
        }
        Ok(())
    }

    fn cast(&mut self, loader: &impl Loader, snapshot: &CombatSnapshot) -> Result<(), BridgeError> {
        let now = Instant::now();
        let Some(cast) = self.rotation.decide(snapshot, now) else {
            return Ok(());
        };
        let used = loader.perform(
            |c| {
                c.cast(cast.skill.index() as usize, None, false, now.into_std())
                    .map(drop)
            },
            || bridge::combat::use_skill(loader, &u8::from(cast.skill).to_string(), None, None),
        )?;
        if used {
            self.rotation.cast(cast, now);
        }
        Ok(())
    }

    fn follow(&mut self) {
        let Some((name, library)) = &mut self.follows else {
            return;
        };
        match library.borrow_and_update().get(name) {
            Some(profile) if profile != self.rotation.profile => {
                self.rotation = Rotation::new(profile);
                self.messages = None;
            }
            Some(_) => {}
            None => tracing::warn!(
                profile = %name,
                "the selected combat profile is unavailable, so this fight keeps its current rotation"
            ),
        }
    }
}

fn heard(event: &Event, loader: &impl Loader) -> Vec<String> {
    let mut read = Vec::new();
    GameEventKind::Message.read(event, &LoaderIdentity(loader), &mut read);
    read.into_iter()
        .filter_map(|event| match event {
            GameEvent::Message { text, .. } => Some(text),
            _ => None,
        })
        .collect()
}

pub(crate) fn wants(event: &Event) -> bool {
    GameEventKind::Message.wants(event)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::domain::testing::value;

    fn profile(json: serde_json::Value) -> Profile {
        serde_json::from_value(json).unwrap()
    }

    struct Fight {
        me: serde_json::Value,
        target: serde_json::Value,
        allies: serde_json::Value,
        cooling: [u64; SLOTS],
        blocked: Vec<usize>,
    }

    impl Default for Fight {
        fn default() -> Self {
            Self {
                me: json!({ "hp": 1000, "maxHp": 1000, "mp": 100, "maxMp": 100, "auras": [] }),
                target: json!({ "auras": [] }),
                allies: json!([]),
                cooling: [0; SLOTS],
                blocked: Vec::new(),
            }
        }
    }

    impl Fight {
        fn snapshot(&self) -> CombatSnapshot {
            let mut fields = self.me.clone();
            fields["target"] = self.target.clone();
            fields["allies"] = self.allies.clone();
            fields["skills"] = (0..SLOTS)
                .map(|slot| json!({ "cooldown": self.cooling[slot], "castable": !self.blocked.contains(&slot) }))
                .collect();
            CombatSnapshot::from_value(value(fields)).unwrap()
        }
    }

    fn casts(rotation: &mut Rotation, fight: &mut Fight, ticks: usize, cooldown: u64) -> Vec<u8> {
        let mut cast = Vec::new();
        let start = Instant::now();
        for tick in 0..ticks {
            let now = start + Duration::from_millis(200 * tick as u64);
            for slot in &mut fight.cooling {
                *slot = slot.saturating_sub(200);
            }
            if let Some(chosen) = rotation.decide(&fight.snapshot(), now) {
                rotation.cast(chosen, now);
                fight.cooling[usize::from(u8::from(chosen.skill))] = cooldown;
                cast.push(u8::from(chosen.skill));
            }
        }
        cast
    }

    #[test]
    fn the_snapshot_reads_vitals_target_allies_and_each_slot() {
        let snapshot = CombatSnapshot::from_value(value(json!({
            "hp": 300, "maxHp": 1000, "mp": 20, "maxMp": 100,
            "auras": [{ "name": "Spirit Power", "value": 40, "stack": 2 }],
            "target": { "auras": [{ "name": "Burn", "stack": 3 }] },
            "allies": [{ "hp": 50, "maxHp": 200 }],
            "skills": [null, { "cooldown": 1500, "castable": true }, { "cooldown": -5, "castable": false }]
        })))
        .unwrap();
        assert_eq!(
            snapshot.me,
            Vitals {
                hp: 300.0,
                max_hp: 1000.0,
                mp: 20.0,
                max_mp: 100.0
            }
        );
        assert_eq!(snapshot.auras[0].number(), Some(40.0));
        assert_eq!(snapshot.target_auras[0].stack(), 3);
        assert_eq!(
            snapshot.allies,
            [Vitals {
                hp: 50.0,
                max_hp: 200.0,
                ..Vitals::default()
            }]
        );
        assert_eq!(snapshot.skills[0], None);
        assert_eq!(
            snapshot.skills[1],
            Some(SkillState {
                cooldown: Duration::from_millis(1500),
                castable: true
            })
        );
        assert_eq!(
            snapshot.skills[2],
            Some(SkillState {
                cooldown: Duration::ZERO,
                castable: false
            })
        );
        assert_eq!(CombatSnapshot::from_value(Value::Null), None);
    }

    #[test]
    fn the_rotation_skips_skills_that_are_cooling_or_unusable() {
        let mut fight = Fight {
            blocked: vec![3],
            cooling: [0, 0, 600, 0, 0, 0],
            ..Fight::default()
        };
        let mut rotation = Rotation::new(Profile::generic());
        assert_eq!(casts(&mut rotation, &mut fight, 6, 600), [1, 4, 2, 1, 4, 2]);
    }

    #[test]
    fn a_waiting_step_holds_the_rotation_until_its_cooldown_ends() {
        let mut fight = Fight {
            cooling: [0, 0, 0, 0, 400, 0],
            ..Fight::default()
        };
        let mut rotation = Rotation::new(profile(json!({
            "onCooldown": "skip",
            "steps": [{ "skill": 4, "onCooldown": "wait" }, { "skill": 1 }]
        })));
        assert_eq!(casts(&mut rotation, &mut fight, 4, 0), [4, 1, 4]);

        fight.cooling = [0, 400, 0, 0, 600, 0];
        let mut rotation = Rotation::new(profile(json!({
            "onCooldown": "skip",
            "steps": [{ "skill": 1 }, { "skill": 4, "onCooldown": "wait" }]
        })));
        assert_eq!(casts(&mut rotation, &mut fight, 4, 0), [4, 1]);
    }

    #[test]
    fn a_waiting_step_that_cannot_cast_is_skipped_instead() {
        let mut fight = Fight {
            blocked: vec![4],
            ..Fight::default()
        };
        let mut rotation = Rotation::new(profile(json!({
            "onCooldown": "wait",
            "steps": [{ "skill": 4 }, { "skill": 1 }]
        })));
        assert_eq!(casts(&mut rotation, &mut fight, 3, 0), [1, 1, 1]);
    }

    #[test]
    fn priority_steps_cast_first_without_moving_the_rotation() {
        let mut fight = Fight {
            allies: json!([{ "hp": 500, "maxHp": 1000 }]),
            ..Fight::default()
        };
        let mut rotation = Rotation::new(profile(json!({
            "onCooldown": "skip",
            "priority": [{ "skill": 2, "when": [{ "type": "hp", "of": "anyAlly", "atMost": "60%" }] }],
            "steps": [{ "skill": 1 }, { "skill": 3 }]
        })));
        assert_eq!(casts(&mut rotation, &mut fight, 4, 400), [2, 1, 2, 3]);
        fight.allies = json!([{ "hp": 900, "maxHp": 1000 }]);
        fight.cooling = [0; SLOTS];
        assert_eq!(casts(&mut rotation, &mut fight, 2, 400), [1, 3]);
    }

    #[test]
    fn a_priority_step_on_cooldown_never_stalls_the_rotation() {
        let mut fight = Fight {
            cooling: [0, 0, 0, 0, 0, 5000],
            ..Fight::default()
        };
        let mut rotation = Rotation::new(profile(json!({
            "onCooldown": "wait",
            "priority": [{ "skill": 5 }],
            "steps": [{ "skill": 1 }]
        })));
        assert_eq!(casts(&mut rotation, &mut fight, 3, 0), [1, 1, 1]);
    }

    #[test]
    fn conditions_read_points_percents_auras_and_their_values() {
        let mut fight = Fight {
            me: json!({
                "hp": 5000, "maxHp": 10000, "mp": 30, "maxMp": 100,
                "auras": [{ "name": "Spirit Power", "value": "40", "stack": 1 }, { "name": "Focus", "value": "on", "stack": 2 }]
            }),
            target: json!({ "auras": [{ "name": "Burn", "stack": 3 }] }),
            ..Fight::default()
        };
        for (condition, holds) in [
            (json!({ "type": "hp", "of": "me", "atMost": 6000 }), true),
            (json!({ "type": "hp", "of": "me", "atMost": "49%" }), false),
            (
                json!({ "type": "hp", "of": "anyAlly", "atLeast": 0 }),
                false,
            ),
            (json!({ "type": "mp", "atLeast": "30%" }), true),
            (
                json!({ "type": "aura", "on": "target", "name": "burn", "atLeast": 3 }),
                true,
            ),
            (
                json!({ "type": "aura", "on": "target", "name": "Poison", "atMost": 0 }),
                true,
            ),
            (
                json!({ "type": "aura", "on": "me", "name": "Spirit Power", "measure": "value", "atLeast": 40 }),
                true,
            ),
            (
                json!({ "type": "aura", "on": "me", "name": "Spirit Power", "atLeast": 2 }),
                false,
            ),
            (
                json!({ "type": "aura", "on": "me", "name": "Focus", "measure": "value", "atMost": 100 }),
                false,
            ),
            (
                json!({ "type": "aura", "on": "me", "name": "Gone", "measure": "value", "atMost": 0 }),
                true,
            ),
        ] {
            let mut rotation = Rotation::new(profile(json!({
                "onCooldown": "skip",
                "steps": [{ "skill": 1, "when": [condition.clone()] }]
            })));
            assert_eq!(
                !casts(&mut rotation, &mut fight, 1, 0).is_empty(),
                holds,
                "{condition}"
            );
        }
        fight.target = json!(null);
        let mut rotation = Rotation::new(profile(json!({
            "onCooldown": "skip",
            "steps": [{ "skill": 1, "when": [{ "type": "aura", "on": "target", "name": "Burn", "atMost": 0 }] }]
        })));
        assert_eq!(casts(&mut rotation, &mut fight, 1, 0), [1]);
    }

    #[test]
    fn a_pause_after_a_cast_holds_every_lane() {
        let mut fight = Fight::default();
        let mut rotation = Rotation::new(profile(json!({
            "onCooldown": "skip",
            "priority": [{ "skill": 5, "when": [{ "type": "hp", "of": "me", "atMost": "50%" }] }],
            "steps": [{ "skill": 1, "pauseAfter": 500 }, { "skill": 2 }]
        })));
        let start = Instant::now();
        let first = rotation.decide(&fight.snapshot(), start).unwrap();
        rotation.cast(first, start);
        fight.me["hp"] = json!(100);
        assert_eq!(
            rotation.decide(&fight.snapshot(), start + Duration::from_millis(400)),
            None
        );
        assert_eq!(
            rotation
                .decide(&fight.snapshot(), start + Duration::from_millis(500))
                .map(|cast| u8::from(cast.skill)),
            Some(5)
        );
    }

    #[test]
    fn a_trigger_answers_each_message_once_ahead_of_everything_else() {
        let mut fight = Fight::default();
        let mut rotation = Rotation::new(profile(json!({
            "onCooldown": "skip",
            "triggers": [{ "includes": "Prepares  a", "skill": 3 }],
            "priority": [{ "skill": 5 }],
            "steps": [{ "skill": 1, "pauseAfter": 9000 }]
        })));
        let start = Instant::now();
        let at = |millis| start + Duration::from_millis(millis);
        let skill = |cast: Option<Cast>| cast.map(|cast| u8::from(cast.skill));
        fight.blocked = vec![5];
        let first = rotation.decide(&fight.snapshot(), start).unwrap();
        rotation.cast(first, start);
        rotation.hear("The boss PREPARES a slam!", at(100));
        let answer = rotation.decide(&fight.snapshot(), at(200));
        assert_eq!(skill(answer), Some(3));
        rotation.cast(answer.unwrap(), at(200));
        assert_eq!(skill(rotation.decide(&fight.snapshot(), at(300))), None);
        fight.blocked = vec![3, 5];
        rotation.hear("prepares a slam", at(400));
        rotation.restart();
        assert_eq!(skill(rotation.decide(&fight.snapshot(), at(900))), None);
        fight.blocked = vec![5];
        assert_eq!(skill(rotation.decide(&fight.snapshot(), at(1300))), Some(3));
        rotation.hear("prepares a slam", at(2000));
        fight.blocked = vec![3, 5];
        assert_eq!(skill(rotation.decide(&fight.snapshot(), at(5100))), None);
        fight.blocked = vec![5];
        assert_eq!(skill(rotation.decide(&fight.snapshot(), at(5200))), None);
        assert_eq!(skill(rotation.decide(&fight.snapshot(), at(9000))), Some(1));
    }
}
