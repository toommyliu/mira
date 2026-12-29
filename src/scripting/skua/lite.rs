//! Legacy Skua callbacks use JSON strings for game objects and native values for flags.
use mira_protocol::{
    Aura, Item, ItemCount, ItemPool, Monster, Quest, RoomPlayer, State, World, rank, same_name,
};
use serde_json::{Value, json};

use super::Request;
use crate::{
    lite::Session,
    scripting::{OperationError, calls::CallResult},
};

fn number(value: &Value) -> i32 {
    value
        .as_i64()
        .and_then(|n| n.try_into().ok())
        .or_else(|| value.as_str()?.parse().ok())
        .unwrap_or_default()
}

fn state(value: Option<State>) -> i32 {
    match value {
        Some(State::Idle) => 1,
        Some(State::Combat) => 2,
        _ => 0,
    }
}

fn player(p: &RoomPlayer) -> Value {
    json!({"uoName": p.name, "strUsername": p.username, "entID": p.user_id, "intLevel": p.level as i32,
        "intHP": p.hp as i32, "intHPMax": p.max_hp as i32, "intMP": p.mp as i32, "intMPMax": p.max_mp as i32, "intState": state(p.state),
        "strFrame": p.cell, "strPad": p.pad, "afk": p.afk, "tx": p.position.unwrap_or_default().x, "ty": p.position.unwrap_or_default().y})
}

fn monster(m: &Monster) -> Value {
    json!({"MonID": m.monster_id.0, "MonMapID": m.mon_map_id.0, "strMonName": m.name, "sRace": m.race,
           "strFrame": m.cell, "intState": state(m.state), "intHP": m.hp as i32, "intHPMax": m.max_hp as i32})
}

fn item(row: &Item) -> Value {
    let enh = row.enhancement.as_ref();
    json!({"ItemID": row.item_id, "CharItemID": row.char_item_id.unwrap_or_default(), "sName": row.name,
        "sDesc": row.description, "sType": row.category, "sES": row.slot, "sLink": row.link, "sFile": row.file, "sMeta": row.meta,
        "iQty": row.class_points.unwrap_or(row.quantity), "iStk": row.max_stack, "bHouse": row.pool==ItemPool::House,
        "bWear": row.worn, "bEquip": row.equipped, "bCoins": row.coins, "bUpg": row.member,
        "EnhLvl": enh.map_or(0,|e|e.level), "EnhPatternID": enh.and_then(|e|e.pattern_id).unwrap_or_default(),
        "ProcID": enh.and_then(|e|e.proc_id).unwrap_or_default()})
}

fn requirements(items: &[ItemCount]) -> Value {
    Value::Object(
        items
            .iter()
            .map(|i| {
                (
                    i.item_id.to_string(),
                    json!({"ItemID": i.item_id, "sName": i.name, "iQty": i.quantity}),
                )
            })
            .collect(),
    )
}

fn quest(w: &World, q: &Quest) -> Value {
    let rules = &q.rules;
    let mut groups = json!({});
    let mut rewards = Vec::with_capacity(q.rewards.len());
    for r in &q.rewards {
        let row = json!({"ItemID": r.item.item_id, "sName": r.item.name,
            "iQty": r.item.quantity, "iStk": r.max_stack, "iRate": r.drop_chance});
        groups[r.kind.group()][r.item.item_id.to_string()] = row.clone();
        rewards.push(row);
    }
    json!({"QuestID": q.id, "sName": q.name, "iSlot": q.slot.unwrap_or(-1), "iValue": q.value.unwrap_or_default(),
        "sField": rules.period, "iIndex": rules.index, "bUpg": rules.member, "iLvl": rules.level, "bOnce": q.once,
        "status": w.accepted.contains(&q.id).then_some("In Progress"), "reward": rewards, "oRewards":groups,
        "oReqd": requirements(&rules.required), "oItems": requirements(&q.requirements),
        "turnin": q.requirements.iter().map(|i|json!({"ItemID": i.item_id, "iQty": i.quantity})).collect::<Vec<_>>()})
}

