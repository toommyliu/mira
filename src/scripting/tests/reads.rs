use std::{collections::HashMap, rc::Rc, sync::mpsc};

use serde_json::{Value as Json, json};

use super::super::{
    Calls, GameSession, ToPlayer, answer,
    calls::{Call, CallId, Replier, ScriptRequest, ScriptRun},
    runtime::Command,
};
use crate::{
    army::Armies,
    bridge::{Bridge, from_json},
    domain::{
        inventory::ItemQuery,
        player::{Boost, FactionQuery},
        roster::Roster,
        shops::ShopItemQuery,
        testing::FakeLoader,
        world::MonsterQuery,
    },
    ids::RunId,
    worker::LocalTasks,
};

fn check_read(
    name: &'static str,
    request: ScriptRequest,
    mut replies: HashMap<&'static str, Json>,
) {
    let count = replies.len();
    let loader = Rc::new(FakeLoader::new(move |callback, _| {
        let reply = replies
            .remove(callback)
            .unwrap_or_else(|| panic!("{name}: unexpected game call {callback}"));
        Ok(from_json(reply))
    }));
    let session = Rc::new(GameSession {
        bridge: Bridge::with_loader(loader.clone()),
        logins: Default::default(),
        armies: Armies::new(Default::default()),
        roster: Roster::default().seat().viewer(),
        counter_attacks: Default::default(),
        cooldown: Default::default(),
        profiles: tokio::sync::watch::channel(Default::default()).1,
    });
    let (commands, reply) = mpsc::channel();
    let call = Call {
        run: ScriptRun::Mira(RunId(1)),
        id: CallId(1),
        request,
        reply: Replier::new(CallId(1), commands),
    };
    let local = LocalTasks::new(|task| {
        task.run();
    });
    let mut calls = Calls::new(local, Default::default());
    calls.handle(ToPlayer::Call(call), |call, state| {
        answer(session, state, call)
    });
    let Ok(Command::Reply { reply, .. }) = reply.try_recv() else {
        panic!("{name} did not reply");
    };
    reply.unwrap_or_else(|error| panic!("{name}: {error}"));
    assert_eq!(loader.total_calls(), count, "{name}: {:?}", loader.calls());
}

// Each read consumes one reply per named callback. Keep actions, waits and
// dynamic calls in the exhaustive match without assigning them a fixed budget.
macro_rules! check_reads {
    ($($domain:ident($module:ident::$ty:ident) $(skip [$($other:ident),+ $(,)?])? {
        $($read:ident $({$($fields:tt)*})? => { $($callback:literal: $reply:tt),* $(,)? },)*
    })*) => {
        #[deny(unreachable_patterns)]
        let _ = |request: ScriptRequest| match request {
            $(ScriptRequest::$domain(operation) => {
                use crate::scripting::$module::$ty as Op;
                match operation {
                    $(Op::$read { .. } => (),)*
                    $( $(Op::$other { .. } => (),)+ )?
                }
            })*
            ScriptRequest::Http(_) => (),
        };
        $($(check_read(
            concat!(stringify!($domain), ".", stringify!($read)),
            ScriptRequest::$domain(crate::scripting::$module::$ty::$read $({$($fields)*})?),
            HashMap::from([$(($callback, json!($reply))),*]),
        );)*)*
    };
}

