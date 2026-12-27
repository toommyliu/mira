//! The native tab has no Flash stage. These display settings can be applied
//! unconditionally by scripts that also run in regular Mira.

use crate::bridge::{Value, paths};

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

pub(super) fn apply(callback: &str, args: &[Value]) -> Option<Value> {
    match (callback, args) {
        ("flash.sendClientPacket", [Value::String(packet), Value::String(kind)])
            if kind == "str" && packet.starts_with("%xt%chatm%") =>
        {
            Some(Value::Undefined)
        }
        ("flash.callGameFunction0", [Value::String(path)]) if path == paths::TOGGLE_MONSTERS => {
            Some(Value::Null)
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