fn items(w: &World, path: &str, filter: impl Fn(i32, &str) -> bool) -> Value {
    let inv = &w.inventory;
    let rows = match path {
        "world.myAvatar.items" => &inv.items,
        "world.myAvatar.houseitems" => &inv.house,
        "world.bankinfo.items" => &inv.bank,
        "world.myAvatar.tempitems" => return Value::Array(
            inv.temp
                .iter()
                .filter(|i| filter(i.item_id, &i.name))
                .map(|i| json!({"ItemID": i.item_id, "sName": i.name, "iQty": i.quantity, "bTemp": true}))
                .collect(),
        ),
        _ => return Value::Null,
    };
    Value::Array(
        rows.iter()
            .filter(|i| filter(i.item_id, &i.name))
            .map(item)
            .collect(),
    )
}

pub(in crate::scripting) fn get(s: &Session, path: &str) -> Value {
    if matches!(path, "loginInfo.strUsername" | "sfc.myUserName") {
        return json!(s.username());
    }
    s.read(|w| property(w, path))
}

fn shop_item(i: &mira_protocol::ShopItem) -> Value {
    let turn_in = i
        .requirements
        .iter()
        .map(|req| json!({"ItemID": req.item_id, "sName": req.name, "iQty": req.quantity}))
        .collect::<Vec<_>>();
    json!({
        "ShopItemID": i.shop_item_id, "ItemID": i.item_id, "sName": i.name, "sDesc": i.description,
        "sType": i.category, "sES": i.slot, "sLink": i.link, "sMeta": i.meta, "sFile": i.file,
        "iStk": i.max_stack, "iQty": i.quantity, "iCost": i.cost, "iLvl": i.level,
        "bCoins": i.coins, "bUpg": i.member, "turnin": turn_in
    })
}

