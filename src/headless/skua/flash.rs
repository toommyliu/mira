use std::collections::BTreeMap;

use mira_protocol::{ItemId, QuestId, ShopItemId, World, world::Listing};
use serde::Serialize;
use serde_json::Value as Json;

use super::super::{
    Login, combat::SLOTS, field, inventory::bag, items::house, object, quests::held,
};
use super::{BridgeError, ProtocolBackend, Result, Value, exports, rows};
use crate::{
    bridge::{AuthBackend, FlashBackend, GameAction, InventoryBackend, PlayerBackend, to_json},
    domain::Readiness,
};

enum Root {
    Uid,
    Bag,
    Temporary,
    House,
    Factions,
    BankCount,
    Position,
    Avatar,
    Player,
    Cell,
    Pad,
    MapFile,
    Room,
    Loading,
    WalkSpeed,
    Scale,
    Names,
    Players,
    Quests,
    Inventory,
    Bank,
    Shop,
    Skills,
    Lock,
    Servers,
    Username,
    Preferences,
    Lite,
    Popup,
    Hidden,
}

impl Root {
    fn parse<'a>(parts: &mut impl Iterator<Item = &'a str>) -> Option<Self> {
        Some(match parts.next()? {
            "world" => match parts.next()? {
                "myAvatar" => match parts.next()? {
                    "uid" => Self::Uid,
                    "items" => Self::Bag,
                    "tempitems" => Self::Temporary,
                    "houseitems" => Self::House,
                    "factions" => Self::Factions,
                    "iBankCount" => Self::BankCount,
                    "pMC" => Self::Position,
                    "objData" => Self::Avatar,
                    "dataLeaf" => Self::Player,
                    _ => return None,
                },
                "strFrame" => Self::Cell,
                "strPad" => Self::Pad,
                "strMapFileName" => Self::MapFile,
                "curRoom" => Self::Room,
                "mapLoadInProgress" => Self::Loading,
                "WALKSPEED" => Self::WalkSpeed,
                "SCALE" => Self::Scale,
                "areaUsers" => Self::Names,
                "uoTree" => Self::Players,
                "questTree" => Self::Quests,
                "invTree" => Self::Inventory,
                "bankinfo" if matches!(parts.next()?, "items" | "BankArray") => Self::Bank,
                "shopinfo" => Self::Shop,
                "actions" if parts.next()? == "active" => Self::Skills,
                "lock" => Self::Lock,
                _ => return None,
            },
            "serialCmd" if parts.next()? == "servers" => Self::Servers,
            "sfc" if parts.next()? == "myUserName" => Self::Username,
            "uoPref" => Self::Preferences,
            "litePreference" if parts.next()? == "data" => Self::Lite,
            "ui" => match parts.next()? {
                "mcPopup" if parts.next()? == "currentLabel" => Self::Popup,
                "monsterIcon" if parts.next()? == "redX" && parts.next()? == "visible" => {
                    Self::Hidden
                }
                _ => return None,
            },
            _ => return None,
        })
    }
}

fn leaf<'a>(
    row: impl Serialize,
    parts: impl Iterator<Item = &'a str>,
) -> serde_json::Result<String> {
    let mut keys = parts.peekable();
    if keys.peek().is_none() {
        return serde_json::to_string(&row);
    }
    let root = serde_json::to_value(row)?;
    let mut value = &root;
    while let Some(key) = keys.next() {
        value = match value {
            Json::Array(items) if key == "length" => {
                return serde_json::to_string(&keys.next().is_none().then_some(items.len()));
            }
            Json::Array(items) => key.parse::<usize>().ok().and_then(|i| items.get(i)),
            Json::Object(fields) => fields.get(key),
            _ => None,
        }
        .unwrap_or(&Json::Null);
    }
    serde_json::to_string(value)
}

fn array<'a, T, U: Serialize>(
    mut items: impl Iterator<Item = T>,
    row: impl Fn(T) -> U,
    mut parts: impl Iterator<Item = &'a str>,
) -> serde_json::Result<String> {
    match parts.next() {
        None => serde_json::to_string(&items.map(row).collect::<Vec<_>>()),
        Some("length") => leaf(items.count(), parts),
        Some(index) => leaf(
            index.parse().ok().and_then(|i| items.nth(i)).map(row),
            parts,
        ),
    }
}

