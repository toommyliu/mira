use std::fmt::{Display, Write};

use crate::{
    AreaId, CharItemId, EntityId, ItemId, MapItemId, MonMapId, QuestId, ShopId, ShopItemId,
};

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum EncodeError {
    #[error("invalid login field")]
    Login,
    #[error("invalid XT argument")]
    Argument,
    #[error("missing item or target IDs")]
    EmptyList,
    #[error("invalid quantity")]
    Quantity,
    #[error("cannot bank a class or equipped item")]
    NotBankable,
    #[error("no free bank slots")]
    BankFull,
    #[error("missing character item ID")]
    MissingCharItem,
}

pub fn version_check() -> &'static str {
    "<msg t='sys'><body action='verChk' r='0'><ver v='157' /></body></msg>\0"
}

pub fn login(user: &str, version: &str, token: &str) -> Result<String, EncodeError> {
    for field in [user, version, token] {
        if field.is_empty() || field.contains("]]>") || field.contains(['~', '\0', '\r', '\n']) {
            return Err(EncodeError::Login);
        }
    }
    let version = version
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && *v > 0.0)
        .ok_or(EncodeError::Login)?;
    Ok(format!(
        "<msg t='sys'><body action='login' r='0'><login z='zone_master'>\
         <nick><![CDATA[SPIDER#0001~{user}~{version}]]></nick>\
         <pword><![CDATA[{token}]]></pword></login></body></msg>\0"
    ))
}

fn arg(text: &str) -> Result<&str, EncodeError> {
    if text.contains(['%', '\0']) {
        return Err(EncodeError::Argument);
    }
    Ok(text)
}

pub fn first_join() -> &'static str {
    "%xt%zm%firstJoin%1%\0"
}

pub fn clear_ignore_list() -> &'static str {
    "%xt%zm%cmd%1%ignoreList%$clearAll%\0"
}

pub fn logout() -> &'static str {
    "%xt%zm%cmd%1%logout%\0"
}

pub fn goto(name: &str) -> Result<String, EncodeError> {
    Ok(format!("%xt%zm%cmd%1%goto%{}%\0", arg(name)?))
}

pub fn transfer_to(
    room: AreaId,
    user: &str,
    map: &str,
    cell: &str,
    pad: &str,
) -> Result<String, EncodeError> {
    Ok(format!(
        "%xt%zm%cmd%{room}%tfer%{}%{}%{}%{}%\0",
        arg(user)?,
        arg(map)?,
        arg(cell)?,
        arg(pad)?
    ))
}

pub fn transfer(user: &str, map: &str) -> Result<String, EncodeError> {
    Ok(format!("%xt%zm%cmd%1%tfer%{}%{}%\0", arg(user)?, arg(map)?))
}

#[derive(Debug, Copy, Clone, Default, PartialEq, Eq)]
pub struct ActionId(u8);

impl ActionId {
    pub fn value(self) -> u8 {
        self.0
    }

    pub fn next(self) -> Self {
        Self((self.0 + 1) % 251)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Monster(MonMapId),
    Player(EntityId),
}

pub const AUTO_ATTACK_SLOT: &str = "aa";
pub const CONSUMABLE_SLOT: &str = "i1";

pub enum Action<'a> {
    Skill(&'a str),
    Item(ItemId),
}

pub fn gar(id: ActionId, action: Action<'_>, targets: &[Target]) -> Result<String, EncodeError> {
    let slot = match action {
        Action::Skill(s) if s.is_empty() || s == CONSUMABLE_SLOT || s.contains([',', '>']) => {
            return Err(EncodeError::Argument);
        }
        Action::Skill(s) => arg(s)?,
        Action::Item(_) => CONSUMABLE_SLOT,
    };
    let mut packet = format!("%xt%zm%gar%1%{}%{slot}>", id.value());
    for (i, target) in targets.iter().enumerate() {
        if i > 0 {
            write!(packet, ",{slot}>").unwrap();
        }
        match target {
            Target::Monster(mon) => write!(packet, "m:{mon}"),
            Target::Player(user) => write!(packet, "p:{user}"),
        }
        .unwrap();
    }
    if let Action::Item(item) = action {
        write!(packet, "%{item}").unwrap();
    }
    packet.push_str("%wvz%\0");
    Ok(packet)
}

pub fn rest_request() -> &'static str {
    "%xt%zm%restRequest%1%%\0%xt%zm%emotea%1%rest%\0"
}