fn property(w: &World, path: &str) -> Value {
    let p = &w.me;
    let inv = &w.inventory;
    if let Some((name, field)) = path
        .strip_prefix("world.uoTree.")
        .and_then(|path| path.rsplit_once('.'))
    {
        let Some(user) = w.player(name) else {
            return Value::Null;
        };
        return match field {
            "intHP" => json!(user.hp as i32),
            "intHPMax" => json!(user.max_hp as i32),
            _ => player(user)[field].take(),
        };
    }
    match path {
        "world.strFrame" => json!(p.cell),
        "world.strPad" => json!(p.pad),
        "world.curRoom" => json!(w.room.id),
        "world.mapLoadInProgress" => json!(!w.ready),
        "world.areaUsers.length" => json!(w.room.players.len() + 1),
        "world.areaUsers" => Value::Array(
            std::iter::once(p).chain(&w.room.players).map(|user| json!(user.name)).collect(),
        ),
        "world.uoTree" => Value::Object(
            std::iter::once(p).chain(&w.room.players)
                .map(|user| (user.username.clone(), player(user))).collect(),
        ),
        "world.map.currentScene.labels" => Value::Array(
            w.room.map.iter().flat_map(|m| &m.cells).map(|cell| json!(cell.name)).collect(),
        ),
        "world.myAvatar.uid" => json!(p.user_id),
        "world.myAvatar.pMC.x" => json!(p.position.unwrap_or_default().x as i32),
        "world.myAvatar.pMC.y" => json!(p.position.unwrap_or_default().y as i32),
        "world.myAvatar.dataLeaf.intHP" => json!(p.hp as i32),
        "world.myAvatar.dataLeaf.intHPMax" => json!(p.max_hp as i32),
        "world.myAvatar.dataLeaf.intMPMax" => json!(p.max_mp as i32),
        "world.myAvatar.dataLeaf.intLevel" => json!(p.level as i32),
        "world.myAvatar.dataLeaf.afk" => json!(p.afk),
        "world.myAvatar.dataLeaf.sta" => json!({"$tha": w.haste, "$cmc": w.mana_rate}),
        "world.myAvatar.objData.CharID" => json!(w.char_id),
        "world.myAvatar.objData.intAQ" => json!(w.aq),
        "world.myAvatar.objData.strGender" => json!(w.gender),
        "world.myAvatar.objData.intLevel" => json!(p.level as i32),
        "world.myAvatar.objData.intMP" => json!(p.mp as i32),
        "world.myAvatar.objData.intGold" => json!(w.gold),
        "world.myAvatar.objData.intCoins" => json!(w.coins),
        "world.myAvatar.objData.intExp" => json!(w.xp),
        "world.myAvatar.objData.intExpToLevel" => json!(w.xp_to_level),
        "world.myAvatar.objData.iRank" => json!(rank(w.class_points)),
        "world.myAvatar.objData.iBagSlots" => json!(inv.capacity),
        "world.myAvatar.objData.iHouseSlots" => json!(inv.house_capacity),
        "world.myAvatar.objData.iBankSlots" => json!(inv.bank_capacity),
        "world.myAvatar.iBankCount" => json!(inv.bank_count),
        "world.myAvatar.houseitems.length" => json!(inv.house.len()),
        "world.myAvatar.factions" => Value::Array(w.factions.iter().map(|f| {
            json!({"FactionID": f.faction_id, "sName": f.name, "iRep": f.rep, "iRank": f.rank})
        }).collect()),
        "world.actions.active" => Value::Array(
            w.skills.iter().map(|a| json!({
                "ref": a.reference, "nam": a.name, "id": a.id, "cd": a.cooldown,
                "mp": a.mana, "tgt": a.target, "isOK": a.unlocked, "range": a.range
            })).collect(),
        ),
        "world.questTree" => Value::Object(
            w.quests.iter().map(|q| (q.id.to_string(), quest(w, q))).collect(),
        ),
        "ui.mcPopup.currentLabel" => json!(w.shop.as_ref().map(|shop| {
            if shop.house { "HouseShop" } else if shop.merge { "MergeShop" } else { "Shop" }
        })),
        "world.shopinfo.ShopID" => json!(w.shop.as_ref().map(|shop| shop.id)),
        "world.shopinfo.sName" => json!(w.shop.as_ref().map(|shop| &shop.name)),
        "world.shopinfo.items" => Value::Array(
            w.shop.iter().flat_map(|shop| &shop.items).map(shop_item).collect(),
        ),
        _ => match path.strip_prefix("world.questTree.").and_then(|id| id.parse::<i32>().ok()) {
            Some(id) => w.quests.iter().find(|q| q.id == id).map(|q| quest(w, q)).unwrap_or_default(),
            None => items(w, path, |_, _| true),
        },
    }
}

pub(in crate::scripting) fn is_null(s: &Session, path: &str) -> bool {
    match path {
        "world" | "world.myAvatar" | "world.myAvatar.objData" | "world.myAvatar.dataLeaf" => {
            !s.read(|w| w.ready)
        }
        "world.shopinfo" => !s.read(|w| w.shop.is_some()),
        _ => get(s, path).is_null(),
    }
}