fn quests<'a>(w: &World, mut parts: impl Iterator<Item = &'a str>) -> serde_json::Result<String> {
    let Some(key) = parts.next() else {
        let tree = w
            .quests
            .values()
            .map(|q| (q.id.0, rows::quest(q, rows::status(w, q))))
            .collect::<BTreeMap<_, _>>();
        return serde_json::to_string(&tree);
    };
    let Some(q) = key.parse().ok().and_then(|id| w.quests.get(&QuestId(id))) else {
        return Ok("null".into());
    };
    let status = rows::status(w, q);
    let mut parts = parts.peekable();
    if parts.next_if_eq(&"status").is_some() {
        return leaf(status, parts);
    }
    leaf(rows::quest(q, status), parts)
}

fn shop<'a>(w: &World, mut parts: impl Iterator<Item = &'a str>) -> serde_json::Result<String> {
    let Some(shop) = &w.shop else {
        return Ok("null".into());
    };
    match parts.next() {
        None => serde_json::to_string(&rows::shop(shop)),
        Some("items") => array(shop.items.iter(), rows::listing, parts),
        Some("ShopID") => leaf(shop.id, parts),
        Some("sName") => leaf(&shop.name, parts),
        Some("sField") => leaf(&shop.field, parts),
        Some("iIndex") => leaf(shop.index, parts),
        _ => Ok("null".into()),
    }
}

