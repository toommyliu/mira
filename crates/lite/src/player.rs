use std::time::{Duration, Instant};

use mira_protocol::{EntityId, FactionId, ItemId, MonMapId, flex};
use serde::ser::SerializeMap;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;

use crate::aura::Auras;
use crate::combat::ITEM_SLOT;
use crate::party::Party;
use crate::quest::QuestProgress;
use crate::rank::rank;
use crate::room::{CombatState, Vitals};

const BOOST_LEAD: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    Server,
    Injected,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Me {
    pub id: EntityId,
    pub name: String,
    pub level: u32,
    pub injected_level: Option<u32>,
    pub exp: u64,
    pub exp_to_level: u64,
    pub gold: u64,
    pub coins: u64,
    pub member: bool,
    pub member_days: i64,
    pub class_name: String,
    pub class_points: u32,
    pub char_id: i64,
    pub aq: u32,
    pub access_level: u32,
    pub email_verified: bool,
    pub guild: Option<String>,
    pub created: String,
    pub gender: String,
    pub bag_slots: u32,
    pub house_slots: u32,
    pub bank_slots: u32,
    pub bank_count: u32,
    pub boosts: Boosts,
    pub hp: u32,
    pub max_hp: u32,
    pub mp: u32,
    pub max_mp: u32,
    pub state: CombatState,
    pub away: bool,
    pub stats: Stats,
    pub mana_rate: Option<f64>,
    pub party: Party,
    pub skills: Vec<Skill>,
    pub item_slot: Option<ItemId>,
    pub auras: Auras,
    pub quests: QuestProgress,
}

impl Me {
    pub fn class_rank(&self) -> u32 {
        rank(self.class_points)
    }

    pub fn apply(&mut self, patch: &Vitals) {
        self.hp = patch.hp.unwrap_or(self.hp);
        self.max_hp = patch.max_hp.unwrap_or(self.max_hp);
        self.mp = patch.mp.unwrap_or(self.mp);
        self.max_mp = patch.max_mp.unwrap_or(self.max_mp);
        self.state = patch.state.unwrap_or(self.state);
    }

