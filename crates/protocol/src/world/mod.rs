mod combat;
mod inventory;
mod quest;
mod room;
mod shop;
mod skills;

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use serde_json::Value;

use crate::wire::XtMessage;
use crate::{EntityId, ItemId, Message, MonMapId, QuestId, ShopId, encode::Boost, flex};

pub use combat::{ActionResult, Animation, Aura, Auras, CombatText, Target, Vitals};
pub(crate) use inventory::BankSnapshot;
pub use inventory::{Enhancement, Faction, InvCat, Inventory, Item};
pub use quest::{Quest, QuestProgress, Reward, Rewards};
pub use room::{CellMove, Monster, MonsterDef, Player, Room};
pub use shop::{Listing, Material, Shop};
pub use skills::{Boosts, Skill, Skills};

#[derive(Debug, PartialEq, Eq)]
pub enum LoginFailure {
    GameVersion(String),
    TemporaryLockout,
    MultiLogin,
    Rejected,
}

#[derive(Debug, PartialEq)]
pub enum WorldEvent {
    Malformed(&'static str),
    LoggedIn,
    LoginFailed(LoginFailure),
    LogoutWarning(u32),
    Server(String),
    Warning(String),
    Notify(String),
    AreaChanged,
    Moved(CellMove),
    UnresolvedDoor(i64),
    PlayerLeft(EntityId),
    MonsterKilled(MonMapId),
    MonsterRespawned(MonMapId),
    BoostChanged(Boost),
    Action(ActionResult),
    SkillResult {
        caster: Target,
        act_id: i64,
        result: i32,
    },
    Animation(Animation),
    CombatMessage {
        caster: Option<Target>,
        text: CombatText,
    },
    Reward {
        monster: Option<MonMapId>,
        gold: u64,
        exp: u64,
    },
    QuestAccepted(QuestId),
    QuestComplete {
        id: QuestId,
        success: bool,
        message: String,
    },
    DropOffered(ItemId),
    Purchased(ItemId),
}

pub const AFTER_COMBAT_WARNING: &str = "You cannot do that too soon after combat.";

pub(crate) fn is_slowdown(text: &str) -> bool {
    if text == AFTER_COMBAT_WARNING {
        return false;
    }
    ["please slow down", "too soon"].iter().any(|phrase| {
        text.as_bytes()
            .windows(phrase.len())
            .any(|part| part.eq_ignore_ascii_case(phrase.as_bytes()))
    })
}

const MAX_PENDING_PURCHASES: usize = 8;

struct PendingPurchase {
    item: Item,
    sent_ms: i64,
}

impl PendingPurchase {
    fn active(&self, now_ms: i64) -> bool {
        const PURCHASE_TIMEOUT_MS: i64 = 10_000;
        now_ms.saturating_sub(self.sent_ms) < PURCHASE_TIMEOUT_MS
    }
}

#[derive(Default, serde::Deserialize)]
pub struct Party {
    #[serde(rename = "pid", default, deserialize_with = "flex::opt_int")]
    pub id: Option<i32>,
    #[serde(default)]
    pub owner: String,
    #[serde(rename = "ul")]
    pub members: Vec<String>,
}

#[derive(Default)]
pub struct World {
    pub uid: Option<EntityId>,
    pub char_id: Option<i64>,
    pub username: String,
    pub server_time: String,
    pub party: Party,
    pub room: Room,
    pub target: Option<Target>,
    pub(crate) next_action: crate::encode::ActionId,
    pub skills: Skills,
    pub boosts: Boosts,
    pub gold: u64,
    pub coins: u64,
    pub exp: u64,
    pub exp_to_level: u64,
    pub member_days: i64,
    pub access_level: i32,
    pub activation: i32,
    pub loadouts: BTreeMap<String, serde_json::Map<String, Value>>,
    pub inventory: Inventory,
    pub quests: BTreeMap<QuestId, Quest>,
    pub accepted_quests: BTreeSet<QuestId>,
    pub progress: QuestProgress,
    pub shop: Option<Shop>,
    pub hair_shop: Option<ShopId>,
    pending_purchases: VecDeque<PendingPurchase>,
}

type Checked<T = ()> = Result<T, &'static str>;
type Events = Vec<WorldEvent>;

impl World {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reset_session(&mut self) {
        let epoch = self.inventory.bank_epoch().wrapping_add(1);
        *self = Self::default();
        self.inventory.epoch = epoch;
    }