pub const fn afk_text(away: bool) -> &'static str {
    if away {
        "%xt%zm%afk%1%true%"
    } else {
        "%xt%zm%afk%1%false%"
    }
}

pub fn afk(away: bool) -> String {
    format!("{}\0", afk_text(away))
}

pub fn house(name: &str) -> Result<String, EncodeError> {
    Ok(format!("%xt%zm%house%1%{}%\0", arg(name)?))
}

macro_rules! boosts {
    ($($kind:ident => $cmd:literal, $key:literal),* $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum Boost {
            $($kind),*
        }

        impl Boost {
            pub(crate) const LOAD_KEYS: &[(Self, &str)] = &[$((Self::$kind, $key)),*];
            pub const COUNT: usize = Self::LOAD_KEYS.len();

            pub fn command(self) -> &'static str {
                match self {
                    $(Self::$kind => $cmd),*
                }
            }

            pub(crate) fn from_command(cmd: &str) -> Option<Self> {
                match cmd {
                    $($cmd => Some(Self::$kind),)*
                    _ => None,
                }
            }
        }
    };
}

boosts! {
    Experience => "xpboost", "iBoostXP",
    Gold => "gboost", "iBoostG",
    Reputation => "repboost", "iBoostRep",
    ClassPoints => "cpboost", "iBoostCP",
}

pub fn use_item(room: AreaId, item: ItemId) -> String {
    format!("%xt%zm%serverUseItem%{room}%+%{item}%\0")
}

pub fn end_boost(room: AreaId, boost: Boost) -> String {
    format!("%xt%zm%serverUseItem%{room}%-%{}%\0", boost.command())
}

pub fn move_to_cell(room: AreaId, cell: &str, pad: &str) -> Result<String, EncodeError> {
    Ok(format!(
        "%xt%zm%moveToCell%{room}%{}%{}%\0",
        arg(cell)?,
        arg(pad)?
    ))
}

pub fn walk(room: AreaId, x: i32, y: i32, speed: u32) -> String {
    format!("%xt%zm%mv%{room}%{x}%{y}%{speed}%\0")
}

pub fn mtcid(room: AreaId, id: i64) -> String {
    format!("%xt%zm%mtcid%{room}%{id}%\0")
}

fn list(cmd: &str, room: AreaId, ids: &[impl Display]) -> Result<String, EncodeError> {
    if ids.is_empty() {
        return Err(EncodeError::EmptyList);
    }
    let mut packet = format!("%xt%zm%{cmd}%{room}%");
    for id in ids {
        write!(packet, "{id}%").unwrap();
    }
    packet.push('\0');
    Ok(packet)
}

pub fn retrieve_user_data(room: AreaId, user: EntityId) -> String {
    format!("%xt%zm%retrieveUserData%{room}%{user}%\0")
}

pub fn retrieve_user_datas(room: AreaId, users: &[EntityId]) -> Result<String, EncodeError> {
    list("retrieveUserDatas", room, users)
}

pub fn retrieve_inventory(room: AreaId, user: EntityId) -> String {
    format!("%xt%zm%retrieveInventory%{room}%{user}%\0")
}

pub fn load_shop(room: AreaId, shop: ShopId) -> String {
    format!("%xt%zm%loadShop%{room}%{shop}%\0")
}

pub fn load_hair_shop(room: AreaId, shop: ShopId) -> String {
    format!("%xt%zm%loadHairShop%{room}%{shop}%\0")
}

#[derive(Clone, Copy)]
pub struct Listing {
    pub item: ItemId,
    pub shop: ShopId,
    pub shop_item: ShopItemId,
    pub bundle: u32,
    pub is_class: bool,
}