#[tokio::test]
async fn direct_reads_with_loaded_data_only_make_their_budgeted_game_calls() {
    let item = || ItemQuery::Name("Potion".into());
    let listing = || ShopItemQuery::Item(item());
    let faction = || FactionQuery::Name("Good".into());
    let monster = || MonsterQuery::Name("Frogzard".into());
    let skill = 1_u8.try_into().unwrap();
    check_reads! {
        Auth(auth::Request) skip [Login, Connect, Logout] {
            LoggedIn => {"auth.isLoggedIn": true},
            Username => {"flash.getGameObjectS": "\"Ally\""},
            Server => {"auth.isLoggedIn": true, "flash.getGameObject": "\"Artix\""},
            Servers => {"auth.getServers": [{"sName": "Artix"}]},
        }
        Player(player::Request) skip [
            WaitForCombatExit, JoinMap, JumpToCell, GoToPlayer, WalkTo, Rest, EquipOutfit, WearOutfit,
        ] {
            Ready => {"player.getReadiness": 3},
            Map => {"player.getMap": "battleon"},
            Cell => {"player.getCell": "Enter"},
            Pad => {"player.getPad": "Spawn"},
            Hp => {"player.getHp": 100},
            MaxHp => {"player.getMaxHp": 200},
            Mp => {"player.getMp": 80},
            MaxMp => {"player.getMaxMp": 100},
            Level => {"player.getLevel": 10},
            Gold => {"player.getGold": 1000},
            Acs => {"player.getAcs": 100},
            State => {"player.getAvatarState": 1},
            Alive => {"player.isAlive": true},
            Position => {"player.getPosition": [20, 40]},
            ClassName => {"player.getClassName": "Mage"},
            UserId => {"player.getUserId": 1},
            CharId => {"player.getCharId": 2},
            Member => {"player.isMember": true},
            Afk => {"player.isAfk": false},
            Factions => {"player.getFactions": [{"sName": "Good"}]},
            Faction { query: faction() } => {"player.getFaction": {"sName": "Good"}},
            FactionRank { query: faction() } => {"player.getFactionRank": 1},
            FactionRep { query: faction() } => {"player.getFactionRep": 20},
            HasBoost { kind: Boost::Gold } => {"player.hasActiveBoost": true},
            Outfits => {"outfits.getNames": ["Farming"]},
            Auras => {"player.getAuras": [{"name": "Focus"}]},
            Aura { name: "Focus".into() } => {"player.getAura": {"name": "Focus"}},
            HasAura { name: "Focus".into() } => {"player.hasAura": true},
        }
        Players(players::Request) {
            All => {"players.getAll": [{"username": "Ally", "userId": 2}]},
            Get { username: "Ally".into() } => {"players.get": {"username": "Ally", "userId": 2}},
        }
        World(world::Request) skip [MonsterDrops, SetSpawnPoint, MapItem, LoadSwf, Reload] {
            AreaId => {"world.getAreaId": 7},
            RoomNumber => {"world.getAreaName": "battleon-1"},
            Cells => {"player.getReadiness": 3, "world.getCells": ["Enter"]},
            CellPads => {"player.getReadiness": 3, "world.getCellPads": ["Spawn"]},
            Monsters { cell: None } => {"world.getMonsters": [{"monMapId": 1}]},
            Monster { query: monster() } => {"world.findMonster": {"monMapId": 1}},
            MonsterAvailable { query: monster() } => {
                "world.getAvailableMonstersHere": [{"monMapId": 1, "name": "Frogzard"}],
            },
        }
        Combat(combat::Request) skip [
            Attack, UseSkill, CancelTarget, CancelAutoAttack, Exit, Kill, Hunt, Farm,
        ] {
            Target => {"combat.getTarget": {"type": "monster", "monMapId": 1}},
            HasTarget => {"combat.hasTarget": true},
            CanUseSkill { skill } => {"combat.canUseSkill": true},
            SkillCooldown { skill } => {"combat.getSkillCooldownRemaining": 100},
        }
        Inventory(inventory::Request) skip [Equip, EquipByEnhancement, Unequip, Wear, Use] {
            Items => {"inventory.getItems": [{"itemId": 7}]},
            Item { query: item() } => {"inventory.getItem": {"itemId": 7, "quantity": 2}},
            Quantity { query: item() } => {"inventory.getQuantity": 2},
            Contains { query: item(), quantity: None } => {"inventory.getQuantity": 2},
            Equipped { query: item() } => {"inventory.isEquipped": true},
            Slots => {"inventory.getSlots": 40},
            UsedSlots { pool: None } => {"inventory.getUsedSlots": 20},
            AvailableSlots { pool: None } => {"inventory.getAvailableSlots": 20},
        }
        TempInventory(inventory::TempRequest) {
            Items => {"tempInventory.getItems": [{"itemId": 7}]},
            Item { query: item() } => {"tempInventory.getItem": {"itemId": 7, "quantity": 2}},
            Quantity { query: item() } => {"tempInventory.getQuantity": 2},
            Contains { query: item(), quantity: None } => {"tempInventory.getQuantity": 2},
        }
        Bank(bank::Request) skip [Load, Open, Deposit, Withdraw, Swap] {
            Items => {
                "player.getReadiness": 3, "bank.isLoaded": true, "bank.getItems": [{"itemId": 7}],
            },
            Item { query: item() } => {
                "player.getReadiness": 3, "bank.isLoaded": true,
                "bank.getItem": {"itemId": 7, "quantity": 2},
            },
            Quantity { query: item() } => {
                "player.getReadiness": 3, "bank.isLoaded": true,
                "bank.getItem": {"itemId": 7, "quantity": 2},
            },
            Contains { query: item(), quantity: None } => {
                "player.getReadiness": 3, "bank.isLoaded": true,
                "bank.getItem": {"itemId": 7, "quantity": 2},
            },
            Slots => {"bank.getSlots": 40},
            UsedSlots => {"bank.getUsedSlots": 20},
            AvailableSlots => {"bank.getAvailableSlots": 20},
            IsOpen => {"bank.isOpen": true},
        }
        House(house::Request) {
            Items => {"house.getItems": [{"itemId": 7}]},
            Item { query: item() } => {"house.getItem": {"itemId": 7, "quantity": 2}},
            Quantity { query: item() } => {"house.getQuantity": 2},
            Contains { query: item(), quantity: None } => {"house.getQuantity": 2},
            Slots => {"house.getSlots": 40},
            UsedSlots => {"house.getUsedSlots": 20},
            AvailableSlots => {"house.getAvailableSlots": 20},
        }
        Items(items::Request) skip [Ensure] {
            Contains { query: item(), quantity: None } => {"items.locate": {"inventory": 2}},
        }
        Drops(drops::Request) skip [Accept, Reject] {
            Items => {"drops.getItems": [{"itemId": 7}]},
            Item { query: item() } => {"drops.getItem": {"itemId": 7, "quantity": 2}},
            Contains { query: Some(item()), quantity: None } => {"drops.contains": true},
        }
        Quests(quests::Request) skip [LoadBatch, Accept, AcceptBatch, Complete, Abandon, FakeComplete] {
            Get { quest_id: 7, silent: None } => {"player.hasAvatar": true, "quests.get": {"id": 7}},
            Accepted => {"quests.getAccepted": [{"id": 7}]},
            InProgress { quest_id: 7 } => {"quests.isInProgress": true},
            Available { quest_id: 7 } => {"quests.isAvailable": true},
            CanComplete { quest_id: 7 } => {"quests.canComplete": true},
            MaxTurnIns { quest_id: 7 } => {"quests.getMaxTurnIns": 2},
            History { quest_id: 7, silent: None } => {
                "player.hasAvatar": true, "quests.getHistory": {"completed": true},
            },
        }
        Shops(shops::Request) skip [Load, LoadHairShop, Close, Buy, Sell, EnhanceItem] {
            Current => {"shops.getShop": {"id": 7, "items": [{"itemId": 7, "shopItemId": 1}]}},
            Items => {"shops.getShop": {"id": 7, "items": [{"itemId": 7, "shopItemId": 1}]}},
            Item { query: listing() } => {"shops.getItem": {"itemId": 7, "shopItemId": 1}},
            IsOpen { shop_id: None } => {"shops.isOpen": true},
            CanBuy { query: listing(), quantity: None } => {"shops.canBuyItem": true},
            MaxBuyQuantity { query: listing() } => {"shops.getMaxBuyQuantity": 2},
        }
        Flash(flash::Request) skip [Set, Call] {
            Get { path: "world.name".into() } => {"flash.getGameObject": "1"},
            GetStatic { path: "world.name".into() } => {"flash.getGameObjectS": "1"},
            IsNull { path: "world.name".into() } => {"flash.isNull": false},
        }
        Skua(skua::Request) skip [Call, Jump, Wait, Events, Counters, StopForCounter] {
            BagFreeSlots => {"skua.freeSlots": 20},
            MiscFreeSlots => {"skua.freeSlots": 20},
            BankFreeSlots => {"skua.freeSlots": 20},
            HouseFreeSlots => {"skua.freeSlots": 20},
            Position => {"player.getPosition": [20, 40]},
            MapName => {"player.getMap": "battleon"},
            MapLoaded => {"skua.mapLoaded": true},
            MapTitle => {"skua.mapTitle": "Battleon"},
            IsConnected => {"auth.isLoggedIn": true},
            CurrentMonsters => {"skua.currentMonsters": "[]"},
            SelfAuras => {"skua.selfAuras": "[]"},
            TargetAuras => {"skua.targetAuras": "[]"},
        }
        AutoRelogin(automation::ReloginRequest) skip [Update] { Get => {}, }
        Settings(automation::SettingsRequest) skip [Update] { Get => {}, }
        ScriptOptions(automation::ScriptOptionsRequest) skip [Update] { Get => {}, }
        QuestRegistry(environment::QuestRequest) skip [Register, Unregister, UnregisterAll, Configure] {
            Registered => {},
            Config => {},
        }
        DropRegistry(environment::DropRequest) skip [Register, Unregister, UnregisterAll, Configure] {
            Registered => {},
            Config => {},
        }
        BoostRegistry(environment::BoostRequest) skip [Register, Unregister, UnregisterAll, Configure] {
            Registered => {},
            Config => {},
        }
        Session(session::Request) skip [Watch] {
            All => {},
            Get { username: "Ally".into() } => {},
        }
        Follow(follow::Request) skip [Start, Next, Stop] {}
        Army(army::Request) skip [
            Start, Sync, Gather, Until, Report, Settle, Gear, Rotate, Turn, Leave,
            LoopTaunt, TauntTurn, TauntLeave,
        ] {}
        Packets(packets::Request) skip [Subscribe, SendToServer, SendToClient] {}
        Events(events::Request) skip [Subscribe] {}
        Feeds(feeds::Request) skip [Next, Close] {}
        FileWatch(fs::WatchRequest) skip [Open, Next, Close] {}
        Fs(fs::Request) skip [Read, ReadChunk, Snapshot, Commit, Create, Write, Append, List, Stat, Remove] {}
        Script(script::Request) skip [Beep] {}
    }
}