    pub fn record_outgoing(&mut self, cmd: &str, args: &[&str], now_ms: i64) {
        match (cmd, args) {
            ("moveToCell", [cell, pad, ..]) => {
                self.jump_local(cell, pad);
            }
            ("mv", [x, y, ..]) => {
                if let (Ok(x), Ok(y), Some(me)) = (x.parse(), y.parse(), self.me_mut()) {
                    (me.x, me.y) = (x, y);
                }
            }
            ("gar", [act, targets, ..]) => {
                if let (Ok(id), Some((slot, target))) = (act.parse(), targets.split_once('>')) {
                    self.skills.cast(slot, id, now_ms);
                    if let Some(target) =
                        Target::parse(target.split(',').next().unwrap_or_default())
                        && !matches!(target, Target::Player(uid) if Some(uid) == self.uid)
                    {
                        self.target = Some(target);
                    }
                }
            }
            ("geia", [_, _, id, ..]) => {
                if let Ok(id) = id.parse() {
                    self.skills.equip_consumable(ItemId(id), now_ms);
                    for item in &mut self.inventory.items {
                        if item.kind.eq_ignore_ascii_case("Item")
                            && !item.link.eq_ignore_ascii_case("none")
                        {
                            item.equipped = item.id == ItemId(id);
                        }
                    }
                }
            }
            ("buyItem", [item, shop, listing, ..]) => {
                let item = item.parse::<i64>().ok();
                let listing = listing.parse::<i64>().ok();
                let Some(row) = self
                    .shop
                    .as_ref()
                    .filter(|s| Some(s.id.0) == shop.parse().ok())
                    .and_then(|s| {
                        s.items
                            .iter()
                            .find(|row| Some(row.id.0) == listing && Some(row.item.id.0) == item)
                    })
                else {
                    return;
                };
                self.pending_purchases.retain(|p| p.active(now_ms));
                if self.pending_purchases.len() == MAX_PENDING_PURCHASES {
                    self.pending_purchases.pop_front();
                }
                self.pending_purchases.push_back(PendingPurchase {
                    item: row.item.clone(),
                    sent_ms: now_ms,
                });
            }
            ("loadBank", _) => self.inventory.begin_bank_load(),
            _ => {}
        }
    }

    pub fn apply(&mut self, message: &Message<'_>, now_ms: i64) -> Vec<WorldEvent> {
        let mut events = Vec::new();
        self.apply_into(message, now_ms, &mut events);
        events
    }

    pub fn apply_into(&mut self, message: &Message<'_>, now_ms: i64, out: &mut Vec<WorldEvent>) {
        let result = match message {
            Message::Xml(xml) => {
                if xml.action == "logKO" {
                    self.login_failure(xml.error.as_deref().unwrap_or_default(), out);
                }
                Ok(())
            }
            Message::Xt(xt) => self.xt(xt, out),
            Message::Json { cmd, data } => self.json(cmd, data.get(), now_ms, out),
        };
        if let Err(section) = result {
            out.push(WorldEvent::Malformed(section));
        }
    }

    fn load_preferences(&mut self, mut prefs: Value) -> Checked {
        if prefs.flag("success")? != Some(true) {
            return Ok(());
        }
        let result = prefs
            .get_mut("result")
            .and_then(Value::as_object_mut)
            .ok_or("result")?;
        let rows = match result.remove("loadouts") {
            Some(Value::Object(rows)) => rows,
            Some(Value::Null) | None => Default::default(),
            _ => return Err("loadouts"),
        };
        self.loadouts = rows
            .into_iter()
            .filter_map(|(name, row)| match row {
                Value::Object(fields) if !name.is_empty() => Some((name, fields)),
                _ => None,
            })
            .collect();
        Ok(())
    }