pub(in crate::scripting) fn call(s: &Session, path: &str, args: &[Value]) -> Value {
    match (path, args) {
        ("world.getQuestValue", [index, ..]) => {
            s.read(|w| json!(w.progress.value(number(index)).unwrap_or_default()))
        }
        ("world.getAchievement", [Value::String(field), index, ..]) => {
            s.read(|w| json!(i32::from(w.progress.achievement(field, number(index)))))
        }
        ("world.maximumQuestTurnIns", [id, ..]) => s.read(|w| {
            let id = number(id);
            json!(
                w.quests
                    .iter()
                    .find(|q| q.id == id)
                    .map_or(0, |q| w.turn_ins(q))
            )
        }),
        ("world.tryQuestComplete", [id, reward, special, times, ..]) => {
            json!(s.act(|c| c.complete(number(id), number(reward), special == true, number(times))))
        }
        ("world.abandonQuest", [id, ..]) => {
            s.abandon(number(id));
            Value::Null
        }
        ("world.maximumShopBuys", [item, ..]) => s.read(|w| {
            let id = number(&item["ShopItemID"]);
            let listing = w
                .shop
                .as_ref()
                .and_then(|shop| shop.items.iter().find(|i| i.shop_item_id == id));
            json!(listing.map_or(0, |i| w.max_buy(i)))
        }),
        ("world.sendBuyItemRequestWithQuantity", [request, ..]) => {
            let listing = number(&request["iSel"]["ShopItemID"]);
            json!(s.act(|c| c.buy(listing, number(&request["iQty"]))))
        }
        ("world.goto", [Value::String(name), ..]) => json!(s.act(|c| c.command(&["goto", name]))),
        // Unsupported actions report that nothing ran. Missing properties still read as null.
        _ => Value::Bool(false),
    }
}

fn space_for(
    w: &World,
    data: &Value,
    pool: ItemPool,
    quantity: i32,
    purchase: bool,
    outgoing: &Value,
) -> bool {
    let id = number(&data["ItemID"]);
    let shop_id = number(&data["ShopItemID"]);
    if purchase
        && let Some(listing) = w.shop.as_ref().and_then(|s| {
            s.items
                .iter()
                .find(|item| item.item_id == id && item.shop_item_id == shop_id)
        })
    {
        return listing
            .units(quantity)
            .is_some_and(|units| w.fits_purchase(listing, units));
    }
    let outgoing = outgoing
        .as_str()
        .and_then(|s| serde_json::from_str::<Value>(s).ok())
        .map(|v| number(&v["ItemID"]));
    w.inventory.has_space(id, pool, quantity, outgoing)
}

fn monsters(w: &World, available: bool) -> Value {
    Value::Array(
        w.room
            .monsters
            .iter()
            .filter(|m| m.cell == w.me.cell && (!available || m.available))
            .map(monster)
            .collect(),
    )
}

fn target(w: &World) -> Option<&Monster> {
    w.room.target.and_then(|id| w.room.monster(id))
}

fn auras(rows: &[Aura]) -> Value {
    let now = mira_protocol::now_ms();
    Value::Array(
        rows.iter()
            .map(|a| {
                json!({"nam": a.name, "val": a.number().unwrap_or(1.), "n": a.stack,
        "icon": a.icon, "cat": a.category, "dur": a.duration, "persist": a.persistent,
        "ts": a.expires_at.map_or(0, |end| (end - a.duration * 1000.).round() as i64),
        "remaining": a.expires_at.map_or(0.,|end|(end-now).max(0.)/1000.)})
            })
            .collect(),
    )
}

fn target_auras(w: &World) -> &[Aura] {
    target(w).map_or(&[], |m| &m.auras)
}

pub(super) fn read(s: &Session, request: &Request) -> Option<Value> {
    Some(match request {
        Request::BagFreeSlots => json!(s.read(|w| w.inventory.free_slots(ItemPool::Bag))),
        Request::MiscFreeSlots => json!(s.read(|w| w.inventory.free_slots(ItemPool::Misc))),
        Request::BankFreeSlots => {
            json!(s.read(|w| (w.inventory.bank_capacity - w.inventory.bank_count).max(0)))
        }
        Request::HouseFreeSlots => {
            json!(s.read(|w| w.inventory.free_slots(ItemPool::House)))
        }
        Request::Position => s.read(|w| {
            w.me.position
                .map(|p| json!({"x": p.x.to_string(), "y": p.y.to_string()}))
                .unwrap_or_default()
        }),
        Request::MapLoaded => json!(s.read(|w| w.ready)),
        Request::MapTitle => s.read(|w| json!(w.room.name)),
        Request::CurrentMonsters => s.read(|w| json!(monsters(w, false).to_string())),
        Request::SelfAuras => s.read(|w| json!({"auras": auras(&w.me.auras)})),
        Request::TargetAuras => s.read(|w| auras(target_auras(w))),
        _ => return None,
    })
}