    pub fn load(&mut self, data: &UserData, now: Instant) {
        for (kind, secs) in [
            (BoostKind::Xp, data.boost_xp),
            (BoostKind::Gold, data.boost_gold),
            (BoostKind::Rep, data.boost_rep),
            (BoostKind::ClassPoints, data.boost_class_points),
        ] {
            self.boosts.set(kind, secs, now);
        }
        self.level = data.level;
        self.injected_level = None;
        self.gold = data.gold;
        self.coins = data.coins;
        self.member = data.member_days >= 0;
        self.member_days = data.member_days;
        if !data.class_name.is_empty() {
            self.class_name.clone_from(&data.class_name);
        }
        self.class_points = data.class_points;
        self.char_id = data.char_id;
        self.aq = data.aq;
        self.access_level = data.access_level;
        self.email_verified = data.activation_flag == 5;
        self.guild = data
            .guild
            .as_ref()
            .and_then(|g| g.get("Name").and_then(Value::as_str))
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_owned);
        self.created.clone_from(&data.created);
        self.gender.clone_from(&data.gender);
        self.bag_slots = data.bag_slots;
        self.house_slots = data.house_slots;
        self.bank_slots = data.bank_slots;
        self.exp = data.exp;
        self.exp_to_level = data.exp_to_level;
        self.quests = QuestProgress::from_user_data(&data.rest);
    }

    pub fn gain(&mut self, reward: &Reward) -> Option<u32> {
        self.gold = self.gold.saturating_add(reward.gold);
        self.exp = self.exp.saturating_add(reward.exp);
        let gained = reward.class_points?;
        self.class_points = self.class_points.saturating_add(gained);
        Some(self.class_points)
    }

    pub fn level_up(&mut self, level: &LevelUp, origin: Origin) -> Option<u32> {
        match origin {
            Origin::Server => {
                if let Some(exp) = level.exp {
                    self.exp = exp;
                }
                if let Some(exp_to_level) = level.exp_to_level {
                    self.exp_to_level = exp_to_level;
                }
                self.level = level.level;
                self.injected_level = None;
                Some(self.level)
            }
            Origin::Injected => {
                self.injected_level = Some(level.level);
                None
            }
        }
    }

    pub fn apply_stats(&mut self, update: StatUpdate) {
        if let Some(s) = update.sta {
            self.stats.strength = s.strength.unwrap_or(self.stats.strength);
            self.stats.endurance = s.endurance.unwrap_or(self.stats.endurance);
            self.stats.dexterity = s.dexterity.unwrap_or(self.stats.dexterity);
            self.stats.intellect = s.intellect.unwrap_or(self.stats.intellect);
            self.stats.wisdom = s.wisdom.unwrap_or(self.stats.wisdom);
            self.stats.luck = s.luck.unwrap_or(self.stats.luck);
            self.stats.hit = s.hit.unwrap_or(self.stats.hit);
            self.stats.evasion = s.evasion.unwrap_or(self.stats.evasion);
            self.stats.crit = s.crit.unwrap_or(self.stats.crit);
            self.stats.haste = s.haste.unwrap_or(self.stats.haste);
            self.stats.attack_power = s.attack_power.unwrap_or(self.stats.attack_power);
            self.stats.spell_power = s.spell_power.unwrap_or(self.stats.spell_power);
            self.stats.critical_multiplier = s
                .critical_multiplier
                .unwrap_or(self.stats.critical_multiplier);
            self.mana_rate = s.mana_rate.or(self.mana_rate);
        }
        self.max_hp = update.max_hp.unwrap_or(self.max_hp);
        self.max_mp = update.max_mp.unwrap_or(self.max_mp);
    }

    pub fn learn_skills(&mut self, list: SkillList) -> bool {
        let filled = self
            .item_slot
            .and_then(|_| self.skills.iter().find(|s| s.slot == ITEM_SLOT).cloned());
        let mut skills = list.actions.active;
        for skill in &mut skills {
            if skill.slot == ITEM_SLOT {
                skill.unlocked = self.item_slot.is_some();
            }
        }
        self.skills = skills;
        let Some(slot) = filled else {
            return false;
        };
        match self.skills.iter_mut().find(|s| s.slot == ITEM_SLOT) {
            Some(incoming) => *incoming = slot,
            None => self.skills.push(slot),
        }
        true
    }

    pub fn load_item_slot(&mut self, slot: Skill) -> bool {
        if slot.slot != ITEM_SLOT {
            return false;
        }
        match self.skills.iter_mut().find(|s| s.slot == ITEM_SLOT) {
            Some(incoming) => *incoming = slot,
            None => self.skills.push(slot),
        }
        true
    }

    pub fn fill_item_slot(&mut self, item: ItemId, update: &SlotSkill) {
        self.item_slot = Some(item);
        let skill = match self.skills.iter_mut().find(|s| s.slot == ITEM_SLOT) {
            Some(skill) => skill,
            None => {
                self.skills.push(Skill {
                    slot: ITEM_SLOT.to_owned(),
                    name: String::new(),
                    cooldown_ms: 0,
                    mana: 0,
                    target: SkillTarget::Myself,
                    min_targets: 1,
                    max_targets: 1,
                    unlocked: true,
                    details: SkillDetails::default(),
                });
                self.skills.last_mut().unwrap()
            }
        };
        skill.unlocked = true;
        skill.cooldown_ms = update.cd.unwrap_or(skill.cooldown_ms);
        skill.mana = update.mp.unwrap_or(skill.mana);
        skill.target = update.tgt.unwrap_or(skill.target);
        skill.min_targets = update.min_targets.unwrap_or(1);
        skill.max_targets = update
            .max_targets
            .unwrap_or(1)
            .max(1)
            .max(skill.min_targets);
    }

    pub fn change_class(&mut self, class: &ClassChange) {
        self.class_name.clone_from(&class.class_name);
        self.class_points = class.class_points;
        self.auras.clear_passives();
    }

    pub fn balance(&mut self, balance: Balance) {
        self.gold = balance.gold.unwrap_or(self.gold);
        self.coins = balance.coins.unwrap_or(self.coins);
        self.exp = balance.exp.unwrap_or(self.exp);
    }

    pub fn spend(&mut self, amount: u64, coins: bool) {
        if coins {
            self.coins = self.coins.saturating_sub(amount);
        } else {
            self.gold = self.gold.saturating_sub(amount);
        }
    }

    pub fn receive(&mut self, amount: u64, coins: bool) {
        if coins {
            self.coins = self.coins.saturating_add(amount);
        } else {
            self.gold = self.gold.saturating_add(amount);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BoostKind {
    Xp = 0,
    Gold = 1,
    Rep = 2,
    ClassPoints = 3,
}

impl BoostKind {
    const ALL: [BoostKind; 4] = [
        BoostKind::Xp,
        BoostKind::Gold,
        BoostKind::Rep,
        BoostKind::ClassPoints,
    ];

    fn from_cmd(cmd: &str) -> Option<BoostKind> {
        match cmd {
            "xpboost" => Some(BoostKind::Xp),
            "gboost" => Some(BoostKind::Gold),
            "repboost" => Some(BoostKind::Rep),
            "cpboost" => Some(BoostKind::ClassPoints),
            _ => None,
        }
    }

    pub fn cmd(self) -> &'static str {
        match self {
            BoostKind::Xp => "xpboost",
            BoostKind::Gold => "gboost",
            BoostKind::Rep => "repboost",
            BoostKind::ClassPoints => "cpboost",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Boosts {
    ends: [Option<Instant>; 4],
}

impl Boosts {
    pub fn remaining(&self, kind: BoostKind, now: Instant) -> Duration {
        self.ends[kind as usize].map_or(Duration::ZERO, |end| end.saturating_duration_since(now))
    }

    pub fn ending(&self) -> impl Iterator<Item = (BoostKind, Instant)> + '_ {
        BoostKind::ALL
            .into_iter()
            .filter_map(|kind| Some((kind, self.ends[kind as usize]?.checked_sub(BOOST_LEAD)?)))
    }

    fn set(&mut self, kind: BoostKind, secs: u64, now: Instant) {
        self.ends[kind as usize] = (secs > 0)
            .then(|| now.checked_add(Duration::from_secs(secs)))
            .flatten();
    }

    pub fn apply(&mut self, cmd: &str, update: &BoostUpdate, now: Instant) {
        let Some(kind) = BoostKind::from_cmd(cmd) else {
            return;
        };
        let secs = if update.op == "+" { update.secs } else { 0 };
        self.set(kind, secs, now);
    }
}

impl Serialize for Boosts {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let now = Instant::now();
        let mut map = s.serialize_map(None)?;
        for kind in BoostKind::ALL {
            let left = self.remaining(kind, now);
            if !left.is_zero() {
                map.serialize_entry(&kind, &left.as_secs())?;
            }
        }
        map.end()
    }
}

#[derive(Deserialize)]
pub struct BoostUpdate {
    #[serde(default)]
    op: String,
    #[serde(rename = "iSecsLeft", default, deserialize_with = "flex::int")]
    secs: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Skill {
    #[serde(rename(deserialize = "ref"))]
    pub slot: String,
    #[serde(rename(deserialize = "nam"))]
    pub name: String,
    #[serde(rename(deserialize = "cd"), default, deserialize_with = "flex::int")]
    pub cooldown_ms: u32,
    #[serde(rename(deserialize = "mp"), default, deserialize_with = "flex::int")]
    pub mana: i32,
    #[serde(rename(deserialize = "tgt"))]
    pub target: SkillTarget,
    #[serde(
        rename(deserialize = "tgtMin"),
        default = "one",
        deserialize_with = "flex::int"
    )]
    pub min_targets: u32,
    #[serde(
        rename(deserialize = "tgtMax"),
        default = "one",
        deserialize_with = "positive_count"
    )]
    pub max_targets: u32,
    #[serde(
        rename(deserialize = "isOK"),
        default = "yes",
        deserialize_with = "flex::bool"
    )]
    pub unlocked: bool,
    #[serde(flatten)]
    pub details: SkillDetails,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SkillDetails {
    #[serde(default, deserialize_with = "flex::int")]
    pub id: i64,
    #[serde(rename(deserialize = "actID"), default, deserialize_with = "flex::int")]
    pub act_id: i64,
    #[serde(default, deserialize_with = "flex::float")]
    pub damage: f64,
    #[serde(default)]
    pub icon: String,
    #[serde(rename(deserialize = "desc"), default)]
    pub description: String,
    #[serde(default, deserialize_with = "flex::int")]
    pub range: u32,
    #[serde(default)]
    pub anim: String,
    #[serde(rename(deserialize = "typ"), default)]
    pub kind: String,
    #[serde(
        rename(deserialize = "skillLock"),
        default,
        deserialize_with = "flex::bool"
    )]
    pub skill_lock: bool,
    #[serde(rename(deserialize = "lock"), default, deserialize_with = "flex::bool")]
    pub locked: bool,
    #[serde(rename(deserialize = "sp"), default, deserialize_with = "flex::int")]
    pub spirit_power: u32,
    #[serde(rename(deserialize = "strl"), default)]
    pub strl: String,
    #[serde(rename(deserialize = "fx"), default)]
    pub fx: String,
    #[serde(rename(deserialize = "auto"), default, deserialize_with = "flex::bool")]
    pub auto: bool,
    #[serde(
        rename(deserialize = "forceResult"),
        default,
        deserialize_with = "flex::bool"
    )]
    pub force_result: bool,
    #[serde(rename(deserialize = "hide"), default, deserialize_with = "flex::bool")]
    pub hide: bool,
    #[serde(default, deserialize_with = "flex::int")]
    pub dps: i64,
    #[serde(default, deserialize_with = "flex::int")]
    pub aura_id: i64,
    #[serde(default)]
    pub filter: String,
}

