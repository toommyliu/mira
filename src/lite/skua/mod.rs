mod exports;
mod flash;
#[cfg(test)]
mod loopback;
mod rows;

use std::cell::{Cell, RefCell};

use super::{BridgeError, ProtocolBackend, Result, Value};

#[derive(Default)]
pub(super) struct Preferences {
    lite: RefCell<serde_json::Map<String, serde_json::Value>>,
    show_fps: Cell<bool>,
}

impl ProtocolBackend<'_> {
    fn json(&self, value: impl serde::Serialize) -> Result<Option<String>> {
        serde_json::to_string(&value)
            .map(Some)
            .map_err(|e| self.error(e))
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::Game;
    use crate::bridge::{AuthBackend, BankBackend, SkuaBackend, flash, skua};
    use mira_protocol::testing::{BANK, LOGIN};
    use serde_json::{Value, json};

    #[tokio::test]
    async fn item_name_search_matches_substrings_after_lowercasing() {
        let game = Game::new().await;
        let _peer = game.ready("[]").await;
        game.inject(
            r#""cmd":"loadInventoryBig","items":[
                {"ItemID":1,"sName":"Iron Key"},
                {"ItemID":2,"sName":"Émeraude"}]"#,
        )
        .await;
        let find = |name: &str| {
            let rows = game
                .backend()
                .find_items_by_name("world.myAvatar.items".into(), name.into())
                .unwrap()
                .unwrap();
            serde_json::from_str::<Vec<Value>>(&rows).unwrap()
        };
        assert_eq!(find("ON ke")[0]["sName"], "Iron Key");
        assert_eq!(find("éM")[0]["sName"], "Émeraude");
        assert_eq!(find("").len(), 2);
        assert!(find("Keys").is_empty());
    }

    #[tokio::test]
    #[expect(
        clippy::disallowed_methods,
        reason = "the fixture includes the full aura response"
    )]
    async fn lite_rows_match_the_shared_fixture() {
        let game = Game::new().await;
        let get = |path| {
            serde_json::from_str::<Value>(
                &flash::get_game_object(&game.bridge, path).unwrap().unwrap(),
            )
            .unwrap()
        };
        game.login();
        game.serve(game.server.http.reply(
            LOGIN,
            200,
            r#"{"login":{"bSuccess":1,"sToken":"ticket"},
            "servers":[{"sName":"North","sIP":"example.test","iPort":5588,"bOnline":1,
            "bUpg":1,"iChat":2,"iLevel":5,"iCount":12,"iMax":100}]}"#,
        ))
        .await;
        game.until(|| game.backend().is_server_selection_shown().unwrap())
            .await;
        let servers = get("serialCmd.servers");

        let _peer = game.ready("[]").await;
        game.inject(
            r#""cmd":"initUserData","uid":101,"data":{"strUsername":"Aster","CharID":201}"#,
        )
        .await;
        game.inject(r#""cmd":"loadInventoryBig","items":[
            {"ItemID":8,"CharItemID":700,"sName":"Pin","sDesc":"Brass","sType":"Cape","sES":"ba",
            "iQty":3,"iStk":5,"bEquip":1,"bUpg":1,"bWear":1,"bCoins":1,"EnhID":5,
            "EnhPatternID":16,"ProcID":419,"iLvl":6,"EnhLvl":7,"sLink":"pin","sFile":"pin.swf","sMeta":"ink"}],
            "hitems":[{"ItemID":9,"sName":"Lamp","sType":"Floor Item"}],
            "factions":[{"FactionID":5,"sName":"Tide","iRep":1200},{"FactionID":6,"sName":"Hill","iRep":302500}]"#).await;
        game.backend().load_items().unwrap();
        game.serve(game.server.http.reply(
            BANK,
            200,
            r#"[{"ItemID":10,"CharItemID":701,"sName":"Ring","sType":"Item","iQty":4}]"#,
        ))
        .await;
        game.until(|| game.backend().is_loaded().unwrap()).await;

        game.inject(
            r#""cmd":"getQuests","quests":[{"QuestID":12,"sName":"Light","iSlot":7,"iValue":2,
            "sDesc":"Find pins","sEndText":"Done","bOnce":1,"sField":"id0","iIndex":3,"bUpg":1,
            "iLvl":10,"iClass":15,"iReqCP":90,"FactionID":5,"iReqRep":30,"iGold":50,"iExp":60,
            "turnin":[{"ItemID":8,"iQty":2}],"oItems":{"8":{"sName":"Pin"}},
            "reqd":[{"ItemID":7,"iQty":1}],"oReqd":{"7":{"sName":"Badge"}},
            "oRewards":{"itemsS":{"1":{"sName":"Star"}},"itemsC":{"2":{"sName":"Moon"}},
            "itemsR":{"3":{"sName":"Sun"}},"itemsrand":{"4":{"sName":"Sky"}}},
            "reward":[{"ItemID":3,"iQty":1,"iRate":12.5,"iType":2}]},{"QuestID":13}]"#,
        )
        .await;
        game.inject(r#""cmd":"acceptQuest","bSuccess":1,"QuestID":12"#)
            .await;
        game.inject(r#""cmd":"loadShop","shopinfo":{"ShopID":45,"sName":"Forge","sField":"ia1","iIndex":8,"items":[
            {"ShopItemID":13,"ItemID":32,"sName":"Shield","iLvl":20,"iCost":80,"sQuest":"Light","sFaction":"Vale","iReqRep":300,
            "TokID":7,"TokName":"Shard","TokQty":3,"turnin":[{"ItemID":8,"sName":"Pin","iQty":12}]}]}"#).await;
        game.inject(
            r#""cmd":"sAct","actions":{"active":[
            {"ref":"i1","nam":"Bottle"},{"ref":"a4","nam":"Four"},{"ref":"a3","nam":"Three"},
            {"ref":"a2","nam":"Two"},{"ref":"a1","nam":"Mist","anim":"Cast,Glow","mp":12,"cd":2700,
            "damage":1.25,"icon":"fog","typ":"m","desc":"Slow","range":500,"tgtMax":4,"lock":1},
            {"ref":"aa","nam":"Strike"}]}"#,
        )
        .await;
        game.inject(
            r#""cmd":"ct","a":[{"cmd":"aura+","tInf":"p:101","aura":{
            "nam":"Guard","t":"s","dur":5,"val":3,"cat":"buff","icon":"shell","isNew":true}}]"#,
        )
        .await;
        let auras: Value =
            serde_json::from_str(&skua::self_auras(&game.bridge).unwrap().unwrap()).unwrap();
        let actual = json!({
            "serialCmd.servers":servers,
            "world.myAvatar.items":get("world.myAvatar.items"),
            "world.myAvatar.houseitems":get("world.myAvatar.houseitems"),
            "world.bankinfo.items":get("world.bankinfo.items"),
            "world.myAvatar.factions":get("world.myAvatar.factions"),
            "world.questTree":get("world.questTree"),
            "world.shopinfo":get("world.shopinfo"),
            "world.actions.active":get("world.actions.active"),
            "world.lock.buyItem":get("world.lock.buyItem"),
            "skua.selfAuras":auras,
        });
        let output = format!("{}\n", serde_json::to_string_pretty(&actual).unwrap());
        assert_eq!(output, include_str!("../../../skua/Fixtures/lite-v1.json"));
    }
}