    fn json(&mut self, cmd: &str, raw: &str, now_ms: i64, out: &mut Events) -> Checked {
        let data = || serde_json::from_str::<Value>(raw).map_err(|_| "object");
        match cmd {
            "ct" | "cb" => self.combat(raw, now_ms, out),
            "sars" => self.skill_result(raw, out),
            "aura+" | "aura++" | "aura+p" | "aura-" | "aura--" | "aura=" => {
                self.aura(raw, now_ms, out)
            }
            "clearAuras" => {
                if let Some(me) = self.me_mut() {
                    me.auras.clear_transient();
                }
                Ok(())
            }
            "loadPrefs" => self.load_preferences(data()?),
            "pa" => {
                let mut added: Party = serde_json::from_str(raw).map_err(|_| "pa")?;
                if self.party.id.is_none() && (added.id.is_none() || added.owner.is_empty()) {
                    return Err("pa");
                }
                added.members.retain_mut(|name| {
                    name.make_ascii_lowercase();
                    *name != self.username
                });
                self.party.id = self.party.id.or(added.id);
                if self.party.owner.is_empty() {
                    self.party.owner = added.owner;
                }
                self.party.members.extend(added.members);
                Ok(())
            }
            "pp" | "pr" => {
                let data = data()?;
                let removed = match cmd {
                    "pr" => Some(data["unm"].as_str().ok_or("unm")?),
                    _ => None,
                };
                if removed.is_some_and(|name| name.eq_ignore_ascii_case(&self.username)) {
                    self.party = Party::default();
                    return Ok(());
                }
                let owner = data["owner"].as_str().ok_or("owner")?;
                owner.clone_into(&mut self.party.owner);
                let members = &mut self.party.members;
                if let Some(name) = removed
                    && let Some(i) = members.iter().position(|m| m.eq_ignore_ascii_case(name))
                {
                    members.remove(i);
                }
                Ok(())
            }
            "pc" => {
                self.party = Party::default();
                Ok(())
            }
            "moveToArea" | "ga" | "gr" | "uotls" | "mtls" | "initUserData" | "initUserDatas"
            | "updateClass" => self.room_update(cmd, &data()?, now_ms, out),
            "sAct" | "stu" | "seia" => self.skills.update(cmd, &data()?, now_ms, out),
            "loadShop" | "loadHairShop" | "buyItem" | "enhanceItemShop" | "enhanceItemLocal" => {
                self.shop_update(cmd, &data()?, now_ms, out)
            }
            "getQuests" | "getQuests2" | "acceptQuest" | "ccqr" | "updateQuest"
            | "setAchievement" => self.quest_update(cmd, &data()?, out),
            "balance" | "updateGoldCoins" => self.balance(&data()?),
            "levelUp" => {
                let data = data()?;
                self.exp = data.num("xp")?.unwrap_or(self.exp);
                self.exp_to_level = data.num("intExpToLevel")?.unwrap_or(self.exp_to_level);
                if let Some(me) = self.me_mut() {
                    me.level = data.num("intLevel")?.unwrap_or(me.level);
                }
                Ok(())
            }
            "addGoldExp" => self.gain(&data()?, out),
            "loadInventoryBig" | "loadBank" | "bankFromInv" | "bankToInv" | "bankSwapInv"
            | "dropItem" | "addItems" | "getDrop" | "sellItem" | "removeItem" | "turnIn"
            | "equipItem" | "unequipItem" | "wearItem" | "unwearItem" | "wearLoadout" => {
                self.inventory_update(cmd, &data()?, out)
            }
            _ if let Some(boost) = Boost::from_command(cmd) => {
                self.boosts.update(boost, &data()?, now_ms, out)
            }
            _ => Ok(()),
        }
    }

    fn xt(&mut self, xt: &XtMessage<'_>, out: &mut Events) -> Checked {
        let first = || xt.arg(0).ok_or("argument");
        match xt.cmd {
            "loginResponse" => match crate::wire::xt_login_success(first()?) {
                Some(true) => {
                    let uid = xt
                        .arg(1)
                        .and_then(|s| s.parse().ok())
                        .filter(|&n| n > 0)
                        .ok_or("uid")?;
                    let name = xt.arg(2).filter(|s| !s.is_empty()).ok_or("username")?;
                    self.uid = Some(EntityId(uid));
                    self.username = name.to_ascii_lowercase();
                    self.server_time = xt.arg(4).unwrap_or_default().to_owned();
                    self.room.player_mut(name).uid = self.uid;
                    out.push(WorldEvent::LoggedIn);
                }
                Some(false) => self.login_failure(xt.arg(3).unwrap_or_default(), out),
                None => return Err("loginResponse"),
            },
            "multiLoginWarning" => out.push(WorldEvent::LoginFailed(LoginFailure::MultiLogin)),
            "logoutWarning" => out.push(WorldEvent::LogoutWarning(
                xt.arg(1).and_then(|s| s.parse().ok()).ok_or("lockout")?,
            )),
            "server" | "warning" | "notify" => {
                let text = first()?;
                if !self.pending_purchases.is_empty() && is_slowdown(text) {
                    self.allow_purchase_retry();
                }
                out.push(match xt.cmd {
                    "server" => WorldEvent::Server(text.into()),
                    "warning" => WorldEvent::Warning(text.into()),
                    _ => WorldEvent::Notify(text.into()),
                });
            }
            _ => return self.room_xt(xt, out),
        }
        Ok(())
    }