fn one() -> u32 {
    1
}

fn positive_count<'de, D: Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
    Ok(flex::opt_int::<_, u32>(d)?.map_or(1, |count| count.max(1)))
}

fn yes() -> bool {
    true
}

fn not_member() -> i64 {
    -1
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SkillTarget {
    #[serde(rename(serialize = "hostile", deserialize = "h"))]
    Hostile,
    #[serde(rename(serialize = "friendly", deserialize = "f"))]
    Friendly,
    #[serde(rename(serialize = "self", deserialize = "s"))]
    Myself,
}

#[derive(Deserialize)]
pub struct InitUserData {
    pub uid: EntityId,
    pub data: UserData,
}

#[derive(Deserialize)]
pub struct UserData {
    #[serde(rename = "intLevel", deserialize_with = "flex::int")]
    level: u32,
    #[serde(rename = "intGold", deserialize_with = "flex::int")]
    gold: u64,
    #[serde(rename = "intCoins", default, deserialize_with = "flex::int")]
    coins: u64,
    #[serde(rename = "intExp", default, deserialize_with = "flex::int")]
    exp: u64,
    #[serde(rename = "intExpToLevel", default, deserialize_with = "flex::int")]
    exp_to_level: u64,
    #[serde(
        rename = "iUpgDays",
        default = "not_member",
        deserialize_with = "flex::int"
    )]
    member_days: i64,
    #[serde(rename = "strClassName", default)]
    class_name: String,
    #[serde(rename = "iCP", default, deserialize_with = "flex::int")]
    class_points: u32,
    #[serde(rename = "CharID", default, deserialize_with = "flex::int")]
    char_id: i64,
    #[serde(rename = "intAQ", default, deserialize_with = "flex::int")]
    aq: u32,
    #[serde(rename = "intAccessLevel", default, deserialize_with = "flex::int")]
    access_level: u32,
    #[serde(rename = "intActivationFlag", default, deserialize_with = "flex::int")]
    activation_flag: u32,
    #[serde(default)]
    guild: Option<Value>,
    #[serde(rename = "dCreated", default)]
    created: String,
    #[serde(rename = "strGender", default)]
    gender: String,
    #[serde(rename = "iBagSlots", default, deserialize_with = "flex::int")]
    bag_slots: u32,
    #[serde(rename = "iHouseSlots", default, deserialize_with = "flex::int")]
    house_slots: u32,
    #[serde(rename = "iBankSlots", default, deserialize_with = "flex::int")]
    bank_slots: u32,
    #[serde(rename = "iBoostXP", default, deserialize_with = "flex::int")]
    boost_xp: u64,
    #[serde(rename = "iBoostG", default, deserialize_with = "flex::int")]
    boost_gold: u64,
    #[serde(rename = "iBoostRep", default, deserialize_with = "flex::int")]
    boost_rep: u64,
    #[serde(rename = "iBoostCP", default, deserialize_with = "flex::int")]
    boost_class_points: u64,
    #[serde(flatten)]
    pub rest: serde_json::Map<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Stats {
    pub strength: f64,
    pub endurance: f64,
    pub dexterity: f64,
    pub intellect: f64,
    pub wisdom: f64,
    pub luck: f64,
    pub hit: f64,
    pub evasion: f64,
    pub crit: f64,
    pub haste: f64,
    pub attack_power: f64,
    pub spell_power: f64,
    pub critical_multiplier: f64,
}