pub(super) fn callback(s: &Session, function: &str, args: &[Value]) -> CallResult {
    let arg = |i: usize| args.get(i).unwrap_or(&Value::Null);
    let first = arg(0).as_str().unwrap_or("");
    let second = arg(1).as_str().unwrap_or("");
    let encoded = |value: Value| json!(value.to_string());
    Ok(match function {
        "flash.sendClientPacket" => {
            s.inject(first)
                .map_err(|_| OperationError::Refused("Invalid client packet"))?;
            Value::Null
        }
        "flash.isNull" => json!(is_null(s, first)),
        "flash.getGameObject" | "flash.getGameObjectS" | "flash.selectArrayObjects" => {
            encoded(get(s, first))
        }
        "flash.getArrayObject" | "flash.getGameObjectKey" => {
            let parent = get(s, first);
            encoded(if parent.is_array() {
                parent[number(arg(1)) as usize].clone()
            } else {
                parent[second].clone()
            })
        }
        "flash.callGameFunction" | "flash.callGameFunction0" => {
            encoded(call(s, first, args.get(1..).unwrap_or_default()))
        }
        "skua.isLoggedIn" => json!(s.connected()),
        "skua.isPlayerLoaded" | "skua.mapLoaded" => json!(s.read(|w| w.ready)),
        "skua.isKicked" => json!(s.kicked()),
        "skua.attackPlayer" => json!(false),
        "skua.canUseSkill" => json!(s.client().is_some_and(|c| {
            c.borrow()
                .ready(number(arg(0)) as usize, std::time::Instant::now())
        })),
        "skua.skillTurn" | "skua.globalCooldownRemaining" => {
            let ms = s.client().map_or(0, |c| {
                c.borrow()
                    .global_remaining(std::time::Instant::now())
                    .as_millis() as u64
            });
            if function == "skua.globalCooldownRemaining" {
                return Ok(json!(ms));
            }
            let (alive, target, rank) = s.read(|w| {
                (
                    w.ready && w.me.hp > 0.,
                    w.room.target.is_some(),
                    rank(w.class_points),
                )
            });
            json!({"alive": alive, "ready": alive && (arg(0) == true || target),
                   "cooldown": ms, "rank": rank})
        }
        _ => s.read(|w| {
            let inv = &w.inventory;
            let subject = if first.eq_ignore_ascii_case("Self") {
                &w.me.auras[..]
            } else {
                target_auras(w)
            };
            let aura = || subject.iter().find(|a| a.is_named(second));
            match function {
                "skua.activeQuests" | "skua.completedQuests" => Value::Array(
                    w.quests
                        .iter()
                        .filter(|q| {
                            if function == "skua.activeQuests" {
                                w.accepted.contains(&q.id)
                            } else {
                                w.history(q).completed
                            }
                        })
                        .map(|q| quest(w, q))
                        .collect(),
                ),
                "skua.questReady" => {
                    json!(w.accepted.contains(&number(arg(0))) == (arg(1) == true))
                }
                "skua.availableMonsters" => monsters(w, true),
                "skua.currentMonsters" => monsters(w, false),
                "skua.getMonsters" => Value::Array(w.room.monsters.iter().map(monster).collect()),
                "skua.getTargetMonster" => target(w).map(monster).unwrap_or_default(),
                "skua.hasTarget" => json!(w.room.target.is_some()),
                "skua.monsterDeath" => json!(w.room.target.is_none()),
                "skua.mapTitle" => json!(w.room.name),
                "skua.cellPlayers" => Value::Array(
                    std::iter::once(&w.me)
                        .chain(&w.room.players)
                        .filter(|p| p.cell == w.me.cell)
                        .map(player)
                        .collect(),
                ),
                "skua.currentClassCandidates" => Value::Array(
                    inv.items
                        .iter()
                        .filter(|i| i.pool == ItemPool::Class && i.equipped)
                        .map(item)
                        .collect(),
                ),
                "skua.findItemsById" => items(w, first, |id, _| id == number(arg(1))),
                "skua.findItemsByName" => items(w, first, |_, name| same_name(name, second)),
                "skua.findAddedItem" => {
                    let wanted = number(arg(0));
                    [
                        ("inventory", "world.myAvatar.items"),
                        ("temporary", "world.myAvatar.tempitems"),
                        ("bank", "world.bankinfo.items"),
                    ]
                    .into_iter()
                    .find_map(|(key, path)| {
                        let rows = items(w, path, |id, _| id == wanted);
                        rows.as_array()
                            .is_some_and(|v| !v.is_empty())
                            .then(|| json!({(key): rows}))
                    })
                    .unwrap_or_default()
                }
                "skua.hasItem" => json!(if arg(2) == true {
                    inv.temp
                        .iter()
                        .any(|i| same_name(first, &i.name) && i.quantity >= number(arg(1)))
                } else {
                    inv.items
                        .iter()
                        .any(|i| same_name(first, &i.name) && i.quantity >= number(arg(1)))
                }),
                "skua.hasInventoryCategories" => json!(true),
                "skua.inventoryBagUsedSlots" => json!(inv.used(ItemPool::Bag)),
                "skua.inventoryMiscUsedSlots" => json!(inv.used(ItemPool::Misc)),
                "skua.inventoryMiscSlots" => json!(inv.capacity),
                "skua.freeSlots" => json!(inv.free_slots(if first == "misc" {
                    ItemPool::Misc
                } else {
                    ItemPool::Bag
                })),
                "skua.inventoryPool" | "skua.inventoryHasSpaceFor" => {
                    let data: Value = serde_json::from_str(first).unwrap_or_default();
                    let pool = ItemPool::of(
                        data["sType"].as_str().unwrap_or_default(),
                        data["sMeta"].as_str().unwrap_or_default(),
                        data["bHouse"] == true || number(&data["bHouse"]) == 1,
                    );
                    if function == "skua.inventoryPool" {
                        json!(pool)
                    } else {
                        json!(space_for(
                            w,
                            &data,
                            pool,
                            number(arg(1)),
                            arg(2) == true,
                            arg(3)
                        ))
                    }
                }
                "skua.getUnmetPurchaseRequirements" => {
                    let ok = w
                        .shop
                        .as_ref()
                        .and_then(|shop| {
                            shop.items.iter().find(|i| i.shop_item_id == number(arg(1)))
                        })
                        .is_some_and(|listing| w.can_buy(listing, number(arg(2)).max(1)));
                    if ok {
                        json!([])
                    } else {
                        json!(["Purchase requirements not met."])
                    }
                }
                "skua.selfAuras" => auras(&w.me.auras),
                "skua.targetAuras" => auras(target_auras(w)),
                "skua.GetAuraSnapshots" => auras(subject),
                "skua.getAuraStacks" => json!(aura().map_or(0, |a| a.stack)),
                "skua.GetAuraRuleStacks" => {
                    json!(aura().map_or(0., |a| f64::from(a.stack).max(a.number().unwrap_or(0.))))
                }
                "skua.GetAurasValue" => json!(aura().and_then(Aura::number).unwrap_or(0.)),
                "skua.HasAnyActiveAura" => json!(
                    second
                        .split(',')
                        .any(|name| subject.iter().any(|a| a.is_named(name.trim())))
                ),
                "skua.hasActiveAura" => {
                    json!(arg(1).as_array().is_some_and(|names| {
                        names
                            .iter()
                            .filter_map(Value::as_str)
                            .any(|name| subject.iter().any(|a| a.is_named(name)))
                    }))
                }
                "skua.GetPlayerAura" => std::iter::once(&w.me)
                    .chain(&w.room.players)
                    .find(|p| same_name(first, &p.name))
                    .map(|p| auras(&p.auras))
                    .unwrap_or_else(|| json!([])),
                "skua.GetMonsterAuraByID" | "skua.GetMonsterAuraByName" => w
                    .room
                    .monsters
                    .iter()
                    .find(|m| {
                        if function == "skua.GetMonsterAuraByID" {
                            m.mon_map_id.0 == number(arg(0))
                        } else {
                            same_name(first, &m.name)
                        }
                    })
                    .map(|m| auras(&m.auras))
                    .unwrap_or_else(|| json!([])),
                _ => Value::Null,
            }
        }),
    })
}

