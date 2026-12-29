use std::collections::BTreeMap;

use mira_protocol::{
    ItemId, MonMapId, World,
    auth::ServerInfo,
    world::{Aura, Faction, Item, Listing, Monster, Player, Quest, Shop, Skill},
};
use serde::Serialize;

use super::super::{RANK_POINTS, quests::held, rank, world::definition};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ItemRow<'a> {
    #[serde(rename = "ItemID")]
    id: i64,
    #[serde(rename = "CharItemID", skip_serializing_if = "Option::is_none")]
    char_id: Option<i64>,
    s_name: &'a str,
    s_desc: &'a str,
    s_type: &'a str,
    #[serde(rename = "sES")]
    slot: &'a str,
    s_link: &'a str,
    s_file: &'a str,
    s_icon: &'a str,
    s_meta: &'a str,
    i_qty: u32,
    i_stk: u32,
    i_lvl: u32,
    i_cost: u64,
    b_coins: bool,
    b_temp: bool,
    b_house: bool,
    b_upg: bool,
    b_equip: bool,
    b_wear: bool,
    #[serde(rename = "EnhPatternID", skip_serializing_if = "Option::is_none")]
    pattern: Option<u32>,
    #[serde(rename = "EnhLvl", skip_serializing_if = "Option::is_none")]
    enhancement_level: Option<u32>,
    #[serde(rename = "ProcID", skip_serializing_if = "Option::is_none")]
    proc_id: Option<u32>,
}

pub(super) fn item(i: &Item) -> ItemRow<'_> {
    ItemRow {
        id: i.id.0,
        char_id: i.char_item_id.map(|id| id.0),
        s_name: &i.name,
        s_desc: &i.description,
        s_type: &i.kind,
        slot: &i.slot,
        s_link: &i.link,
        s_file: &i.file,
        s_icon: &i.icon,
        s_meta: &i.meta,
        i_qty: i.qty,
        i_stk: i.max_stack,
        i_lvl: i.level,
        i_cost: i.cost,
        b_coins: i.coins,
        b_temp: i.temp,
        b_house: i.house,
        b_upg: i.member,
        b_equip: i.equipped,
        b_wear: i.worn,
        pattern: i.enhancement.map(|e| e.pattern),
        enhancement_level: i.enhancement.map(|e| e.level),
        proc_id: i.enhancement.and_then(|e| e.proc_id),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Requirement<'a> {
    #[serde(rename = "ItemID")]
    id: i64,
    i_qty: u32,
    s_name: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Reward {
    #[serde(rename = "ItemID")]
    id: i64,
    i_qty: u32,
    i_rate: f64,
    i_type: i32,
}

type Items<'a> = BTreeMap<i64, ItemRow<'a>>;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct QuestRow<'a> {
    #[serde(rename = "QuestID")]
    id: i64,
    i_slot: i32,
    i_value: i32,
    s_name: &'a str,
    s_desc: &'a str,
    s_end_text: &'a str,
    b_once: bool,
    s_field: &'a str,
    i_index: i32,
    b_upg: bool,
    i_lvl: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    i_class: Option<i64>,
    #[serde(rename = "iReqCP")]
    cp: u32,
    #[serde(rename = "FactionID", skip_serializing_if = "Option::is_none")]
    faction: Option<i64>,
    i_req_rep: u32,
    i_gold: u64,
    i_exp: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    status: Option<&'static str>,
    turnin: Vec<Requirement<'a>>,
    o_items: Items<'a>,
    o_reqd: Items<'a>,
    o_rewards: BTreeMap<&'static str, Items<'a>>,
    reward: Vec<Reward>,
}

pub(super) fn status(w: &World, q: &Quest) -> Option<&'static str> {
    if !w.accepted_quests.contains(&q.id) {
        return None;
    }
    let complete = q
        .turn_in
        .iter()
        .all(|need| held(w, need.id).is_some_and(|i| i.qty >= need.qty));
    Some(if complete { "c" } else { "p" })
}

fn reward_groups(q: &Quest) -> [(&'static str, &[Item]); 4] {
    let r = &q.rewards;
    [
        ("itemsS", &r.guaranteed),
        ("itemsC", &r.chosen),
        ("itemsR", &r.rolled),
        ("itemsrand", &r.random),
    ]
}

fn definitions(w: &World) -> impl Iterator<Item = &Item> {
    w.inventory
        .drops
        .iter()
        .chain(w.quests.values().flat_map(|q| {
            q.required
                .iter()
                .chain(&q.turn_in)
                .chain(reward_groups(q).into_iter().flat_map(|(_, group)| group))
        }))
}

fn unowned(i: &Item) -> ItemRow<'_> {
    ItemRow {
        i_qty: 0,
        ..item(i)
    }
}