#[derive(Deserialize)]
pub struct StatUpdate {
    pub sta: Option<StatValues>,
    #[serde(rename = "intHPMax", default, deserialize_with = "flex::opt_int")]
    pub max_hp: Option<u32>,
    #[serde(rename = "intMPMax", default, deserialize_with = "flex::opt_int")]
    pub max_mp: Option<u32>,
}

#[derive(Deserialize)]
pub struct StatValues {
    #[serde(rename = "$STR", default, deserialize_with = "flex::opt_float")]
    strength: Option<f64>,
    #[serde(rename = "$END", default, deserialize_with = "flex::opt_float")]
    endurance: Option<f64>,
    #[serde(rename = "$DEX", default, deserialize_with = "flex::opt_float")]
    dexterity: Option<f64>,
    #[serde(rename = "$INT", default, deserialize_with = "flex::opt_float")]
    intellect: Option<f64>,
    #[serde(rename = "$WIS", default, deserialize_with = "flex::opt_float")]
    wisdom: Option<f64>,
    #[serde(rename = "$LCK", default, deserialize_with = "flex::opt_float")]
    luck: Option<f64>,
    #[serde(rename = "$thi", default, deserialize_with = "flex::opt_float")]
    hit: Option<f64>,
    #[serde(rename = "$tdo", default, deserialize_with = "flex::opt_float")]
    evasion: Option<f64>,
    #[serde(rename = "$tcr", default, deserialize_with = "flex::opt_float")]
    crit: Option<f64>,
    #[serde(rename = "$tha", default, deserialize_with = "flex::opt_float")]
    haste: Option<f64>,
    #[serde(rename = "$ap", default, deserialize_with = "flex::opt_float")]
    attack_power: Option<f64>,
    #[serde(rename = "$sp", default, deserialize_with = "flex::opt_float")]
    spell_power: Option<f64>,
    #[serde(rename = "$scm", default, deserialize_with = "flex::opt_float")]
    critical_multiplier: Option<f64>,
    #[serde(rename = "$cmc", default, deserialize_with = "flex::opt_float")]
    mana_rate: Option<f64>,
}