fn integer(value: &Value) -> Option<i64> {
    match value {
        Value::Number(n) if n.fract() == 0. => Some(*n as i64),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn flag(value: &Value) -> bool {
    match value {
        Value::Bool(on) => *on,
        Value::Number(n) => *n != 0.,
        Value::String(s) => matches!(s.as_str(), "true" | "1"),
        _ => false,
    }
}

fn quest_value(w: &World, slot: i64) -> i64 {
    u32::try_from(slot)
        .ok()
        .and_then(|s| w.progress.value(s))
        .map_or(-1, i64::from)
}

fn maximum_turn_ins(w: &World, id: QuestId) -> i32 {
    let Some(quest) = w.quests.get(&id) else {
        return 0;
    };
    if quest.turn_in.is_empty() {
        return -1;
    }
    let mut maximum = 250;
    for need in &quest.turn_in {
        let Some(item) = held(w, need.id).filter(|i| !i.equipped) else {
            return 0;
        };
        maximum = maximum.min(item.qty.checked_div(need.qty).unwrap_or(0));
    }
    maximum as i32
}

type Fields = BTreeMap<String, Value>;

fn quantity(row: &Fields, key: &str) -> Option<u32> {
    u32::try_from(integer(row.get(key)?)?).ok()
}

struct Selection<'a> {
    row: &'a Fields,
    item: ItemId,
    listing: Option<ShopItemId>,
    loaded: Option<&'a Listing>,
    bundle: u32,
    token: Option<(ItemId, u32)>,
}

impl<'a> Selection<'a> {
    fn read(w: &'a World, row: &'a Fields) -> Option<Self> {
        let item = ItemId(integer(row.get("ItemID")?)?);
        let listing = row.get("ShopItemID").and_then(integer).map(ShopItemId);
        let loaded = exports::listing(w, item, listing);
        let bundle = quantity(row, "iQty")
            .or_else(|| loaded.map(|l| l.item.qty))
            .unwrap_or(1)
            .max(1);
        let token = match (row.get("TokID").and_then(integer), quantity(row, "TokQty")) {
            (Some(id), Some(qty)) if id > 0 && qty > 0 => Some((ItemId(id), qty)),
            (None, None) => loaded.and_then(|l| l.token.as_ref()).map(|t| (t.id, t.qty)),
            _ => None,
        };
        Some(Self {
            row,
            item,
            listing,
            loaded,
            bundle,
            token,
        })
    }

    fn maximum(&self, w: &World) -> u64 {
        let item = self.loaded.map(|l| &l.item);
        let class = match self.row.get("sES") {
            Some(Value::String(slot)) => slot == "ar",
            _ => item.is_some_and(|i| i.slot == "ar"),
        };
        if class {
            return 1;
        }
        let number = |key| u64::try_from(integer(self.row.get(key)?)?).ok();
        let stack = number("iStk").unwrap_or_else(|| item.map_or(0, |i| i.max_stack.into()));
        let space = stack.saturating_sub(w.inventory.item(self.item).map_or(0, |i| i.qty.into()));
        let cost = number("iCost").unwrap_or_else(|| item.map_or(0, |i| i.cost));
        let coins = self
            .row
            .get("bCoins")
            .map_or_else(|| item.is_some_and(|i| i.coins), flag);
        let funds = if coins { w.coins } else { w.gold };
        let mut units = space.min(funds.checked_div(cost).unwrap_or(space));
        let bundle = u64::from(self.bundle);
        let batches = |id, qty| {
            w.inventory
                .item(id)
                .and_then(|i| i.qty.checked_div(qty))
                .map_or(0, u64::from)
        };
        if let Some(Value::List(materials)) = self.row.get("turnin") {
            for material in materials {
                let Value::Object(row) = material else {
                    return 0;
                };
                let Some(id) = row.get("ItemID").and_then(integer) else {
                    return 0;
                };
                let Some(qty) = quantity(row, "iQty") else {
                    return 0;
                };
                units = units.min(batches(ItemId(id), qty));
            }
            units = units.saturating_mul(bundle);
        } else if let Some(row) = self.loaded.filter(|l| !l.turn_in.is_empty()) {
            for material in &row.turn_in {
                units = units.min(batches(material.id, material.qty));
            }
            units = units.saturating_mul(bundle);
        }
        if let Some((id, qty)) = self.token {
            let have = held(w, id).map_or(0, |i| i.qty);
            units = units.min(u64::from(have / qty) * bundle);
        }
        units.min(space).min(100_000)
    }

    fn purchase(&self, w: &World, qty: u32) -> Option<String> {
        let slot = self
            .row
            .get("iQSindex")
            .and_then(integer)
            .or_else(|| self.loaded.map(|l| i64::from(l.item.quest_slot)));
        let required = self
            .row
            .get("iQSvalue")
            .and_then(integer)
            .or_else(|| self.loaded.map(|l| i64::from(l.item.quest_value)))
            .unwrap_or(0);
        if slot.is_some_and(|slot| slot >= 0 && quest_value(w, slot) < required) {
            return None;
        }
        if let Some((id, cost)) = self.token {
            let have = held(w, id).map_or(0, |i| i.qty);
            if have / cost < (qty / self.bundle).max(1) {
                return None;
            }
        }
        let room = w.room.id?;
        let shop = self
            .row
            .get("ShopID")
            .and_then(integer)
            .or_else(|| w.shop.as_ref().map(|s| s.id.0))?;
        let listing = self.listing?;
        Some(format!(
            "%xt%zm%buyItem%{room}%{}%{shop}%{listing}%{qty}%",
            self.item
        ))
    }
}

fn preference(value: Value) -> Json {
    match value {
        Value::Number(n) if n.fract() == 0. => Json::from(n as i64),
        Value::List(items) => Json::Array(items.into_iter().map(preference).collect()),
        Value::Object(fields) => Json::Object(
            fields
                .into_iter()
                .map(|(k, v)| (k, preference(v)))
                .collect(),
        ),
        other => to_json(other),
    }
}

impl ProtocolBackend<'_> {
    fn resolve<'a>(&self, path: &'a str, key: Option<&'a str>) -> Result<Option<String>> {
        let mut parts = path.split('.').chain(key);
        let root = Root::parse(&mut parts).ok_or(BridgeError::Unsupported(self.callback))?;
        let result = self.read(|w| match root {
            Root::Uid => leaf(w.uid, parts),
            Root::Bag => array(bag(w), rows::item, parts),
            Root::Temporary => array(w.inventory.temp.iter(), rows::item, parts),
            Root::House => array(house(w), rows::item, parts),
            Root::Bank => array(w.inventory.bank.iter(), rows::item, parts),
            Root::Factions => array(w.inventory.factions.iter(), rows::faction, parts),
            Root::BankCount => leaf(w.inventory.bank_count, parts),
            Root::Position => leaf(w.me().map(|me| rows::Position { x: me.x, y: me.y }), parts),
            Root::Avatar => leaf(rows::avatar(w), parts),
            Root::Player => leaf(w.me().map(|me| rows::player(w, me)), parts),
            Root::Cell => leaf(w.me().map(|p| &p.cell), parts),
            Root::Pad => leaf(w.me().map(|p| &p.pad), parts),
            Root::MapFile => leaf(&w.room.filename, parts),
            Root::Room => leaf(w.room.id, parts),
            Root::Loading => leaf(self.session.readiness() == Readiness::InWorld, parts),
            Root::WalkSpeed => {
                let speed = self
                    .connection()
                    .map_or(0, |link| link.client.walk_speed.get());
                leaf(if speed == 0 { 8 } else { speed }, parts)
            }
            Root::Scale => leaf(1, parts),
            Root::Names => array(w.room.players.keys(), std::convert::identity, parts),
            Root::Players => match parts.next() {
                Some(name) => leaf(
                    w.room
                        .players
                        .get(&name.to_ascii_lowercase())
                        .map(|p| rows::player(w, p)),
                    parts,
                ),
                None => serde_json::to_string(
                    &w.room
                        .players
                        .iter()
                        .map(|(name, p)| (name, rows::player(w, p)))
                        .collect::<BTreeMap<_, _>>(),
                ),
            },
            Root::Quests => quests(w, parts),
            Root::Inventory => match parts.next() {
                Some(key) => leaf(
                    key.parse()
                        .ok()
                        .and_then(|id| rows::inventory_item(w, ItemId(id))),
                    parts,
                ),
                None => serde_json::to_string(&rows::inventory(w)),
            },
            Root::Shop => shop(w, parts),
            Root::Skills => array(
                SLOTS
                    .into_iter()
                    .filter_map(|slot| w.skills.active.get(slot).map(|s| (slot, s))),
                |(slot, s)| rows::skill(slot, s),
                parts,
            ),
            Root::Lock => leaf(
                parts
                    .next()
                    .and_then(GameAction::named)
                    .map(|action| rows::Lock {
                        ts: self
                            .connection()
                            .map_or(0, |link| link.client.lock_started(action)),
                        cd: action.cooldown_ms(),
                    }),
                parts,
            ),
            Root::Servers => match &*self.session.login.borrow() {
                Login::Selecting(ticket) | Login::Selected(ticket) => {
                    array(ticket.servers.iter(), rows::server, parts)
                }
                _ => leaf(Vec::<()>::new(), parts),
            },
            Root::Username => leaf(&w.username, parts),
            Root::Preferences => {
                let flags = [
                    ("bGoto", 4),
                    ("bFriend", 7),
                    ("bParty", 8),
                    ("bGuild", 9),
                    ("bWhisper", 10),
                    ("bDuel", 13),
                ];
                let bits = w
                    .progress
                    .achievements
                    .get("ia1")
                    .copied()
                    .unwrap_or_default();
                let prefs = flags.map(|(name, bit)| (name, bits & (1 << bit) == 0));
                match parts.next() {
                    Some(key) => leaf(
                        prefs
                            .into_iter()
                            .find(|(name, _)| *name == key)
                            .map(|(_, on)| on),
                        parts,
                    ),
                    None => serde_json::to_string(&BTreeMap::from(prefs)),
                }
            }
            Root::Lite => leaf(&*self.session.preferences.borrow(), parts),
            Root::Popup => leaf(
                self.connection()
                    .is_ok_and(|link| link.client.bank_open.get())
                    .then_some("Bank"),
                parts,
            ),
            Root::Hidden => leaf(true, parts),
        });
        result.map(Some).map_err(|e| self.error(e))
    }

    fn write_property(&self, parent: &str, key: &str, value: Value) -> Result<()> {
        match (parent, key) {
            ("world", "WALKSPEED") => {
                let speed = integer(&value)
                    .and_then(|n| u32::try_from(n).ok())
                    .ok_or_else(|| self.error("invalid walk speed"))?;
                self.connection()?.client.walk_speed.set(speed);
            }
            ("world", "questTree") if matches!(&value, Value::Object(row) if row.is_empty()) => {
                self.connection()?
                    .handle
                    .forget_quests()
                    .map_err(|e| self.error(e))?;
            }
            ("world", "SCALE")
            | ("ui.mcFPS", "visible")
            | ("world.myAvatar.pMC.pname.ti" | "world.myAvatar.pMC.pname.tg", "textColor")
            | ("ui.mcInterface.mcGold.strGold", "text")
            | (
                "world.myAvatar.objData",
                "intGold" | "intCoins" | "strClassName" | "iRank" | "intAccessLevel",
            )
            | ("world.myAvatar.objData.eqp", _) => {}
            _ if parent == "litePreference.data" || parent.starts_with("litePreference.data.") => {
                let mut prefs = self.session.preferences.borrow_mut();
                let mut parts = parent.split('.').skip(2).chain([key]);
                let mut entry = prefs.entry(parts.next().unwrap()).or_insert(Json::Null);
                for part in parts {
                    entry = match entry {
                        Json::Null | Json::Object(_) => &mut entry[part],
                        Json::Array(items) => part
                            .parse::<usize>()
                            .ok()
                            .and_then(|i| items.get_mut(i))
                            .ok_or_else(|| self.error("invalid preference index"))?,
                        _ => return Err(self.error("invalid preference path")),
                    };
                }
                *entry = preference(value);
            }
            _ => return Err(BridgeError::Unsupported(self.callback)),
        }
        Ok(())
    }
}