pub(super) async fn wait(
    s: &Session,
    condition: &super::wait::Condition,
    timeout_ms: Option<u64>,
) -> bool {
    use super::wait::{Condition::*, DropQuery, NameOrId};
    use std::time::Duration;
    use tokio::time::{Instant, timeout};
    let matches = |q: &NameOrId, id: i32, name: &str| match q {
        NameOrId::Id(n) => *n == id,
        NameOrId::Name(n) => same_name(n, name),
    };
    let wait = async {
        while let Some(client) = s.client() {
            if let SkillCooldown { skill, .. } = condition
                && !s.cooldown(skill.index() as usize).await
            {
                return false;
            }
            let ready = {
                let c = client.borrow();
                let w = &c.world;
                let p = &w.me;
                let inv = &w.inventory;
                match condition {
                    FullyRested => p.mp >= p.max_mp,
                    PlayerPosition { x, y, .. } => p
                        .position
                        .is_some_and(|pos| pos.x as i32 == *x && pos.y as i32 == *y),
                    CellChange { name, .. } => same_name(name, &p.cell),
                    MapName { map } => same_name(map, w.room.map_name()),
                    MapLoaded { .. } => w.ready,
                    ActionCooldown { .. } => w.ready,
                    SkillCooldown { skill, .. } => {
                        c.ready(skill.index() as usize, Instant::now().into_std())
                    }
                    MonsterDeath => w.room.target.is_none(),
                    MonsterSpawn { query, .. } => w.room.monsters.iter().any(|m| {
                        m.available
                            && m.cell == p.cell
                            && (matches!(query,NameOrId::Name(n) if n=="*")
                                || matches(query, m.monster_id.0, &m.name)
                                || matches!(query,NameOrId::Id(n) if *n==m.mon_map_id.0))
                    }),
                    QuestLoad { quest_id } => w.quests.iter().any(|q| q.id == *quest_id),
                    QuestRange {
                        start_id,
                        end_id,
                        initial,
                    } => {
                        w.quests.len() > *initial
                            || w.quests
                                .iter()
                                .any(|q| (*start_id..=*end_id).contains(&q.id))
                    }
                    Quest {
                        quest_id,
                        in_progress,
                    } => w.accepted.contains(quest_id) == *in_progress,
                    ItemEquip { query } => inv.items.iter().any(|i| {
                        matches(query, i.item_id, &i.name)
                            && (i.equipped || w.consumable == Some(i.item_id))
                    }),
                    Transfer {
                        query,
                        house,
                        present,
                    } => {
                        let items = if *house { &inv.house } else { &inv.items };
                        items.iter().any(|i| matches(query, i.item_id, &i.name)) == *present
                    }
                    Drop { query, present } => {
                        inv.drops.iter().any(|i| match query {
                            Some(DropQuery::ItemId { item_id }) => *item_id == i.item_id,
                            Some(DropQuery::Name(name)) => same_name(name, &i.name),
                            None => true,
                        }) == *present
                    }
                }
            };
            if ready {
                return true;
            }
            s.changed().await;
        }
        false
    };
    match timeout_ms {
        Some(ms) => timeout(Duration::from_millis(ms), wait)
            .await
            .unwrap_or(false),
        None => wait.await,
    }
}