#[derive(Deserialize)]
pub struct SkillList {
    pub actions: Actions,
}

#[derive(Deserialize)]
pub struct Actions {
    #[serde(default)]
    pub active: Vec<Skill>,
}

#[derive(Deserialize)]
pub struct SlotFilled {
    #[serde(rename = "sES", default)]
    pub slot: String,
    #[serde(rename = "ItemID", default)]
    pub item: Option<ItemId>,
    #[serde(flatten)]
    pub skill: SlotSkill,
}

#[derive(Deserialize)]
pub struct SlotSkill {
    #[serde(default, deserialize_with = "flex::opt_int")]
    cd: Option<u32>,
    #[serde(default, deserialize_with = "flex::opt_int")]
    mp: Option<i32>,
    #[serde(default)]
    tgt: Option<SkillTarget>,
    #[serde(rename = "tgtMin", default, deserialize_with = "flex::opt_int")]
    min_targets: Option<u32>,
    #[serde(rename = "tgtMax", default, deserialize_with = "flex::opt_int")]
    max_targets: Option<u32>,
}

#[derive(Deserialize)]
pub struct ClassChange {
    pub uid: EntityId,
    #[serde(rename = "sClassName")]
    pub class_name: String,
    #[serde(rename = "iCP", default, deserialize_with = "flex::int")]
    pub class_points: u32,
}