    fn login_failure(&self, text: &str, out: &mut Events) {
        let version = text
            .split_once("requires AQW game version ")
            .and_then(|(_, tail)| tail.split_ascii_whitespace().next())
            .map(|s| s.trim_end_matches('.'))
            .filter(|s| {
                s.split_once('.').is_some_and(|(a, b)| {
                    [a, b]
                        .iter()
                        .all(|part| !part.is_empty() && part.bytes().all(|c| c.is_ascii_digit()))
                })
            });
        let reason = if let Some(version) = version {
            LoginFailure::GameVersion(version.into())
        } else if text
            .trim_end()
            .ends_with("Access will be restored shortly.")
        {
            LoginFailure::TemporaryLockout
        } else {
            LoginFailure::Rejected
        };
        out.push(WorldEvent::LoginFailed(reason));
    }

    fn balance(&mut self, data: &Value) -> Checked {
        self.gold = data.num("intGold")?.unwrap_or(self.gold);
        self.coins = data.num("intCoins")?.unwrap_or(self.coins);
        self.exp = data.num("intExp")?.unwrap_or(self.exp);
        self.member_days = data.num("iUpgDays")?.unwrap_or(self.member_days);
        Ok(())
    }

    fn gain(&mut self, data: &Value, out: &mut Events) -> Checked {
        let gold = data.num("intGold")?.unwrap_or(0);
        let exp = data.num("intExp")?.unwrap_or(0);
        let monster = if data["typ"] == "m" {
            data.num("id")?.map(MonMapId)
        } else {
            None
        };
        self.gold = self.gold.saturating_add(gold);
        self.exp = self.exp.saturating_add(exp);
        if let Some(cp) = data.num::<u32>("iCP")? {
            if let Some(me) = self.me_mut() {
                me.class_points = me.class_points.saturating_add(cp);
            }
            if let Some(class) = self
                .inventory
                .items
                .iter_mut()
                .find(|i| i.equipped && i.pool() == InvCat::Class)
            {
                class.qty = class.qty.saturating_add(cp);
            }
        }
        if let Some(id) = data.num::<i64>("FactionID")?
            && let Some(faction) = self.inventory.factions.iter_mut().find(|f| f.id.0 == id)
        {
            faction.rep = faction
                .rep
                .saturating_add_signed(data.num("iRep")?.unwrap_or(0));
        }
        out.push(WorldEvent::Reward { monster, gold, exp });
        Ok(())
    }
}

trait Fields {
    fn num<T: TryFrom<i64>>(&self, key: &'static str) -> Checked<Option<T>>;
    fn required<T: TryFrom<i64>>(&self, key: &'static str) -> Checked<T> {
        self.num(key)?.ok_or(key)
    }
    fn flag(&self, key: &'static str) -> Checked<Option<bool>>;
    fn text(&self, key: &str) -> &str;
}

impl Fields for Value {
    fn num<T: TryFrom<i64>>(&self, key: &'static str) -> Checked<Option<T>> {
        flex::opt_int(&self[key]).map_err(|_| key)
    }

    fn flag(&self, key: &'static str) -> Checked<Option<bool>> {
        flex::opt_bool(&self[key]).map_err(|_| key)
    }

    fn text(&self, key: &str) -> &str {
        self[key].as_str().unwrap_or_default()
    }
}

fn rows(
    data: &Value,
    key: &'static str,
    out: &mut Events,
    mut visit: impl FnMut(Option<i64>, &Value, &mut Events) -> Checked,
) {
    let mut row = |id, value: &Value| {
        if !value.is_object() {
            out.push(WorldEvent::Malformed(key));
        } else if let Err(field) = visit(id, value, out) {
            out.push(WorldEvent::Malformed(field));
        }
    };
    match &data[key] {
        Value::Array(values) => values.iter().for_each(|v| row(None, v)),
        Value::Object(map) => map.iter().for_each(|(k, v)| row(k.parse().ok(), v)),
        Value::Null => {}
        _ => out.push(WorldEvent::Malformed(key)),
    }
}