impl Listing {
    pub fn units(self, qty: u32) -> Result<u32, EncodeError> {
        let bundle = self.bundle.max(1);
        let units = if qty == 1 { bundle } else { qty };
        if units == 0 || !units.is_multiple_of(bundle) || self.is_class && units > 1 {
            return Err(EncodeError::Quantity);
        }
        Ok(units)
    }
}

pub fn buy_item(room: AreaId, listing: Listing, qty: u32) -> Result<String, EncodeError> {
    Ok(buy_item_raw(
        room,
        listing.item,
        listing.shop,
        listing.shop_item,
        listing.units(qty)?,
    ))
}

pub fn buy_item_raw(
    room: AreaId,
    item: ItemId,
    shop: ShopId,
    shop_item: ShopItemId,
    units: u32,
) -> String {
    format!("%xt%zm%buyItem%{room}%{item}%{shop}%{shop_item}%{units}%\0")
}

pub fn sell_item(
    room: AreaId,
    item: ItemId,
    qty: u32,
    stack: CharItemId,
) -> Result<String, EncodeError> {
    if qty == 0 {
        return Err(EncodeError::Quantity);
    }
    Ok(format!("%xt%zm%sellItem%{room}%{item}%{qty}%{stack}%\0"))
}

pub fn remove_item(
    room: AreaId,
    item: ItemId,
    stack: CharItemId,
    qty: u32,
) -> Result<String, EncodeError> {
    match qty {
        0 => Err(EncodeError::Quantity),
        1 => Ok(format!("%xt%zm%removeItem%{room}%{item}%{stack}%\0")),
        _ => Ok(format!("%xt%zm%removeItem%{room}%{item}%{stack}%{qty}%\0")),
    }
}

pub fn enhance_item_shop(
    room: AreaId,
    items: &[ItemId],
    enhancement: ItemId,
    shop: ShopId,
) -> Result<String, EncodeError> {
    let (first, rest) = items.split_first().ok_or(EncodeError::EmptyList)?;
    let mut packet = format!("%xt%zm%enhanceItemShop%{room}%{first}");
    for item in rest {
        write!(packet, ",{item}").unwrap();
    }
    write!(packet, "%{enhancement}%{shop}%\0").unwrap();
    Ok(packet)
}

pub fn enhance_item_local(room: AreaId, item: ItemId, enhancement: ItemId) -> String {
    format!("%xt%zm%enhanceItemLocal%{room}%{item}%{enhancement}%\0")
}

#[derive(Clone, Copy)]
pub struct BankItem {
    pub item: ItemId,
    pub stack: CharItemId,
    pub ac: bool,
    pub equipped: bool,
    pub is_class: bool,
}

#[derive(Clone, Copy)]
pub struct BankSpace {
    pub count: u32,
    pub slots: u32,
}

impl BankSpace {
    pub fn check_deposit(self, inv: BankItem, swap: Option<BankItem>) -> Result<(), EncodeError> {
        if swap.is_some_and(|bank| inv.stack.0 == 0 || bank.stack.0 == 0) {
            return Err(EncodeError::MissingCharItem);
        }
        if inv.equipped || inv.is_class {
            return Err(EncodeError::NotBankable);
        }
        let frees_slot = swap.is_some_and(|bank| !bank.ac);
        if !inv.ac && !frees_slot && self.count >= self.slots {
            return Err(EncodeError::BankFull);
        }
        Ok(())
    }
}

pub fn bank_from_inv(room: AreaId, inv: BankItem, space: BankSpace) -> Result<String, EncodeError> {
    space.check_deposit(inv, None)?;
    Ok(format!(
        "%xt%zm%bankFromInv%{room}%{}%{}%\0",
        inv.item, inv.stack
    ))
}

pub fn bank_to_inv(room: AreaId, item: ItemId, stack: CharItemId) -> String {
    format!("%xt%zm%bankToInv%{room}%{item}%{stack}%\0")
}