impl FlashBackend for ProtocolBackend<'_> {
    fn get_game_object(&self, path: String) -> Result<Option<String>> {
        self.resolve(&path, None)
    }

    fn get_game_object_key(&self, path: String, key: String) -> Result<Option<String>> {
        self.resolve(&path, Some(&key))
    }

    fn get_array_object(&self, path: String, index: i32) -> Result<Option<String>> {
        self.resolve(&path, Some(&index.to_string()))
    }

    fn get_game_object_s(&self, path: String) -> Result<Option<String>> {
        match path.as_str() {
            "serverIP" => {
                let login = self.session.login.borrow();
                let server = self.get_current_server()?;
                let host = match &*login {
                    Login::Selected(ticket) => ticket
                        .servers
                        .iter()
                        .find(|s| Some(&s.name) == server.as_ref())
                        .map(|s| &s.host),
                    _ => None,
                };
                self.json(host)
            }
            "loginInfo.strUsername" => self.json(self.get_username()?),
            "loginInfo.strPassword" => self.json(self.get_password()?),
            _ if path.starts_with("loginInfo.") => Ok(Some("null".into())),
            _ => Err(BridgeError::Unsupported(self.callback)),
        }
    }

    fn is_null(&self, path: String) -> Result<bool> {
        match path.as_str() {
            "world" => Ok(self.session.readiness() == Readiness::Offline),
            "world.myAvatar" => Ok(self.read(|w| w.me().is_none())),
            _ => Ok(self.resolve(&path, None)?.as_deref() == Some("null")),
        }
    }

    fn select_array_objects(&self, path: String, selector: String) -> Result<Option<String>> {
        if path != "world.map.currentScene.labels" || selector != "name" {
            return Err(BridgeError::Unsupported(self.callback));
        }
        self.read(|w| {
            self.json(
                w.room
                    .map
                    .iter()
                    .flat_map(|map| map.cells.iter().map(|c| &c.name))
                    .collect::<Vec<_>>(),
            )
        })
    }

    fn call_game_function(&self, path: String, args: Vec<Value>) -> Result<Option<String>> {
        let number = |value| integer(value).ok_or_else(|| self.error("expected an integer"));
        match (path.as_str(), args.as_slice()) {
            ("loaderInfo.applicationDomain.hasDefinition", [Value::String(name)]) => {
                return self.json(name == "InvCat");
            }
            ("loaderInfo.applicationDomain.getDefinition", [Value::String(name)])
                if name == "InvCat" =>
            {
                return Ok(Some(
                    r#"{"MISC_TYPES":["Item","Note","Quest Item","Resource"]}"#.into(),
                ));
            }
            ("world.getQuestValue", [slot]) => {
                let slot = number(slot)?;
                return self.json(self.read(|w| w.me().map(|_| quest_value(w, slot))));
            }
            ("world.getAchievement", [Value::String(field), index]) => {
                let index = number(index)?;
                return self.json(self.read(|w| match w.progress.achievements.get(field) {
                    Some(bits) if (0..32).contains(&index) => ((bits >> index) & 1) as i32,
                    _ => -1,
                }));
            }
            ("world.maximumQuestTurnIns", [id]) => {
                let id = QuestId(number(id)?);
                return self.json(self.read(|w| maximum_turn_ins(w, id)));
            }
            ("world.maximumShopBuys", [Value::Null]) => return self.json(0),
            ("world.maximumShopBuys", [Value::Object(row)]) => {
                return self.json(
                    self.read(|w| Selection::read(w, row).map_or(0, |item| item.maximum(w))),
                );
            }
            ("world.sendBuyItemRequestWithQuantity", [Value::Object(request)]) => {
                if request.get("accept").is_some_and(flag) {
                    let Some(Value::Object(row)) = request.get("iSel") else {
                        return Err(self.error("missing shop selection"));
                    };
                    let qty = quantity(request, "iQty")
                        .ok_or_else(|| self.error("invalid purchase quantity"))?;
                    if let Some(packet) = self.read(|w| Selection::read(w, row)?.purchase(w, qty)) {
                        self.packet(packet)?;
                        self.connection()?
                            .client
                            .start_lock(GameAction::BuyItem, self.session.now());
                    }
                }
            }
            ("world.tryQuestComplete", [id, item, special, times]) => {
                let room = self
                    .read(|w| w.room.id)
                    .ok_or(BridgeError::NotReady(self.callback))?;
                self.packet(format!(
                    "%xt%zm%tryQuestComplete%{room}%{}%{}%{}%{}%wvz%",
                    number(id)?,
                    number(item)?,
                    flag(special),
                    number(times)?
                ))?;
            }
            ("world.abandonQuest", [id]) => {
                self.connection()?
                    .handle
                    .abandon_quest(QuestId(number(id)?))
                    .map_err(|e| self.error(e))?;
            }
            ("world.goto", [Value::String(name)]) => {
                self.go_to_player(name.clone())?;
            }
            ("login", [Value::String(user), Value::String(pass)]) => {
                self.login(user.clone(), pass.clone())?;
            }
            ("sfc.sendString", [Value::String(packet)]) => self.packet(packet.clone())?,
            ("world.approachTarget", []) => {
                if let Some(target) = self.read(|w| w.target) {
                    self.engage(target)?;
                }
            }
            ("world.testAction", [_]) => {
                self.cast(5, None, None, false)?;
            }
            ("toggleItemEquip" | "world.toggleItemEquip", [Value::Object(row)]) => {
                let id = row
                    .get("ItemID")
                    .and_then(integer)
                    .ok_or_else(|| self.error("missing item ID"))?;
                let selector = object([field("itemId", id)]);
                let changed =
                    if self.read(|w| w.inventory.item(ItemId(id)).is_some_and(|i| i.equipped)) {
                        self.unequip(selector)?
                    } else {
                        self.equip(selector)?
                    };
                return self.json(changed);
            }
            ("world.myAvatar.getCPByID", [id]) => {
                let id = ItemId(number(id)?);
                return self
                    .json(self.read(|w| w.inventory.item(id).map_or(-1, |i| i64::from(i.qty))));
            }
            ("world.myAvatar.getRep", [query]) => {
                let query = integer(query).map_or_else(|| query.clone(), Value::from);
                return self.json(self.get_faction_rep(query)?);
            }
            ("world.myAvatar.isEmailVerified", []) => {
                return self.json(self.read(|w| w.activation == 5));
            }
            (
                "world.toggleMonsters"
                | "world.toggleQuestLog"
                | "world.reloadCurrentMap"
                | "world.loadMap"
                | "world.myAvatar.addItem"
                | "world.myAvatar.loadMovieAtES",
                _,
            ) => {}
            _ => return Err(BridgeError::Unsupported(self.callback)),
        }
        Ok(Some("null".into()))
    }

    fn call_game_function0(&self, path: String) -> Result<Option<String>> {
        self.call_game_function(path, Vec::new())
    }

    fn set_array_object(&self, path: String, index: i32, value: Value) -> Result<()> {
        self.write_property(&path, &index.to_string(), value)
    }

    fn set_game_object(&self, path: String, value: Value) -> Result<()> {
        let (parent, key) = path
            .rsplit_once('.')
            .ok_or(BridgeError::Unsupported(self.callback))?;
        self.write_property(parent, key, value)
    }

    fn set_game_object_key(&self, path: String, key: String, value: Value) -> Result<()> {
        self.write_property(&path, &key, value)
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        bridge::{self, BridgeError, flash},
        domain::Readiness,
        headless::testing::Game,
    };
    use mira_protocol::testing::{MAP, map_swf};
    use serde_json::{Value, json};

    fn read(game: &Game, path: &str) -> Value {
        let result = flash::get_game_object(&game.bridge, path).unwrap().unwrap();
        serde_json::from_str(&result).unwrap()
    }

    #[tokio::test]
    async fn avatar_and_world_reads_preserve_json_types_and_missing_fields() {
        let game = Game::new().await;
        let b = &game.bridge;
        assert!(flash::is_null(b, "world").unwrap());
        let _peer = game
            .ready(
                r#"[{"ItemID":7,"sName":"Pin","sIcon":"round","sLink":"pin","sFile":"pin.swf"},
            {"ItemID":8,"sType":"Wall Item"}]"#,
            )
            .await;
        game.inject(r#""cmd":"initUserData","uid":101,"data":{"strUsername":"Aster","CharID":201,"intGold":24,
            "iCP":3600,"intLevel":17,"intMP":79,"intMPMax":100,"iUpgDays":9,"guild":{"Name":"Vale"},"ia1":1296}"#).await;
        game.inject(r#""cmd":"uotls","unm":"aster","o":{"tx":42,"ty":10,"intHP":77,"afk":true}"#)
            .await;
        game.inject(r#""cmd":"stu","sta":{"$tha":0.25,"$STR":17}"#)
            .await;
        assert!(!flash::is_null(b, "world").unwrap());
        assert_eq!(
            flash::get_game_object(b, "world.strFrame")
                .unwrap()
                .unwrap(),
            r#""Enter""#
        );
        for (path, expected) in [
            ("world.curRoom", json!(42)),
            ("world.strPad", json!("Spawn")),
            ("world.mapLoadInProgress", json!(false)),
            ("world.WALKSPEED", json!(8)),
            ("world.SCALE", json!(1)),
            ("world.myAvatar.uid", json!(101)),
            ("world.myAvatar.pMC.x", json!(42)),
            ("world.myAvatar.pMC.y", json!(10)),
            ("world.myAvatar.iBankCount", json!(0)),
            ("world.myAvatar.objData.intGold", json!(24)),
            ("world.myAvatar.objData.iUpgDays", json!(9)),
            ("world.myAvatar.objData.CharID", json!(201)),
            ("world.myAvatar.objData.iRank", json!(3)),
            ("world.myAvatar.objData.guild.Name", json!("Vale")),
            ("world.myAvatar.objData.intMP", json!(79)),
            ("world.myAvatar.dataLeaf.intMPMax", json!(100)),
            ("world.myAvatar.dataLeaf.afk", json!(true)),
            ("world.myAvatar.dataLeaf.sta.$STR", json!(17)),
            ("world.myAvatar.dataLeaf.sta.$tha", json!(0.25)),
            ("world.uoTree.aster.intHP", json!(77)),
            ("world.uoTree.aster.intLevel", json!(17)),
            ("world.areaUsers", json!(["aster"])),
            ("world.areaUsers.length", json!(1)),
            ("sfc.myUserName", json!("aster")),
            ("world.invTree.7.sIcon", json!("round")),
            ("world.myAvatar.items.length", json!(1)),
            ("world.myAvatar.houseitems.length", json!(1)),
            ("world.myAvatar.items.0.sLink", json!("pin")),
            ("world.myAvatar.items.1", Value::Null),
            ("world.myAvatar.tempitems.length", json!(0)),
            ("world.myAvatar.objData.unset", Value::Null),
            ("ui.mcPopup.currentLabel", Value::Null),
            ("ui.monsterIcon.redX.visible", json!(true)),
            ("uoPref.bGoto", json!(false)),
            ("uoPref.bFriend", json!(true)),
            ("uoPref.bParty", json!(false)),
            ("uoPref.bGuild", json!(true)),
            ("uoPref.bWhisper", json!(false)),
            ("uoPref.bDuel", json!(true)),
        ] {
            assert_eq!(read(&game, path), expected, "{path}");
        }
        for (path, expected) in [
            ("serverIP", "127.0.0.1"),
            ("loginInfo.strUsername", "Aster"),
            ("loginInfo.strPassword", "a+b &c"),
        ] {
            let text = flash::get_game_object_s(b, path).unwrap().unwrap();
            assert_eq!(serde_json::from_str::<String>(&text).unwrap(), expected);
        }
        flash::set_game_object_key(b, "litePreference.data.dOptions", "show.names", true.into())
            .unwrap();
        assert_eq!(
            flash::get_game_object_key(b, "litePreference.data.dOptions", "show.names"),
            Ok(Some("true".into()))
        );
        assert!(flash::is_null(b, "litePreference.data.missing").unwrap());
        assert!(bridge::bank::open(b).unwrap());
        assert_eq!(read(&game, "ui.mcPopup.currentLabel"), "Bank");
        assert_eq!(
            flash::get_game_object(b, "world.unknown.path"),
            Err(BridgeError::Unsupported("flash.getGameObject"))
        );
        flash::set_game_object(b, "world.WALKSPEED", 20.into()).unwrap();
        assert_eq!(read(&game, "world.WALKSPEED"), 20);
        assert_eq!(
            flash::call_game_function0(b, "openArmorCustomize"),
            Err(BridgeError::Unsupported("flash.callGameFunction0"))
        );
    }

    #[tokio::test]
    async fn dictionary_keys_and_indexes_select_the_same_rows_as_dotted_paths() {
        let game = Game::new().await;
        let _peer = game.ready(r#"[{"ItemID":8,"sName":"Gem"}]"#).await;
        game.inject(
            r#""cmd":"getQuests","quests":[{"QuestID":17,"turnin":[{"ItemID":8,"iQty":2}],
            "oRewards":{"itemsS":{"11":{"sName":"Badge","iQty":4}}}}]"#,
        )
        .await;
        game.inject(r#""cmd":"addItems","items":[{"ItemID":9,"iQty":3,"bTemp":1}]"#)
            .await;
        game.inject(r#""cmd":"dropItem","items":[{"ItemID":10,"sName":"Ring","iQty":2}]"#)
            .await;
        let tree = read(&game, "world.invTree");
        for (key, qty) in [("8", 1), ("9", 3), ("10", 0), ("11", 0)] {
            assert_eq!(tree[key]["iQty"], qty);
            assert_eq!(read(&game, &format!("world.invTree.{key}")), tree[key]);
        }
        assert_eq!(tree["11"]["sName"], "Badge");
        let b = &game.bridge;
        assert!(flash::is_null(b, "world.questTree.17.status").unwrap());
        game.inject(r#""cmd":"acceptQuest","QuestID":17,"bSuccess":1"#)
            .await;
        assert!(!flash::is_null(b, "world.questTree.17.status").unwrap());
        assert_eq!(read(&game, "world.questTree.17.status"), "p");
        assert_eq!(read(&game, "world.questTree.17.turnin.0.iQty"), 2);
        assert_eq!(read(&game, "world.questTree.17.turnin.length"), 1);
        assert_eq!(read(&game, "world.questTree.17.unknown"), Value::Null);
        assert_eq!(read(&game, "world.questTree.999"), Value::Null);
        assert_eq!(
            flash::get_game_object_key(b, "world.questTree", "17"),
            flash::get_game_object(b, "world.questTree.17")
        );
        assert_eq!(
            flash::get_array_object(b, "world.myAvatar.items", 0),
            flash::get_game_object(b, "world.invTree.8")
        );
        assert_eq!(
            flash::get_array_object(b, "world.myAvatar.items", -1),
            Ok(Some("null".into()))
        );
    }

    #[tokio::test]
    async fn a_purchase_sets_the_action_timestamp_in_milliseconds() {
        let game = Game::new().await;
        let mut peer = game.ready("[]").await;
        game.inject(r#""cmd":"loadShop","shopinfo":{"ShopID":45,"items":[{"ShopItemID":1,"ItemID":3,"sName":"Gem"}]}"#).await;
        assert_eq!(read(&game, "world.lock.buyItem"), json!({"cd":1000,"ts":0}));
        assert_eq!(read(&game, "world.lock.tfer.cd"), 3000);
        assert_eq!(read(&game, "world.shopinfo.items.0.sName"), "Gem");
        game.clock.set(1_700_000_000_123);
        assert!(
            bridge::shops::buy(
                &game.bridge,
                bridge::from_json(json!({"shopItemId":1})),
                None
            )
            .unwrap()
        );
        peer.expect("%xt%zm%buyItem%42%3%45%1%1%").await;
        game.clock.advance(750);
        assert_eq!(
            read(&game, "world.lock.buyItem"),
            json!({"cd":1000,"ts":1_700_000_000_123_i64})
        );
    }

    #[tokio::test]
    #[expect(
        clippy::disallowed_methods,
        reason = "the map API requests the names of every scene label"
    )]
    async fn scene_label_selection_uses_loaded_map_cells() {
        let game = Game::new().await;
        let mut peer = game.connect().await;
        peer.enter_area(
            r#""cmd":"moveToArea","areaId":42,"strMapFileName":"Town/Hall.swf""#,
            "[]",
        )
        .await;
        game.until(|| game.session.readiness() == Readiness::InWorld)
            .await;
        assert_eq!(read(&game, "world.mapLoadInProgress"), true);
        game.server.http.reply(MAP, 200, map_swf()).await;
        game.until(|| game.session.readiness() == Readiness::Ready)
            .await;
        assert_eq!(read(&game, "world.strMapFileName"), "Town/Hall.swf");
        assert_eq!(
            flash::select_array_objects(&game.bridge, "world.map.currentScene.labels", "name"),
            Ok(Some(r#"["Enter","Hall"]"#.into()))
        );
    }
}
