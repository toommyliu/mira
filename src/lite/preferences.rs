//! The native tab has no Flash stage. These display settings can be applied
//! unconditionally by scripts that also run in regular Mira.

use std::hash::{DefaultHasher, Hash, Hasher};

use crate::bridge::{Value, paths};
use mira_protocol::{
    state::world::World,
    wire::{self, Message},
};
use serde_json::{Value as Json, json};

pub(super) fn own_house(world: &World) -> bool {
    world.map.eq_ignore_ascii_case("house")
        && world
            .house
            .as_deref()
            .zip(world.me())
            .is_some_and(|(name, me)| !name.is_empty() && me.username.eq_ignore_ascii_case(name))
}

// Keep only a fingerprint of the expected display replay for the current house.
#[derive(PartialEq, Eq)]
pub(super) struct HouseReplay(u64);

impl HouseReplay {
    fn of(data: &Json) -> Self {
        let mut hash = DefaultHasher::new();
        data.hash(&mut hash);
        Self(hash.finish())
    }

    pub(super) fn expected(world: &World, data: &Json) -> Option<Self> {
        if !own_house(world) {
            return None;
        }
        let owner = regex::RegexBuilder::new(&regex::escape(world.house.as_deref()?))
            .case_insensitive(true)
            .build()
            .ok()?;
        let house = data["houseData"].to_string();
        let masked: Json = serde_json::from_str(&owner.replace_all(&house, "Skua user")).ok()?;
        Some(Self::of(&json!({
            "cmd":"moveToArea", "areaName":"house", "uoBranch":data.get("uoBranch")?,
            "strMapFileName":data["strMapFileName"].as_str()?, "intType":"1", "monBranch":[],
            "houseData":masked, "sExtra":"", "areaId":world.area()?.0, "strMapName":"house"
        })))
    }
}

// CoreBots changes the displayed level and masks the current house owner.
// Neither client-side replay should reach game state or the server.
fn display_replay(house: Option<&HouseReplay>, packet: &str) -> bool {
    let Ok(Message::Json(message)) = wire::parse(packet) else {
        return false;
    };
    let data = message.data;
    match message.cmd.as_str() {
        "levelUp" => {
            data["intExpToLevel"] == "0"
                && data["intLevel"] == 100
                && data.as_object().is_some_and(|fields| fields.len() == 3)
        }
        "moveToArea" => house.is_some_and(|expected| *expected == HouseReplay::of(&data)),
        _ => false,
    }
}

fn visual(path: &str) -> bool {
    if matches!(
        path,
        paths::SCALE
            | paths::STAGE_RATE
            | paths::SHOW_FPS
            | paths::RED_CROSS
            | paths::NAME_COLOR
            | paths::GUILD_COLOR
    ) {
        return true;
    }
    let Some(key) = path.strip_prefix(paths::LITE_PREFERENCES) else {
        return false;
    };
    matches!(
        key,
        "bQuestPin"
            | "bQuestNotif"
            | "bDisQPopup"
            | "bDisQTracker"
            | "bCharSelect"
            | "bChatUI"
            | "bChatFilter"
            | "bDisChatScroll"
            | "bHideUI"
            | "bAuras"
            | "bColorSets"
            | "bCustomDrops"
            | "bDraggable"
            | "bDisGround"
            | "bSkillCD"
            | "bHideNames"
            | "bHidePlayers"
            | "bCachePlayers"
            | "bFreezeMons"
            | "bHideMons"
            | "bMonsType"
            | "bDisAuraAnim"
            | "bDisDmgDisplay"
            | "bDisDmgStrobe"
            | "bDisMonAnim"
            | "bDisSelfMAnim"
            | "bDisSkillAnim"
            | "bDisSoundFX"
            | "bDisWepAnim"
            | "bDisHealBubble"
            | "bSmoothBG"
    )
}

pub(super) fn apply(house: Option<&HouseReplay>, callback: &str, args: &[Value]) -> Option<Value> {
    match (callback, args) {
        ("flash.sendClientPacket", [Value::String(packet), Value::String(kind)])
            if (kind == "str" && packet.starts_with("%xt%chatm%"))
                || (kind == "json" && display_replay(house, packet)) =>
        {
            Some(Value::Undefined)
        }
        ("flash.callGameFunction0", [Value::String(path)]) if path == paths::TOGGLE_MONSTERS => {
            Some(Value::Null)
        }
        ("flash.callGameFunction0", [Value::String(path)]) if path == paths::TOGGLE_QUEST_LOG => {
            Some(Value::from("null"))
        }
        ("flash.getGameObject", [Value::String(path)])
            if visual(path) || path == paths::POPUP_LABEL =>
        {
            Some(Value::Null)
        }
        ("flash.setGameObject", [Value::String(path), _]) if visual(path) => Some(Value::Undefined),
        ("flash.setGameObject", [Value::String(path), Value::Bool(enabled)])
            if matches!(
                (path.as_str(), *enabled),
                ("litePreference.data.bReaccept", false)
                    | (
                        "litePreference.data.bUntargetDead" | "litePreference.data.bUntargetSelf",
                        true
                    )
            ) =>
        {
            Some(Value::Undefined)
        }
        (
            "flash.getGameObjectKey" | "flash.setGameObjectKey",
            [Value::String(path), Value::String(key), ..],
        ) if path == "litePreference.data.dOptions"
            && matches!(
                key.as_str(),
                "disRed"
                    | "hideGuild"
                    | "hideSelf"
                    | "termsAgree"
                    | "showNames"
                    | "showShadows"
                    | "auraAnimSelf"
                    | "groundSelf"
            ) =>
        {
            Some(Value::Null)
        }
        ("skua.disableDeathAd" | "skua.untargetSelf", _) => Some(Value::Undefined),
        _ => None,
    }
}