pub(super) fn inventory_item(w: &World, id: ItemId) -> Option<ItemRow<'_>> {
    held(w, id)
        .map(item)
        .or_else(|| definitions(w).find(|i| i.id == id).map(unowned))
}

pub(super) fn inventory(w: &World) -> Items<'_> {
    let mut items = BTreeMap::new();
    for i in w.inventory.temp.iter().chain(&w.inventory.items) {
        items.entry(i.id.0).or_insert_with(|| item(i));
    }
    for i in definitions(w) {
        items.entry(i.id.0).or_insert_with(|| unowned(i));
    }
    items
}

fn keyed(items: &[Item]) -> Items<'_> {
    items.iter().map(|i| (i.id.0, item(i))).collect()
}

pub(super) fn quest<'a>(q: &'a Quest, status: Option<&'static str>) -> QuestRow<'a> {
    let r = &q.rewards;
    QuestRow {
        id: q.id.0,
        i_slot: q.slot,
        i_value: q.value,
        s_name: &q.name,
        s_desc: &q.description,
        s_end_text: &q.end_text,
        b_once: q.once,
        s_field: &q.field,
        i_index: q.index,
        b_upg: q.member,
        i_lvl: q.level,
        i_class: q.class.map(|id| id.0),
        cp: q.required_cp,
        faction: q.faction.map(|id| id.0),
        i_req_rep: q.required_rep,
        i_gold: q.gold,
        i_exp: q.exp,
        status,
        turnin: q
            .turn_in
            .iter()
            .map(|i| Requirement {
                id: i.id.0,
                i_qty: i.qty,
                s_name: &i.name,
            })
            .collect(),
        o_items: keyed(&q.turn_in),
        o_reqd: keyed(&q.required),
        o_rewards: reward_groups(q)
            .into_iter()
            .filter(|(_, items)| !items.is_empty())
            .map(|(name, items)| (name, keyed(items)))
            .collect(),
        reward: r
            .entries
            .iter()
            .map(|e| Reward {
                id: e.id.0,
                i_qty: e.qty,
                i_rate: e.rate,
                i_type: e.kind,
            })
            .collect(),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ListingRow<'a> {
    #[serde(flatten)]
    item: ItemRow<'a>,
    #[serde(rename = "ShopItemID")]
    id: i64,
    s_faction: &'a str,
    i_req_rep: u32,
    b_staff: bool,
    s_quest: &'a str,
    #[serde(rename = "iQSindex")]
    quest_slot: i32,
    #[serde(rename = "iQSvalue")]
    quest_value: i32,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    turnin: Vec<Requirement<'a>>,
    #[serde(rename = "TokID", skip_serializing_if = "Option::is_none")]
    token: Option<i64>,
    #[serde(rename = "TokName", skip_serializing_if = "Option::is_none")]
    token_name: Option<&'a str>,
    #[serde(rename = "TokQty", skip_serializing_if = "Option::is_none")]
    token_qty: Option<u32>,
}

pub(super) fn listing(l: &Listing) -> ListingRow<'_> {
    let mut row = item(&l.item);
    row.pattern = row.pattern.or(l.pattern);
    row.proc_id = row.proc_id.or(l.proc_id);
    ListingRow {
        item: row,
        id: l.id.0,
        s_faction: &l.faction_name,
        i_req_rep: l.required_rep,
        b_staff: l.staff,
        s_quest: &l.required_quest,
        quest_slot: l.item.quest_slot,
        quest_value: l.item.quest_value,
        turnin: l
            .turn_in
            .iter()
            .map(|m| Requirement {
                id: m.id.0,
                i_qty: m.qty,
                s_name: &m.name,
            })
            .collect(),
        token: l.token.as_ref().map(|t| t.id.0),
        token_name: l.token.as_ref().map(|t| t.name.as_str()),
        token_qty: l.token.as_ref().map(|t| t.qty),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ShopRow<'a> {
    #[serde(rename = "ShopID")]
    id: i64,
    s_name: &'a str,
    s_field: &'a str,
    i_index: i32,
    items: Vec<ListingRow<'a>>,
}

pub(super) fn shop(s: &Shop) -> impl Serialize + '_ {
    ShopRow {
        id: s.id.0,
        s_name: &s.name,
        s_field: &s.field,
        i_index: s.index,
        items: s.items.iter().map(listing).collect(),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FactionRow<'a> {
    #[serde(rename = "FactionID")]
    id: i64,
    s_name: &'a str,
    i_rank: i32,
    i_rep: u32,
    i_spill_rep: u32,
    i_rep_to_rank: u32,
}

pub(super) fn faction(f: &Faction) -> impl Serialize + '_ {
    let rank = rank(f.rep);
    let floor = RANK_POINTS[rank as usize - 1];
    FactionRow {
        id: f.id.0,
        s_name: &f.name,
        i_rank: rank,
        i_rep: f.rep,
        i_spill_rep: f.rep - floor,
        i_rep_to_rank: RANK_POINTS
            .get(rank as usize)
            .map_or(0, |next| next - floor),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SkillRow<'a> {
    #[serde(rename = "ref")]
    slot: &'a str,
    nam: &'a str,
    desc: &'a str,
    typ: &'a str,
    tgt: &'a str,
    tgt_min: u32,
    tgt_max: u32,
    range: u32,
    mp: i32,
    auto: bool,
    #[serde(rename = "isOK")]
    unlocked: bool,
    lock: bool,
    icon: &'a str,
    anim: &'a str,
    damage: f64,
    cd: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    ts: Option<i64>,
}

pub(super) fn skill<'a>(slot: &'static str, s: &'a Skill) -> impl Serialize + 'a {
    SkillRow {
        slot,
        nam: &s.name,
        desc: &s.description,
        typ: &s.kind,
        tgt: &s.target,
        tgt_min: s.min_targets,
        tgt_max: s.max_targets,
        range: s.range,
        mp: s.mana,
        auto: s.auto,
        unlocked: s.unlocked,
        lock: s.locked,
        icon: &s.icon,
        anim: &s.animation,
        damage: s.damage,
        cd: s.cooldown_ms,
        ts: s.last_use_ms,
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ServerRow<'a> {
    s_name: &'a str,
    #[serde(rename = "sIP")]
    host: &'a str,
    i_port: u16,
    i_count: u32,
    i_max: u32,
    b_online: bool,
    b_upg: bool,
    i_chat: i32,
    i_level: i32,
}

pub(super) fn server(s: &ServerInfo) -> impl Serialize + '_ {
    ServerRow {
        s_name: &s.name,
        host: &s.host,
        i_port: s.port,
        i_count: s.players,
        i_max: s.capacity,
        b_online: s.online,
        b_upg: s.members_only,
        i_chat: s.chat,
        i_level: s.level,
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AuraRow<'a> {
    nam: &'a str,
    val: f64,
    icon: &'a str,
    t: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    dur: Option<f64>,
    is_new: bool,
    ts: i64,
    cat: &'a str,
    c_leaf: &'static str,
}

pub(super) fn aura(a: &Aura) -> impl Serialize + '_ {
    AuraRow {
        nam: a.name.as_str(),
        val: a.value.unwrap_or(1.),
        icon: a.icon.as_str(),
        t: a.timing.as_ref().map_or("", |t| t.as_str()),
        dur: a.seconds,
        is_new: a.is_new,
        ts: a.received_ms,
        cat: a.category.as_str(),
        c_leaf: "cycle_",
    }
}

#[derive(Serialize)]
pub(super) struct Lock {
    pub ts: i64,
    pub cd: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct MonsterRow<'a> {
    str_mon_name: &'a str,
    #[serde(rename = "MonID")]
    id: i64,
    s_race: &'a str,
    str_frame: &'a str,
    #[serde(rename = "MonMapID")]
    map_id: i64,
    #[serde(rename = "intHP", skip_serializing_if = "Option::is_none")]
    hp: Option<i64>,
    #[serde(rename = "intHPMax", skip_serializing_if = "Option::is_none")]
    max_hp: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    int_state: Option<i32>,
    str_mon_file_name: &'a str,
}

pub(super) fn monster<'a>(w: &'a World, id: MonMapId, m: &'a Monster) -> Option<MonsterRow<'a>> {
    let def = definition(w, m)?;
    Some(MonsterRow {
        str_mon_name: &def.name,
        id: m.mon_id?.0,
        s_race: &def.race,
        str_frame: &m.cell,
        map_id: id.0,
        hp: m.vitals.hp,
        max_hp: m.vitals.max_hp.or(def.max_hp),
        int_state: m.vitals.state,
        str_mon_file_name: &def.file,
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PlayerRow<'a> {
    uo_name: &'a str,
    #[serde(rename = "intHP", skip_serializing_if = "Option::is_none")]
    hp: Option<i64>,
    #[serde(rename = "intHPMax", skip_serializing_if = "Option::is_none")]
    max_hp: Option<i64>,
    #[serde(rename = "intMP", skip_serializing_if = "Option::is_none")]
    mp: Option<i64>,
    #[serde(rename = "intMPMax", skip_serializing_if = "Option::is_none")]
    max_mp: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sta: Option<BTreeMap<&'a str, serde_json::Number>>,
    afk: bool,
    #[serde(rename = "entID", skip_serializing_if = "Option::is_none")]
    uid: Option<i64>,
    int_level: u32,
    str_frame: &'a str,
    str_pad: &'a str,
    tx: i32,
    ty: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    int_state: Option<i32>,
}

pub(super) fn player<'a>(w: &'a World, p: &'a Player) -> PlayerRow<'a> {
    let sta = (w.uid.is_some() && p.uid == w.uid).then(|| {
        w.skills
            .stats
            .iter()
            .filter_map(|(key, &value)| {
                let number = if value.fract() == 0. {
                    (value as i64).into()
                } else {
                    serde_json::Number::from_f64(value)?
                };
                Some((key.as_str(), number))
            })
            .collect()
    });
    PlayerRow {
        uo_name: if p.display_name.is_empty() {
            &p.name
        } else {
            &p.display_name
        },
        hp: p.vitals.hp,
        max_hp: p.vitals.max_hp,
        mp: p.vitals.mp,
        max_mp: p.vitals.max_mp,
        sta,
        afk: p.afk,
        uid: p.uid.map(|id| id.0),
        int_level: p.level,
        str_frame: &p.cell,
        str_pad: &p.pad,
        tx: p.x,
        ty: p.y,
        int_state: p.vitals.state,
    }
}

#[derive(Serialize)]
pub(super) struct Snapshot<'a> {
    nam: &'a str,
    n: u32,
    dur: f64,
    seq: usize,
    remaining: f64,
    persist: bool,
    icon: &'a str,
    desc: &'a str,
}

pub(super) fn snapshot((seq, (a, remaining)): (usize, (&Aura, Option<i64>))) -> Snapshot<'_> {
    Snapshot {
        nam: a.name.as_str(),
        n: a.stacks(),
        dur: a.seconds.unwrap_or(0.),
        seq,
        remaining: remaining.unwrap_or_default() as f64 / 1000.,
        persist: a.persist,
        icon: a.icon.as_str(),
        desc: a.description.as_str(),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Stack<'a> {
    pub i_qty: u32,
    pub s_type: &'a str,
}

#[derive(Serialize)]
struct Guild<'a> {
    #[serde(rename = "Name")]
    name: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Avatar<'a> {
    int_gold: u64,
    int_coins: u64,
    int_exp: u64,
    int_exp_to_level: u64,
    #[serde(rename = "intMP", skip_serializing_if = "Option::is_none")]
    mp: Option<i64>,
    int_level: u32,
    int_access_level: i32,
    i_rank: i32,
    i_bag_slots: u32,
    i_bank_slots: u32,
    i_house_slots: u32,
    i_upg_days: i64,
    #[serde(rename = "CharID", skip_serializing_if = "Option::is_none")]
    char_id: Option<i64>,
    str_class_name: &'a str,
    str_gender: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    guild: Option<Guild<'a>>,
}

pub(super) fn avatar(w: &World) -> Option<impl Serialize + '_> {
    let me = w.me()?;
    Some(Avatar {
        int_gold: w.gold,
        int_coins: w.coins,
        int_exp: w.exp,
        int_exp_to_level: w.exp_to_level,
        mp: me.vitals.mp,
        int_level: me.level,
        int_access_level: w.access_level,
        i_rank: rank(me.class_points),
        i_bag_slots: w.inventory.bag_slots,
        i_bank_slots: w.inventory.bank_slots,
        i_house_slots: w.inventory.house_slots,
        i_upg_days: w.member_days,
        char_id: w.char_id,
        str_class_name: &me.class,
        str_gender: &me.gender,
        guild: me.guild.as_deref().map(|name| Guild { name }),
    })
}

#[derive(Serialize)]
pub(super) struct Position {
    pub x: i32,
    pub y: i32,
}
