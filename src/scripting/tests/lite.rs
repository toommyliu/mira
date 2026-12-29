use super::*;

pub(crate) fn hunt(player: Player) -> Vec<String> {
    let folder = Folder::new(&[("hunt.ts", include_str!("../../../examples/hunt.ts"))]);
    let done = start(&folder, "hunt.ts", Limits::default(), player).finish();
    assert_eq!(done.outcome, Outcome::Completed, "{:?}", done.logs);
    done.logs
}

// Replay the worker's requests through the player mailbox on builders without .NET.
pub(crate) fn requests(player: Player) {
    use crate::{
        ids::RunId,
        scripting::{
            CallId,
            calls::{Replier, ScriptRun},
            runtime::Command,
            skua,
        },
    };
    let run = RunId(777);
    let (tx, rx) = mpsc::channel();
    let mut next = 0;
    let mut ask = |op: serde_json::Value| {
        next += 1;
        let id = CallId(next);
        let request = skua::asked(op.clone()).unwrap_or_else(|e| panic!("{op}: {e}"));
        player(ToPlayer::Call(Call {
            run: ScriptRun::Skua(run),
            id,
            request,
            reply: Replier::new(id, tx.clone()),
        }));
        let Command::Reply {
            id: received,
            reply,
        } = rx.recv_timeout(Duration::from_secs(6)).unwrap()
        else {
            panic!()
        };
        assert_eq!(received, id);
        reply.unwrap_or_else(|e| panic!("{op}: {e}"))
    };
    let callback = |name: &str, args: serde_json::Value| json!({"domain":"skua","op":"call","function":name,"args":args});
    for (field, expected) in [
        ("sfc.myUserName", r#""Walker""#),
        ("world.myAvatar.objData.CharID", "192"),
        ("world.uoTree.walker.intHP", "800"),
        ("world.uoTree.Walker.intHPMax", "900"),
    ] {
        assert_eq!(
            ask(callback("flash.getGameObject", json!([field]))),
            expected
        );
    }
    assert_eq!(ask(json!({"domain":"bank","op":"load"})), true);
    let bank = ask(callback(
        "skua.findItemsByName",
        json!(["world.bankinfo.items", "Spare"]),
    ));
    assert_eq!(bank[0]["iQty"], 2);
    assert_eq!(
        ask(json!({"domain":"quests","op":"accept","questId":71})),
        true
    );
    assert_eq!(
        ask(callback("skua.GetAuraRuleStacks", json!(["Self", "Ward"]))),
        2.5
    );
    assert_eq!(
        ask(callback("skua.getAuraStacks", json!(["Self", "Ward"]))),
        2
    );
    assert_eq!(
        ask(callback("skua.GetAuraRuleStacks", json!(["Self", "Focus"]))),
        3.
    );
    let active = ask(callback("skua.activeQuests", json!([])));
    assert_eq!(active[0]["oRewards"]["itemsS"]["700"]["sName"], "Shell");
    assert_eq!(active[0]["reward"][0]["ItemID"], 700);
    let (waiting, arrived) = mpsc::channel();
    let id = CallId(999);
    player(ToPlayer::Call(Call{
        run:ScriptRun::Skua(run),id,
        request:skua::asked(json!({"domain":"skua","op":"wait","condition":{"kind":"cellChange","name":"Bridge","intervalMs":100},"timeoutMs":1000})).unwrap(),
        reply:Replier::new(id,waiting),
    }));
    assert_eq!(
        ask(
            json!({"domain":"skua","op":"jump","cell":"Bridge","pad":"Spawn","autoCorrect":false,"clientOnly":true})
        ),
        true
    );
    let Command::Reply { reply, .. } = arrived.recv_timeout(Duration::from_secs(2)).unwrap() else {
        panic!()
    };
    assert_eq!(reply.unwrap(), true);

    assert_eq!(
        ask(
            json!({"domain":"skua","op":"jump","cell":"Hall","pad":"Spawn","autoCorrect":true,"clientOnly":false})
        ),
        true
    );
    assert_eq!(
        ask(json!({"domain":"combat","op":"attack","query":"Frogzard"})),
        true
    );
    assert_eq!(
        ask(
            json!({"domain":"skua","op":"wait","condition":{"kind":"monsterDeath"},"timeoutMs":3000})
        ),
        true
    );
    assert_eq!(
        ask(json!({"domain":"drops","op":"accept","query":{"itemId":604}})),
        true
    );
    for (id, key) in [(604, "inventory"), (601, "temporary"), (20, "bank")] {
        let found = ask(callback("skua.findAddedItem", json!([id])));
        assert_eq!(found[key][0]["ItemID"], id);
    }
    assert_eq!(
        ask(json!({"domain":"quests","op":"canComplete","questId":71})),
        true
    );
    assert_eq!(
        ask(callback(
            "flash.callGameFunction",
            json!(["world.maximumQuestTurnIns", 71])
        )),
        "2"
    );
    assert_eq!(
        ask(json!({"domain":"quests","op":"complete","questId":71,"turnIns":2})),
        true
    );
    assert_eq!(
        ask(callback(
            "flash.callGameFunction",
            json!(["openArmorCustomize"])
        )),
        "false"
    );
    assert_eq!(ask(json!({"domain":"shops","op":"load","shopId":2})), true);
    assert_eq!(
        ask(callback(
            "flash.callGameFunction",
            json!(["world.maximumShopBuys", {"ShopItemID":31}])
        )),
        "16"
    );
    assert_eq!(
        ask(json!({"domain":"shops","op":"buy","query":"Tonic","quantity":5})),
        true
    );
    assert_eq!(
        ask(json!({"domain":"shops","op":"loadHairShop","shopId":6})),
        true
    );
    assert_eq!(
        ask(json!({"domain":"inventory","op":"quantity","query":"Tonic"})),
        8
    );
    assert_eq!(ask(json!({"domain":"player","op":"gold"})), 960);
    ask(callback(
        "flash.sendClientPacket",
        json!([r#"{"cmd":"updateQuest","iValue":7,"iIndex":55}"#, "json"]),
    ));
    assert_eq!(
        ask(callback(
            "flash.callGameFunction",
            json!(["world.getQuestValue", 55])
        )),
        "7"
    );
    player(ToPlayer::Ended(run));
}

pub(crate) fn corebots(player: Player) {
    let home = std::path::PathBuf::from(std::env::var_os("MIRA_SKUA_TEST_HOME").unwrap());
    let core = fs::read_to_string(home.join("Scripts/CoreBots.cs")).unwrap();
    let folder = Folder::new(&[
        ("Scripts/CoreBots.cs", &core),
        (
            "Scripts/Farm.cs",
            r#"
//cs_include Scripts/CoreBots.cs
using Skua.Core.Interfaces;
using System;
public class Farm {
    public void ScriptMain(IScriptInterface bot) {
        var core = CoreBots.Instance;
        core.ActionDelay = 10;
        bot.Options.ActionDelay = 10;
        if (bot.Player.Level != 70 || bot.Player.Health != 800) throw new Exception("player stats");
        if (core.Username() != "Walker" || bot.Flash.GetGameObject<int>("world.myAvatar.objData.CharID") != 192)
            throw new Exception("character");
        if (bot.Inventory.HasSpaceFor(bot.Inventory.GetItem(401)) || !bot.Inventory.HasSpaceFor(bot.Inventory.GetItem(402),87))
            throw new Exception("stack space");
        bot.Bank.Load();
        if (!core.CheckInventory("Spare", 2, false)) throw new Exception("bank");
        if (bot.Quests.EnsureLoad(71) == null || !core.EnsureAccept(71) || !bot.Quests.IsInProgress(71))
            throw new Exception("accept");
        var loaded=bot.Quests.EnsureLoad(71);
        if (loaded.Rewards.Count != 1 || loaded.Rewards[0].ID != 700 || loaded.SimpleRewards.Count != 1)
            throw new Exception("quest rewards");
        if (bot.Self.GetAuraRuleStacks("Ward") != 2.5f || bot.Self.GetAura("Ward")?.RemainingTime is not > 0)
            throw new Exception("aura rules");
        bot.Map.Jump("Hall", "Spawn");
        bot.Kill.Monster("Frogzard");
        bot.Drops.Pickup(604);
        if (!core.CheckInventory("Crystal") || !core.CheckInventory(601) || !bot.Quests.CanComplete(71))
            throw new Exception("drops");
        if (core.EnsureCompleteMulti(71) != 2 || bot.Quests.IsInProgress(71)) throw new Exception("turn-in");
        bot.Flash.CallGameFunction("openArmorCustomize");
        bot.Flash.SetGameObject("world.SCALE", 10);
        bot.Shops.Load(2);
        core.BuyItem("forest", 2, "Tonic", 5);
        bot.Shops.LoadHairShop(6);
        if (!core.CheckInventory("Tonic", 8) || bot.Player.Gold != 960) throw new Exception("shop");
        bot.Quests.UpdateQuest(7, 55);
        if (bot.Flash.CallGameFunction<int>("world.getQuestValue", 55) != 7) throw new Exception("progress");
        bot.Log("Farm complete");
    }
}
"#,
        ),
    ]);
    let root = folder.0.path();
    let resources = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/Resources");
    crate::scripting::init_skua_runner(
        crate::packages::dotnet::init(
            &resources,
            root.join("dotnet"),
            Default::default(),
            Default::default(),
        ),
        root.into(),
        root.join("packages"),
        root.join("cache"),
    );
    let done = start(&folder, "Scripts/Farm.cs", Limits::default(), player).finish();
    assert_eq!(done.outcome, Outcome::Completed, "{:?}", done.logs);
    assert!(
        done.logs
            .iter()
            .any(|entry| entry.contains("Farm complete")),
        "{:?}",
        done.logs
    );
}