pub fn bank_swap_inv(
    room: AreaId,
    inv: BankItem,
    bank: BankItem,
    space: BankSpace,
) -> Result<String, EncodeError> {
    space.check_deposit(inv, Some(bank))?;
    Ok(format!(
        "%xt%zm%bankSwapInv%{room}%{}%{}%{}%{}%\0",
        inv.item, inv.stack, bank.item, bank.stack
    ))
}

pub fn equip_item(room: AreaId, item: ItemId) -> String {
    format!("%xt%zm%equipItem%{room}%{item}%\0")
}

pub fn unequip_item(room: AreaId, item: ItemId) -> String {
    format!("%xt%zm%unequipItem%{room}%{item}%\0")
}

pub fn wear_item(room: AreaId, item: ItemId) -> String {
    format!("%xt%zm%wearItem%{room}%{item}%\0")
}

pub fn unwear_item(room: AreaId, slot: &str) -> Result<String, EncodeError> {
    Ok(format!("%xt%zm%unwearItem%{room}%{}%\0", arg(slot)?))
}

fn loadout(
    room: AreaId,
    command: &str,
    name: &str,
    keep_colors: bool,
) -> Result<String, EncodeError> {
    if name.is_empty() {
        return Err(EncodeError::Argument);
    }
    Ok(format!(
        "%xt%zm%{command}%{room}%cmd%{}%{}%\0",
        arg(name)?,
        u8::from(keep_colors)
    ))
}

pub fn equip_loadout(room: AreaId, name: &str, keep_colors: bool) -> Result<String, EncodeError> {
    loadout(room, "equipLoadout", name, keep_colors)
}

pub fn wear_loadout(room: AreaId, name: &str, keep_colors: bool) -> Result<String, EncodeError> {
    loadout(room, "wearLoadout", name, keep_colors)
}

pub fn geia(
    room: AreaId,
    link: &str,
    meta: Option<&str>,
    item: ItemId,
) -> Result<String, EncodeError> {
    Ok(format!(
        "%xt%zm%geia%{room}%{}%{}%{item}%\0",
        arg(link)?,
        arg(meta.unwrap_or_default())?
    ))
}

pub fn accept_quest(room: AreaId, quest: QuestId) -> String {
    format!("%xt%zm%acceptQuest%{room}%{quest}%\0")
}

pub fn get_quests(room: AreaId, quests: &[QuestId]) -> Result<String, EncodeError> {
    list("getQuests", room, quests)
}

pub fn try_quest_complete(
    room: AreaId,
    quest: QuestId,
    reward: Option<ItemId>,
    special: bool,
    times: u32,
) -> Result<String, EncodeError> {
    if times == 0 {
        return Err(EncodeError::Quantity);
    }
    Ok(try_quest_complete_raw(
        room,
        quest,
        reward.unwrap_or(ItemId(-1)),
        special,
        i64::from(times),
    ))
}

pub fn try_quest_complete_raw(
    room: AreaId,
    quest: QuestId,
    reward: ItemId,
    special: bool,
    times: i64,
) -> String {
    format!("%xt%zm%tryQuestComplete%{room}%{quest}%{reward}%{special}%{times}%wvz%\0")
}

pub fn get_map_item(room: AreaId, item: MapItemId) -> String {
    format!("%xt%zm%getMapItem%{room}%{item}%\0")
}

pub fn get_monster_drops(room: AreaId, monster: MonMapId) -> String {
    format!("%xt%zm%getMonsterDrops%{room}%{monster}%\0")
}

pub fn get_drop(room: AreaId, item: ItemId) -> String {
    format!("%xt%zm%getDrop%{room}%{item}%\0")
}

pub fn aggro_mon(room: AreaId, monsters: &[MonMapId]) -> Result<String, EncodeError> {
    list("aggroMon", room, monsters)
}

pub fn res_player_timed(room: AreaId, user: EntityId) -> String {
    format!("%xt%zm%resPlayerTimed%{room}%{user}%\0")
}