#[derive(Deserialize)]
pub struct Reward {
    #[serde(rename = "intGold", default, deserialize_with = "flex::int")]
    pub gold: u64,
    #[serde(rename = "intExp", default, deserialize_with = "flex::int")]
    pub exp: u64,
    #[serde(rename = "typ", default)]
    pub source: String,
    #[serde(rename = "iCP", default, deserialize_with = "flex::opt_int")]
    pub class_points: Option<u32>,
    #[serde(rename = "FactionID", default)]
    pub faction: Option<FactionId>,
    #[serde(rename = "iRep", default, deserialize_with = "flex::int")]
    pub rep: i64,
    #[serde(default)]
    pub id: Option<MonMapId>,
}

#[derive(Deserialize)]
pub struct LevelUp {
    #[serde(rename = "intLevel", deserialize_with = "flex::int")]
    pub level: u32,
    #[serde(rename = "xp", default, deserialize_with = "flex::opt_int")]
    pub exp: Option<u64>,
    #[serde(rename = "intExpToLevel", default, deserialize_with = "flex::opt_int")]
    pub exp_to_level: Option<u64>,
}

#[derive(Deserialize)]
pub struct Balance {
    #[serde(rename = "intGold", default, deserialize_with = "flex::opt_int")]
    pub gold: Option<u64>,
    #[serde(rename = "intCoins", default, deserialize_with = "flex::opt_int")]
    pub coins: Option<u64>,
    #[serde(rename = "intExp", default, deserialize_with = "flex::opt_int")]
    pub exp: Option<u64>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn user_data_defaults_missing_membership_to_false_and_preserves_class_name() {
        for (activation, verified) in [(0, false), (4, false), (5, true)] {
            let data: UserData = serde_json::from_value(json!({
                "intLevel": 1, "intGold": 0, "intAQ": "1",
                "intActivationFlag": activation, "strClassName": "Legion Revenant",
                "iBoostXP": i64::MAX
            }))
            .unwrap();
            let mut me = Me::default();
            me.load(&data, Instant::now());
            assert!(!me.member);
            assert_eq!(me.class_name, "Legion Revenant");
            assert_eq!(
                me.boosts.remaining(BoostKind::Xp, Instant::now()),
                Duration::ZERO
            );
            assert_eq!(me.aq, 1);
            assert_eq!(me.email_verified, verified);
        }
    }

    #[test]
    fn injected_level_up_preserves_authoritative_xp() {
        let mut me = Me {
            level: 10,
            exp: 18,
            exp_to_level: 50,
            ..Me::default()
        };
        let injected: LevelUp = serde_json::from_value(json!({"intLevel": 100})).unwrap();
        assert_eq!(me.level_up(&injected, Origin::Injected), None);
        assert_eq!(me.injected_level, Some(100));
        assert_eq!((me.level, me.exp, me.exp_to_level), (10, 18, 50));

        let server: LevelUp =
            serde_json::from_value(json!({"intLevel": 11, "xp": 0, "intExpToLevel": 80})).unwrap();
        assert_eq!(me.level_up(&server, Origin::Server), Some(11));
        assert_eq!(
            (me.level, me.injected_level, me.exp, me.exp_to_level),
            (11, None, 0, 80)
        );
    }

    #[test]
    fn skill_metadata_clamps_target_bounds_and_initializes_missing_item_slot() {
        let skill: Skill = serde_json::from_value(json!({
            "ref":"a1", "nam":"Strike", "tgt":"h", "typ":"s", "id":"7", "actID":9,
            "damage":"1.5", "icon":"strike", "desc":"Strike description", "range":301,
            "anim":"Cast,Attack", "tgtMin":0, "tgtMax":0, "skillLock":true, "lock":true, "sp":25
        }))
        .unwrap();
        assert_eq!(skill.min_targets, 0);
        assert_eq!(skill.max_targets, 1);
        assert!(skill.details.locked);
        assert_eq!(skill.details.spirit_power, 25);

        let mut me = Me::default();
        let update: SlotSkill =
            serde_json::from_value(json!({"cd": 6000, "mp": 0, "tgt": "h", "tgtMax": 0})).unwrap();
        me.fill_item_slot(ItemId(600), &update);
        assert_eq!(me.item_slot, Some(ItemId(600)));
        assert_eq!(me.skills.len(), 1);
        assert_eq!(me.skills[0].slot, ITEM_SLOT);
        assert_eq!(me.skills[0].cooldown_ms, 6000);
        assert_eq!(me.skills[0].max_targets, 1);
    }
}
