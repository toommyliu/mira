// AUTO-GENERATED FILE. DO NOT EDIT.
#![allow(dead_code)]

use super::{DecodeError, Value, arg, decode};

pub(crate) const EXPORTS: &[&str] = &[
    "auth.connectTo",
    "auth.getServers",
    "auth.isLoggedIn",
    "auth.isTemporarilyKicked",
    "auth.login",
    "auth.logout",
    "bank.deposit",
    "bank.getBoostCandidates",
    "bank.getItem",
    "bank.getItems",
    "bank.getSlots",
    "bank.getUsedSlots",
    "bank.isLoaded",
    "bank.isOpen",
    "bank.loadItems",
    "bank.open",
    "bank.swap",
    "bank.withdraw",
    "combat.attackMonster",
    "combat.cancelAutoAttack",
    "combat.cancelTarget",
    "combat.canUseSkill",
    "combat.castConsumableOnMonster",
    "combat.engageMonster",
    "combat.getConsumableSkillItem",
    "combat.getSkillCooldownRemaining",
    "combat.getSnapshot",
    "combat.getTarget",
    "combat.hasTarget",
    "combat.useSkill",
    "drops.accept",
    "drops.getItem",
    "drops.getItems",
    "drops.isUsingCustomDrops",
    "drops.reject",
    "drops.toggleUi",
    "extras.setAuraTextEnabled",
    "extras.setBankSearchEnabled",
    "extras.setChatRecallEnabled",
    "extras.setCopyMenusEnabled",
    "extras.setDamageTextEnabled",
    "extras.setHideMusicButtonEnabled",
    "extras.setPercentagesEnabled",
    "extras.setTimersEnabled",
    "flash.callGameFunction",
    "flash.callGameFunction0",
    "flash.getArrayObject",
    "flash.getConnMcText",
    "flash.getGameObject",
    "flash.getGameObjectKey",
    "flash.getGameObjectS",
    "flash.hideConnMc",
    "flash.isConnMcBackButtonVisible",
    "flash.isNull",
    "flash.isTextFieldFocused",
    "flash.selectArrayObjects",
    "flash.sendClientPacket",
    "flash.setArrayObject",
    "flash.setGameObject",
    "flash.setGameObjectKey",
    "flash.setServerPacketLines",
    "house.getItem",
    "house.getItems",
    "house.getSlots",
    "house.getUsedSlots",
    "inventory.equip",
    "inventory.getBoostCandidates",
    "inventory.getItem",
    "inventory.getItems",
    "inventory.getQuantity",
    "inventory.getSlots",
    "inventory.getUsedSlots",
    "inventory.isEquipped",
    "inventory.unequip",
    "inventory.use",
    "inventory.wear",
    "items.held",
    "items.locate",
    "outfits.equip",
    "outfits.get",
    "outfits.getAll",
    "outfits.wear",
    "player.getAcs",
    "player.getAuras",
    "player.getCell",
    "player.getCharId",
    "player.getClassName",
    "player.getData",
    "player.getFaction",
    "player.getFactionRank",
    "player.getFactionRep",
    "player.getFactions",
    "player.getGender",
    "player.getGold",
    "player.getHp",
    "player.getLevel",
    "player.getMap",
    "player.getMaxHp",
    "player.getMaxMp",
    "player.getMp",
    "player.getPad",
    "player.getPosition",
    "player.getReadiness",
    "player.getState",
    "player.getUserId",
    "player.goToPlayer",
    "player.hasActiveBoost",
    "player.hasAvatar",
    "player.isAfk",
    "player.isInGameAt",
    "player.isMember",
    "player.joinMap",
    "player.jump",
    "player.rest",
    "player.walkTo",
    "players.get",
    "players.getAll",
    "quests.abandon",
    "quests.accept",
    "quests.canComplete",
    "quests.complete",
    "quests.completeMax",
    "quests.fakeComplete",
    "quests.get",
    "quests.getAccepted",
    "quests.getDropItems",
    "quests.getEligibility",
    "quests.getHistory",
    "quests.getLoaded",
    "quests.getMaxTurnIns",
    "quests.getPresence",
    "quests.isAvailable",
    "quests.isInProgress",
    "quests.load",
    "settings.enemyMagnet",
    "settings.provokeCell",
    "settings.resetCustomGuild",
    "settings.resetCustomName",
    "settings.setAdsVisible",
    "settings.setAnimationsEnabled",
    "settings.setAuraHudsActive",
    "settings.setCollisionsEnabled",
    "settings.setCustomGuild",
    "settings.setCustomName",
    "settings.setFrameRate",
    "settings.setInfiniteRange",
    "settings.setOtherPlayersVisible",
    "settings.setStageFrameRate",
    "settings.setWalkSpeed",
    "settings.setWorldVisible",
    "settings.skipCutscenes",
    "shops.buy",
    "shops.canBuyItem",
    "shops.canEnhance",
    "shops.close",
    "shops.enhance",
    "shops.getItem",
    "shops.getMaxBuyQuantity",
    "shops.getShop",
    "shops.isOpen",
    "shops.load",
    "shops.loadHairShop",
    "shops.openArmorCustomizer",
    "shops.sell",
    "skua.attackMonsterID",
    "skua.attackMonsterName",
    "skua.attackPlayer",
    "skua.availableMonsters",
    "skua.buyItemByID",
    "skua.buyItemByName",
    "skua.canUseSkill",
    "skua.clickServer",
    "skua.connectToServer",
    "skua.disableDeathAd",
    "skua.disableFX",
    "skua.findItemsById",
    "skua.findItemsByName",
    "skua.gender",
    "skua.GetAuraRuleStacks",
    "skua.GetAuraSnapshots",
    "skua.GetAurasValue",
    "skua.getAvatar",
    "skua.getLoadouts",
    "skua.GetMonsterAuraByID",
    "skua.GetMonsterAuraByName",
    "skua.getMonsters",
    "skua.GetPlayerAura",
    "skua.getShopItem",
    "skua.getShopItemByID",
    "skua.getSubjectAuras",
    "skua.getTargetMonster",
    "skua.getUnmetPurchaseRequirements",
    "skua.globalCooldownRemaining",
    "skua.HasAnyActiveAura",
    "skua.hasInventoryCategories",
    "skua.hasTarget",
    "skua.hidePlayers",
    "skua.infiniteRange",
    "skua.inventoryBagUsedSlots",
    "skua.inventoryHasSpaceFor",
    "skua.inventoryMiscSlots",
    "skua.inventoryMiscUsedSlots",
    "skua.inventoryPool",
    "skua.isFavoriteItem",
    "skua.isKicked",
    "skua.isLoggedIn",
    "skua.isPlayerLoaded",
    "skua.jumpCorrectRoom",
    "skua.killLag",
    "skua.magnetize",
    "skua.rebuildAuraArray",
    "skua.rebuildmonTree",
    "skua.rebuilduoTree",
    "skua.rejectExcept",
    "skua.skillCooldownRemaining",
    "skua.skipCutscenes",
    "skua.untargetSelf",
    "skua.useSkill",
    "skua.walkTo",
    "tempInventory.getItem",
    "tempInventory.getItems",
    "world.findMonsters",
    "world.getAvailableMonsterMapIds",
    "world.getAvailableMonstersHere",
    "world.getCellPads",
    "world.getCells",
    "world.getJumpChoices",
    "world.getLocation",
    "world.getMapItem",
    "world.getMonster",
    "world.getMonsters",
    "world.isActionAvailable",
    "world.isCellReady",
    "world.isMonsterAvailable",
    "world.loadSwf",
    "world.reload",
    "world.requestMonsterDrops",
    "world.setSpawnPoint",
];

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Event {
    Connection { status: String },
    Debug { message: String },
    ExtensionResponse { packet: crate::bridge::Response },
    Loaded,
    Progress { percent: i32 },
    SmartFoxDebug { line: String },
}

impl Event {
    pub(crate) fn parse(name: &str, args: &[Value]) -> Result<Option<Self>, DecodeError> {
        Ok(Some(match name {
            "onConnection" => Self::Connection {
                status: decode("onConnection", arg(args, 0))?,
            },
            "onDebug" => Self::Debug {
                message: decode("onDebug", arg(args, 0))?,
            },
            "onExtensionResponse" => Self::ExtensionResponse {
                packet: decode("onExtensionResponse", arg(args, 0))?,
            },
            "onLoaded" => Self::Loaded,
            "onProgress" => Self::Progress {
                percent: decode("onProgress", arg(args, 0))?,
            },
            "onSmartFoxDebug" => Self::SmartFoxDebug {
                line: decode("onSmartFoxDebug", arg(args, 0))?,
            },
            _ => return Ok(None),
        }))
    }
}

pub(crate) mod auth {
    use crate::bridge::{CallError, Loader, Value, decode};

    pub(crate) fn connect_to(loader: &impl Loader, server: &str) -> Result<Value, CallError> {
        let call_args = vec![Value::String(server.to_owned())];
        let reply = loader.call("auth.connectTo", call_args)?;
        Ok(decode("auth.connectTo", reply)?)
    }

    pub(crate) fn get_servers(loader: &impl Loader) -> Result<Value, CallError> {
        let call_args = vec![];
        let reply = loader.call("auth.getServers", call_args)?;
        Ok(decode("auth.getServers", reply)?)
    }

    pub(crate) fn is_logged_in(loader: &impl Loader) -> Result<bool, CallError> {
        let call_args = vec![];
        let reply = loader.call("auth.isLoggedIn", call_args)?;
        Ok(decode("auth.isLoggedIn", reply)?)
    }

    pub(crate) fn is_temporarily_kicked(loader: &impl Loader) -> Result<bool, CallError> {
        let call_args = vec![];
        let reply = loader.call("auth.isTemporarilyKicked", call_args)?;
        Ok(decode("auth.isTemporarilyKicked", reply)?)
    }

    pub(crate) fn login(
        loader: &impl Loader,
        username: &str,
        password: &str,
    ) -> Result<(), CallError> {
        let call_args = vec![
            Value::String(username.to_owned()),
            Value::String(password.to_owned()),
        ];
        let reply = loader.call("auth.login", call_args)?;
        Ok(decode("auth.login", reply)?)
    }

    pub(crate) fn logout(loader: &impl Loader) -> Result<(), CallError> {
        let call_args = vec![];
        let reply = loader.call("auth.logout", call_args)?;
        Ok(decode("auth.logout", reply)?)
    }
}

pub(crate) mod bank {
    use crate::bridge::{CallError, Loader, Value, decode};

    pub(crate) fn deposit(loader: &impl Loader, selector: Value) -> Result<bool, CallError> {
        let call_args = vec![selector];
        let reply = loader.call("bank.deposit", call_args)?;
        Ok(decode("bank.deposit", reply)?)
    }

    pub(crate) fn get_boost_candidates(loader: &impl Loader) -> Result<Value, CallError> {
        let call_args = vec![];
        let reply = loader.call("bank.getBoostCandidates", call_args)?;
        Ok(decode("bank.getBoostCandidates", reply)?)
    }

    pub(crate) fn get_item(loader: &impl Loader, selector: Value) -> Result<Value, CallError> {
        let call_args = vec![selector];
        let reply = loader.call("bank.getItem", call_args)?;
        Ok(decode("bank.getItem", reply)?)
    }

    pub(crate) fn get_items(loader: &impl Loader) -> Result<Value, CallError> {
        let call_args = vec![];
        let reply = loader.call("bank.getItems", call_args)?;
        Ok(decode("bank.getItems", reply)?)
    }

    pub(crate) fn get_slots(loader: &impl Loader) -> Result<i32, CallError> {
        let call_args = vec![];
        let reply = loader.call("bank.getSlots", call_args)?;
        Ok(decode("bank.getSlots", reply)?)
    }

    pub(crate) fn get_used_slots(loader: &impl Loader) -> Result<i32, CallError> {
        let call_args = vec![];
        let reply = loader.call("bank.getUsedSlots", call_args)?;
        Ok(decode("bank.getUsedSlots", reply)?)
    }

    pub(crate) fn is_loaded(loader: &impl Loader) -> Result<bool, CallError> {
        let call_args = vec![];
        let reply = loader.call("bank.isLoaded", call_args)?;
        Ok(decode("bank.isLoaded", reply)?)
    }

    pub(crate) fn is_open(loader: &impl Loader) -> Result<bool, CallError> {
        let call_args = vec![];
        let reply = loader.call("bank.isOpen", call_args)?;
        Ok(decode("bank.isOpen", reply)?)
    }

    pub(crate) fn load_items(loader: &impl Loader) -> Result<(), CallError> {
        let call_args = vec![];
        let reply = loader.call("bank.loadItems", call_args)?;
        Ok(decode("bank.loadItems", reply)?)
    }

    pub(crate) fn open(loader: &impl Loader) -> Result<bool, CallError> {
        let call_args = vec![];
        let reply = loader.call("bank.open", call_args)?;
        Ok(decode("bank.open", reply)?)
    }

    pub(crate) fn swap(
        loader: &impl Loader,
        inventory_selector: Value,
        bank_selector: Value,
    ) -> Result<bool, CallError> {
        let call_args = vec![inventory_selector, bank_selector];
        let reply = loader.call("bank.swap", call_args)?;
        Ok(decode("bank.swap", reply)?)
    }

    pub(crate) fn withdraw(loader: &impl Loader, selector: Value) -> Result<bool, CallError> {
        let call_args = vec![selector];
        let reply = loader.call("bank.withdraw", call_args)?;
        Ok(decode("bank.withdraw", reply)?)
    }
}

pub(crate) mod combat {
    use crate::bridge::{CallError, Loader, Value, decode};

    pub(crate) fn attack_monster(loader: &impl Loader, selector: Value) -> Result<bool, CallError> {
        let call_args = vec![selector];
        let reply = loader.call("combat.attackMonster", call_args)?;
        Ok(decode("combat.attackMonster", reply)?)
    }

    pub(crate) fn cancel_auto_attack(loader: &impl Loader) -> Result<(), CallError> {
        let call_args = vec![];
        let reply = loader.call("combat.cancelAutoAttack", call_args)?;
        Ok(decode("combat.cancelAutoAttack", reply)?)
    }

    pub(crate) fn cancel_target(loader: &impl Loader) -> Result<(), CallError> {
        let call_args = vec![];
        let reply = loader.call("combat.cancelTarget", call_args)?;
        Ok(decode("combat.cancelTarget", reply)?)
    }

    pub(crate) fn can_use_skill(loader: &impl Loader, index: i32) -> Result<bool, CallError> {
        let call_args = vec![Value::Number(f64::from(index))];
        let reply = loader.call("combat.canUseSkill", call_args)?;
        Ok(decode("combat.canUseSkill", reply)?)
    }

    pub(crate) fn cast_consumable_on_monster(
        loader: &impl Loader,
        selector: Value,
        expected_item_id: i32,
    ) -> Result<Value, CallError> {
        let call_args = vec![selector, Value::Number(f64::from(expected_item_id))];
        let reply = loader.call("combat.castConsumableOnMonster", call_args)?;
        Ok(decode("combat.castConsumableOnMonster", reply)?)
    }

    pub(crate) fn engage_monster(
        loader: &impl Loader,
        cell: &str,
        monster_map_id: f64,
        first_attack: bool,
        player_auras: bool,
        target_auras: bool,
        allies: bool,
    ) -> Result<Value, CallError> {
        let call_args = vec![
            Value::String(cell.to_owned()),
            Value::Number(monster_map_id),
            Value::Bool(first_attack),
            Value::Bool(player_auras),
            Value::Bool(target_auras),
            Value::Bool(allies),
        ];
        let reply = loader.call("combat.engageMonster", call_args)?;
        Ok(decode("combat.engageMonster", reply)?)
    }

    pub(crate) fn get_consumable_skill_item(loader: &impl Loader) -> Result<Value, CallError> {
        let call_args = vec![];
        let reply = loader.call("combat.getConsumableSkillItem", call_args)?;
        Ok(decode("combat.getConsumableSkillItem", reply)?)
    }

    pub(crate) fn get_skill_cooldown_remaining(
        loader: &impl Loader,
        index: i32,
    ) -> Result<i32, CallError> {
        let call_args = vec![Value::Number(f64::from(index))];
        let reply = loader.call("combat.getSkillCooldownRemaining", call_args)?;
        Ok(decode("combat.getSkillCooldownRemaining", reply)?)
    }

    pub(crate) fn get_snapshot(
        loader: &impl Loader,
        player_auras: Option<bool>,
        target_auras: Option<bool>,
        include_allies: Option<bool>,
    ) -> Result<Value, CallError> {
        let call_args = vec![
            Value::Bool(player_auras.unwrap_or(true)),
            Value::Bool(target_auras.unwrap_or(true)),
            Value::Bool(include_allies.unwrap_or(true)),
        ];
        let reply = loader.call("combat.getSnapshot", call_args)?;
        Ok(decode("combat.getSnapshot", reply)?)
    }

    pub(crate) fn get_target(loader: &impl Loader) -> Result<Value, CallError> {
        let call_args = vec![];
        let reply = loader.call("combat.getTarget", call_args)?;
        Ok(decode("combat.getTarget", reply)?)
    }

    pub(crate) fn has_target(loader: &impl Loader) -> Result<bool, CallError> {
        let call_args = vec![];
        let reply = loader.call("combat.hasTarget", call_args)?;
        Ok(decode("combat.hasTarget", reply)?)
    }

    pub(crate) fn use_skill(
        loader: &impl Loader,
        index: &str,
        selector: Option<Value>,
        force: Option<bool>,
    ) -> Result<bool, CallError> {
        let call_args = vec![
            Value::String(index.to_owned()),
            selector.unwrap_or(Value::Null),
            Value::Bool(force.unwrap_or(false)),
        ];
        let reply = loader.call("combat.useSkill", call_args)?;
        Ok(decode("combat.useSkill", reply)?)
    }
}

pub(crate) mod drops {
    use crate::bridge::{CallError, Loader, Value, decode};

    pub(crate) fn accept(loader: &impl Loader, selector: Value) -> Result<i32, CallError> {
        let call_args = vec![selector];
        let reply = loader.call("drops.accept", call_args)?;
        Ok(decode("drops.accept", reply)?)
    }

    pub(crate) fn get_item(loader: &impl Loader, selector: Value) -> Result<Value, CallError> {
        let call_args = vec![selector];
        let reply = loader.call("drops.getItem", call_args)?;
        Ok(decode("drops.getItem", reply)?)
    }

    pub(crate) fn get_items(loader: &impl Loader) -> Result<Value, CallError> {
        let call_args = vec![];
        let reply = loader.call("drops.getItems", call_args)?;
        Ok(decode("drops.getItems", reply)?)
    }

    pub(crate) fn is_using_custom_drops(loader: &impl Loader) -> Result<bool, CallError> {
        let call_args = vec![];
        let reply = loader.call("drops.isUsingCustomDrops", call_args)?;
        Ok(decode("drops.isUsingCustomDrops", reply)?)
    }

    pub(crate) fn reject(loader: &impl Loader, selector: Value) -> Result<bool, CallError> {
        let call_args = vec![selector];
        let reply = loader.call("drops.reject", call_args)?;
        Ok(decode("drops.reject", reply)?)
    }

    pub(crate) fn toggle_ui(loader: &impl Loader) -> Result<(), CallError> {
        let call_args = vec![];
        let reply = loader.call("drops.toggleUi", call_args)?;
        Ok(decode("drops.toggleUi", reply)?)
    }
}

pub(crate) mod extras {
    use crate::bridge::{CallError, Loader, Value, decode};

    pub(crate) fn set_aura_text_enabled(
        loader: &impl Loader,
        enabled: bool,
    ) -> Result<(), CallError> {
        let call_args = vec![Value::Bool(enabled)];
        let reply = loader.call("extras.setAuraTextEnabled", call_args)?;
        Ok(decode("extras.setAuraTextEnabled", reply)?)
    }

    pub(crate) fn set_bank_search_enabled(
        loader: &impl Loader,
        enabled: bool,
    ) -> Result<(), CallError> {
        let call_args = vec![Value::Bool(enabled)];
        let reply = loader.call("extras.setBankSearchEnabled", call_args)?;
        Ok(decode("extras.setBankSearchEnabled", reply)?)
    }

    pub(crate) fn set_chat_recall_enabled(
        loader: &impl Loader,
        enabled: bool,
    ) -> Result<(), CallError> {
        let call_args = vec![Value::Bool(enabled)];
        let reply = loader.call("extras.setChatRecallEnabled", call_args)?;
        Ok(decode("extras.setChatRecallEnabled", reply)?)
    }

    pub(crate) fn set_copy_menus_enabled(
        loader: &impl Loader,
        enabled: bool,
    ) -> Result<(), CallError> {
        let call_args = vec![Value::Bool(enabled)];
        let reply = loader.call("extras.setCopyMenusEnabled", call_args)?;
        Ok(decode("extras.setCopyMenusEnabled", reply)?)
    }

    pub(crate) fn set_damage_text_enabled(
        loader: &impl Loader,
        enabled: bool,
    ) -> Result<(), CallError> {
        let call_args = vec![Value::Bool(enabled)];
        let reply = loader.call("extras.setDamageTextEnabled", call_args)?;
        Ok(decode("extras.setDamageTextEnabled", reply)?)
    }

    pub(crate) fn set_hide_music_button_enabled(
        loader: &impl Loader,
        enabled: bool,
    ) -> Result<(), CallError> {
        let call_args = vec![Value::Bool(enabled)];
        let reply = loader.call("extras.setHideMusicButtonEnabled", call_args)?;
        Ok(decode("extras.setHideMusicButtonEnabled", reply)?)
    }

    pub(crate) fn set_percentages_enabled(
        loader: &impl Loader,
        enabled: bool,
    ) -> Result<(), CallError> {
        let call_args = vec![Value::Bool(enabled)];
        let reply = loader.call("extras.setPercentagesEnabled", call_args)?;
        Ok(decode("extras.setPercentagesEnabled", reply)?)
    }

    pub(crate) fn set_timers_enabled(loader: &impl Loader, enabled: bool) -> Result<(), CallError> {
        let call_args = vec![Value::Bool(enabled)];
        let reply = loader.call("extras.setTimersEnabled", call_args)?;
        Ok(decode("extras.setTimersEnabled", reply)?)
    }
}

pub(crate) mod flash {
    use crate::bridge::{CallError, Loader, Value, decode};

    pub(crate) fn call_game_function(
        loader: &impl Loader,
        path: &str,
        args: Vec<Value>,
    ) -> Result<Option<String>, CallError> {
        let mut call_args = vec![Value::String(path.to_owned())];
        call_args.extend(args);
        let reply = loader.call("flash.callGameFunction", call_args)?;
        Ok(decode("flash.callGameFunction", reply)?)
    }

    pub(crate) fn call_game_function0(
        loader: &impl Loader,
        path: &str,
    ) -> Result<Option<String>, CallError> {
        let call_args = vec![Value::String(path.to_owned())];
        let reply = loader.call("flash.callGameFunction0", call_args)?;
        Ok(decode("flash.callGameFunction0", reply)?)
    }

    pub(crate) fn get_array_object(
        loader: &impl Loader,
        path: &str,
        index: i32,
    ) -> Result<Option<String>, CallError> {
        let call_args = vec![
            Value::String(path.to_owned()),
            Value::Number(f64::from(index)),
        ];
        let reply = loader.call("flash.getArrayObject", call_args)?;
        Ok(decode("flash.getArrayObject", reply)?)
    }

    pub(crate) fn get_conn_mc_text(loader: &impl Loader) -> Result<Option<String>, CallError> {
        let call_args = vec![];
        let reply = loader.call("flash.getConnMcText", call_args)?;
        Ok(decode("flash.getConnMcText", reply)?)
    }

    pub(crate) fn get_game_object(
        loader: &impl Loader,
        path: &str,
    ) -> Result<Option<String>, CallError> {
        let call_args = vec![Value::String(path.to_owned())];
        let reply = loader.call("flash.getGameObject", call_args)?;
        Ok(decode("flash.getGameObject", reply)?)
    }

    pub(crate) fn get_game_object_key(
        loader: &impl Loader,
        path: &str,
        key: &str,
    ) -> Result<Option<String>, CallError> {
        let call_args = vec![
            Value::String(path.to_owned()),
            Value::String(key.to_owned()),
        ];
        let reply = loader.call("flash.getGameObjectKey", call_args)?;
        Ok(decode("flash.getGameObjectKey", reply)?)
    }

    pub(crate) fn get_game_object_s(
        loader: &impl Loader,
        path: &str,
    ) -> Result<Option<String>, CallError> {
        let call_args = vec![Value::String(path.to_owned())];
        let reply = loader.call("flash.getGameObjectS", call_args)?;
        Ok(decode("flash.getGameObjectS", reply)?)
    }

    pub(crate) fn hide_conn_mc(loader: &impl Loader) -> Result<(), CallError> {
        let call_args = vec![];
        let reply = loader.call("flash.hideConnMc", call_args)?;
        Ok(decode("flash.hideConnMc", reply)?)
    }

    pub(crate) fn is_conn_mc_back_button_visible(loader: &impl Loader) -> Result<bool, CallError> {
        let call_args = vec![];
        let reply = loader.call("flash.isConnMcBackButtonVisible", call_args)?;
        Ok(decode("flash.isConnMcBackButtonVisible", reply)?)
    }

    pub(crate) fn is_null(loader: &impl Loader, path: &str) -> Result<bool, CallError> {
        let call_args = vec![Value::String(path.to_owned())];
        let reply = loader.call("flash.isNull", call_args)?;
        Ok(decode("flash.isNull", reply)?)
    }

    pub(crate) fn is_text_field_focused(loader: &impl Loader) -> Result<bool, CallError> {
        let call_args = vec![];
        let reply = loader.call("flash.isTextFieldFocused", call_args)?;
        Ok(decode("flash.isTextFieldFocused", reply)?)
    }

    pub(crate) fn select_array_objects(
        loader: &impl Loader,
        path: &str,
        selector: &str,
    ) -> Result<Option<String>, CallError> {
        let call_args = vec![
            Value::String(path.to_owned()),
            Value::String(selector.to_owned()),
        ];
        let reply = loader.call("flash.selectArrayObjects", call_args)?;
        Ok(decode("flash.selectArrayObjects", reply)?)
    }

    pub(crate) fn send_client_packet(
        loader: &impl Loader,
        packet: &str,
        r#type: &str,
    ) -> Result<(), CallError> {
        let call_args = vec![
            Value::String(packet.to_owned()),
            Value::String(r#type.to_owned()),
        ];
        let reply = loader.call("flash.sendClientPacket", call_args)?;
        Ok(decode("flash.sendClientPacket", reply)?)
    }

    pub(crate) fn set_array_object(
        loader: &impl Loader,
        path: &str,
        index: i32,
        value: Value,
    ) -> Result<(), CallError> {
        let call_args = vec![
            Value::String(path.to_owned()),
            Value::Number(f64::from(index)),
            value,
        ];
        let reply = loader.call("flash.setArrayObject", call_args)?;
        Ok(decode("flash.setArrayObject", reply)?)
    }

    pub(crate) fn set_game_object(
        loader: &impl Loader,
        path: &str,
        value: Value,
    ) -> Result<(), CallError> {
        let call_args = vec![Value::String(path.to_owned()), value];
        let reply = loader.call("flash.setGameObject", call_args)?;
        Ok(decode("flash.setGameObject", reply)?)
    }

    pub(crate) fn set_game_object_key(
        loader: &impl Loader,
        path: &str,
        key: &str,
        value: Value,
    ) -> Result<(), CallError> {
        let call_args = vec![
            Value::String(path.to_owned()),
            Value::String(key.to_owned()),
            value,
        ];
        let reply = loader.call("flash.setGameObjectKey", call_args)?;
        Ok(decode("flash.setGameObjectKey", reply)?)
    }

    pub(crate) fn set_server_packet_lines(
        loader: &impl Loader,
        enabled: bool,
    ) -> Result<(), CallError> {
        let call_args = vec![Value::Bool(enabled)];
        let reply = loader.call("flash.setServerPacketLines", call_args)?;
        Ok(decode("flash.setServerPacketLines", reply)?)
    }
}

pub(crate) mod house {
    use crate::bridge::{CallError, Loader, Value, decode};

    pub(crate) fn get_item(loader: &impl Loader, selector: Value) -> Result<Value, CallError> {
        let call_args = vec![selector];
        let reply = loader.call("house.getItem", call_args)?;
        Ok(decode("house.getItem", reply)?)
    }

    pub(crate) fn get_items(loader: &impl Loader) -> Result<Value, CallError> {
        let call_args = vec![];
        let reply = loader.call("house.getItems", call_args)?;
        Ok(decode("house.getItems", reply)?)
    }

    pub(crate) fn get_slots(loader: &impl Loader) -> Result<i32, CallError> {
        let call_args = vec![];
        let reply = loader.call("house.getSlots", call_args)?;
        Ok(decode("house.getSlots", reply)?)
    }

    pub(crate) fn get_used_slots(loader: &impl Loader) -> Result<i32, CallError> {
        let call_args = vec![];
        let reply = loader.call("house.getUsedSlots", call_args)?;
        Ok(decode("house.getUsedSlots", reply)?)
    }
}

pub(crate) mod inventory {
    use crate::bridge::{CallError, Loader, Value, decode};

    pub(crate) fn equip(loader: &impl Loader, selector: Value) -> Result<bool, CallError> {
        let call_args = vec![selector];
        let reply = loader.call("inventory.equip", call_args)?;
        Ok(decode("inventory.equip", reply)?)
    }

    pub(crate) fn get_boost_candidates(loader: &impl Loader) -> Result<Value, CallError> {
        let call_args = vec![];
        let reply = loader.call("inventory.getBoostCandidates", call_args)?;
        Ok(decode("inventory.getBoostCandidates", reply)?)
    }

    pub(crate) fn get_item(loader: &impl Loader, selector: Value) -> Result<Value, CallError> {
        let call_args = vec![selector];
        let reply = loader.call("inventory.getItem", call_args)?;
        Ok(decode("inventory.getItem", reply)?)
    }

    pub(crate) fn get_items(loader: &impl Loader) -> Result<Value, CallError> {
        let call_args = vec![];
        let reply = loader.call("inventory.getItems", call_args)?;
        Ok(decode("inventory.getItems", reply)?)
    }

    pub(crate) fn get_quantity(
        loader: &impl Loader,
        selector: Value,
        temporary: bool,
    ) -> Result<i32, CallError> {
        let call_args = vec![selector, Value::Bool(temporary)];
        let reply = loader.call("inventory.getQuantity", call_args)?;
        Ok(decode("inventory.getQuantity", reply)?)
    }

    pub(crate) fn get_slots(loader: &impl Loader) -> Result<i32, CallError> {
        let call_args = vec![];
        let reply = loader.call("inventory.getSlots", call_args)?;
        Ok(decode("inventory.getSlots", reply)?)
    }

    pub(crate) fn get_used_slots(loader: &impl Loader, pool: &str) -> Result<i32, CallError> {
        let call_args = vec![Value::String(pool.to_owned())];
        let reply = loader.call("inventory.getUsedSlots", call_args)?;
        Ok(decode("inventory.getUsedSlots", reply)?)
    }

    pub(crate) fn is_equipped(loader: &impl Loader, selector: Value) -> Result<bool, CallError> {
        let call_args = vec![selector];
        let reply = loader.call("inventory.isEquipped", call_args)?;
        Ok(decode("inventory.isEquipped", reply)?)
    }

    pub(crate) fn unequip(loader: &impl Loader, selector: Value) -> Result<bool, CallError> {
        let call_args = vec![selector];
        let reply = loader.call("inventory.unequip", call_args)?;
        Ok(decode("inventory.unequip", reply)?)
    }

    pub(crate) fn r#use(loader: &impl Loader, selector: Value) -> Result<bool, CallError> {
        let call_args = vec![selector];
        let reply = loader.call("inventory.use", call_args)?;
        Ok(decode("inventory.use", reply)?)
    }

    pub(crate) fn wear(loader: &impl Loader, selector: Value) -> Result<bool, CallError> {
        let call_args = vec![selector];
        let reply = loader.call("inventory.wear", call_args)?;
        Ok(decode("inventory.wear", reply)?)
    }
}

pub(crate) mod items {
    use crate::bridge::{CallError, Loader, Value, decode};

    pub(crate) fn held(loader: &impl Loader, selector: Value) -> Result<Value, CallError> {
        let call_args = vec![selector];
        let reply = loader.call("items.held", call_args)?;
        Ok(decode("items.held", reply)?)
    }

    pub(crate) fn locate(
        loader: &impl Loader,
        selector: Value,
        for_farm: bool,
    ) -> Result<Value, CallError> {
        let call_args = vec![selector, Value::Bool(for_farm)];
        let reply = loader.call("items.locate", call_args)?;
        Ok(decode("items.locate", reply)?)
    }
}

pub(crate) mod outfits {
    use crate::bridge::{CallError, Loader, Value, decode};

    pub(crate) fn equip(
        loader: &impl Loader,
        name: &str,
        keep_colors: Option<bool>,
    ) -> Result<bool, CallError> {
        let call_args = vec![
            Value::String(name.to_owned()),
            Value::Bool(keep_colors.unwrap_or(false)),
        ];
        let reply = loader.call("outfits.equip", call_args)?;
        Ok(decode("outfits.equip", reply)?)
    }

    pub(crate) fn get(loader: &impl Loader, name: &str) -> Result<Value, CallError> {
        let call_args = vec![Value::String(name.to_owned())];
        let reply = loader.call("outfits.get", call_args)?;
        Ok(decode("outfits.get", reply)?)
    }

    pub(crate) fn get_all(loader: &impl Loader) -> Result<Value, CallError> {
        let call_args = vec![];
        let reply = loader.call("outfits.getAll", call_args)?;
        Ok(decode("outfits.getAll", reply)?)
    }

    pub(crate) fn wear(
        loader: &impl Loader,
        name: &str,
        keep_colors: Option<bool>,
    ) -> Result<bool, CallError> {
        let call_args = vec![
            Value::String(name.to_owned()),
            Value::Bool(keep_colors.unwrap_or(false)),
        ];
        let reply = loader.call("outfits.wear", call_args)?;
        Ok(decode("outfits.wear", reply)?)
    }
}

pub(crate) mod player {
    use crate::bridge::{CallError, Loader, Value, decode};

    pub(crate) fn get_acs(loader: &impl Loader) -> Result<i32, CallError> {
        let call_args = vec![];
        let reply = loader.call("player.getAcs", call_args)?;
        Ok(decode("player.getAcs", reply)?)
    }

    pub(crate) fn get_auras(loader: &impl Loader) -> Result<Value, CallError> {
        let call_args = vec![];
        let reply = loader.call("player.getAuras", call_args)?;
        Ok(decode("player.getAuras", reply)?)
    }

    pub(crate) fn get_cell(loader: &impl Loader) -> Result<Option<String>, CallError> {
        let call_args = vec![];
        let reply = loader.call("player.getCell", call_args)?;
        Ok(decode("player.getCell", reply)?)
    }

    pub(crate) fn get_char_id(loader: &impl Loader) -> Result<i32, CallError> {
        let call_args = vec![];
        let reply = loader.call("player.getCharId", call_args)?;
        Ok(decode("player.getCharId", reply)?)
    }

    pub(crate) fn get_class_name(loader: &impl Loader) -> Result<Option<String>, CallError> {
        let call_args = vec![];
        let reply = loader.call("player.getClassName", call_args)?;
        Ok(decode("player.getClassName", reply)?)
    }

    pub(crate) fn get_data(loader: &impl Loader) -> Result<Value, CallError> {
        let call_args = vec![];
        let reply = loader.call("player.getData", call_args)?;
        Ok(decode("player.getData", reply)?)
    }

    pub(crate) fn get_faction(loader: &impl Loader, query: Value) -> Result<Value, CallError> {
        let call_args = vec![query];
        let reply = loader.call("player.getFaction", call_args)?;
        Ok(decode("player.getFaction", reply)?)
    }

    pub(crate) fn get_faction_rank(loader: &impl Loader, query: Value) -> Result<i32, CallError> {
        let call_args = vec![query];
        let reply = loader.call("player.getFactionRank", call_args)?;
        Ok(decode("player.getFactionRank", reply)?)
    }

    pub(crate) fn get_faction_rep(loader: &impl Loader, query: Value) -> Result<i32, CallError> {
        let call_args = vec![query];
        let reply = loader.call("player.getFactionRep", call_args)?;
        Ok(decode("player.getFactionRep", reply)?)
    }

    pub(crate) fn get_factions(loader: &impl Loader) -> Result<Value, CallError> {
        let call_args = vec![];
        let reply = loader.call("player.getFactions", call_args)?;
        Ok(decode("player.getFactions", reply)?)
    }

    pub(crate) fn get_gender(loader: &impl Loader) -> Result<Option<String>, CallError> {
        let call_args = vec![];
        let reply = loader.call("player.getGender", call_args)?;
        Ok(decode("player.getGender", reply)?)
    }

    pub(crate) fn get_gold(loader: &impl Loader) -> Result<i32, CallError> {
        let call_args = vec![];
        let reply = loader.call("player.getGold", call_args)?;
        Ok(decode("player.getGold", reply)?)
    }

    pub(crate) fn get_hp(loader: &impl Loader) -> Result<i32, CallError> {
        let call_args = vec![];
        let reply = loader.call("player.getHp", call_args)?;
        Ok(decode("player.getHp", reply)?)
    }

    pub(crate) fn get_level(loader: &impl Loader) -> Result<i32, CallError> {
        let call_args = vec![];
        let reply = loader.call("player.getLevel", call_args)?;
        Ok(decode("player.getLevel", reply)?)
    }

    pub(crate) fn get_map(loader: &impl Loader) -> Result<Option<String>, CallError> {
        let call_args = vec![];
        let reply = loader.call("player.getMap", call_args)?;
        Ok(decode("player.getMap", reply)?)
    }

    pub(crate) fn get_max_hp(loader: &impl Loader) -> Result<i32, CallError> {
        let call_args = vec![];
        let reply = loader.call("player.getMaxHp", call_args)?;
        Ok(decode("player.getMaxHp", reply)?)
    }

    pub(crate) fn get_max_mp(loader: &impl Loader) -> Result<i32, CallError> {
        let call_args = vec![];
        let reply = loader.call("player.getMaxMp", call_args)?;
        Ok(decode("player.getMaxMp", reply)?)
    }

    pub(crate) fn get_mp(loader: &impl Loader) -> Result<i32, CallError> {
        let call_args = vec![];
        let reply = loader.call("player.getMp", call_args)?;
        Ok(decode("player.getMp", reply)?)
    }

    pub(crate) fn get_pad(loader: &impl Loader) -> Result<Option<String>, CallError> {
        let call_args = vec![];
        let reply = loader.call("player.getPad", call_args)?;
        Ok(decode("player.getPad", reply)?)
    }

    pub(crate) fn get_position(loader: &impl Loader) -> Result<Value, CallError> {
        let call_args = vec![];
        let reply = loader.call("player.getPosition", call_args)?;
        Ok(decode("player.getPosition", reply)?)
    }

    pub(crate) fn get_readiness(loader: &impl Loader) -> Result<i32, CallError> {
        let call_args = vec![];
        let reply = loader.call("player.getReadiness", call_args)?;
        Ok(decode("player.getReadiness", reply)?)
    }

    pub(crate) fn get_state(loader: &impl Loader) -> Result<i32, CallError> {
        let call_args = vec![];
        let reply = loader.call("player.getState", call_args)?;
        Ok(decode("player.getState", reply)?)
    }

    pub(crate) fn get_user_id(loader: &impl Loader) -> Result<i32, CallError> {
        let call_args = vec![];
        let reply = loader.call("player.getUserId", call_args)?;
        Ok(decode("player.getUserId", reply)?)
    }

    pub(crate) fn go_to_player(loader: &impl Loader, name: &str) -> Result<(), CallError> {
        let call_args = vec![Value::String(name.to_owned())];
        let reply = loader.call("player.goToPlayer", call_args)?;
        Ok(decode("player.goToPlayer", reply)?)
    }

    pub(crate) fn has_active_boost(
        loader: &impl Loader,
        boost_type: &str,
    ) -> Result<bool, CallError> {
        let call_args = vec![Value::String(boost_type.to_owned())];
        let reply = loader.call("player.hasActiveBoost", call_args)?;
        Ok(decode("player.hasActiveBoost", reply)?)
    }

    pub(crate) fn has_avatar(loader: &impl Loader) -> Result<bool, CallError> {
        let call_args = vec![];
        let reply = loader.call("player.hasAvatar", call_args)?;
        Ok(decode("player.hasAvatar", reply)?)
    }

    pub(crate) fn is_afk(loader: &impl Loader) -> Result<bool, CallError> {
        let call_args = vec![];
        let reply = loader.call("player.isAfk", call_args)?;
        Ok(decode("player.isAfk", reply)?)
    }

    pub(crate) fn is_in_game_at(
        loader: &impl Loader,
        cell: Option<&str>,
    ) -> Result<bool, CallError> {
        let call_args = vec![cell.map_or(Value::Null, |value| Value::String(value.to_owned()))];
        let reply = loader.call("player.isInGameAt", call_args)?;
        Ok(decode("player.isInGameAt", reply)?)
    }

    pub(crate) fn is_member(loader: &impl Loader) -> Result<bool, CallError> {
        let call_args = vec![];
        let reply = loader.call("player.isMember", call_args)?;
        Ok(decode("player.isMember", reply)?)
    }

    pub(crate) fn join_map(
        loader: &impl Loader,
        map: &str,
        cell: Option<&str>,
        pad: Option<&str>,
    ) -> Result<(), CallError> {
        let call_args = vec![
            Value::String(map.to_owned()),
            Value::String(cell.unwrap_or("Enter").to_owned()),
            Value::String(pad.unwrap_or("Spawn").to_owned()),
        ];
        let reply = loader.call("player.joinMap", call_args)?;
        Ok(decode("player.joinMap", reply)?)
    }

    pub(crate) fn jump(
        loader: &impl Loader,
        cell: &str,
        pad: Option<&str>,
    ) -> Result<(), CallError> {
        let call_args = vec![
            Value::String(cell.to_owned()),
            Value::String(pad.unwrap_or("Spawn").to_owned()),
        ];
        let reply = loader.call("player.jump", call_args)?;
        Ok(decode("player.jump", reply)?)
    }

    pub(crate) fn rest(loader: &impl Loader) -> Result<(), CallError> {
        let call_args = vec![];
        let reply = loader.call("player.rest", call_args)?;
        Ok(decode("player.rest", reply)?)
    }

    pub(crate) fn walk_to(
        loader: &impl Loader,
        x: i32,
        y: i32,
        walk_speed: Option<f64>,
    ) -> Result<bool, CallError> {
        let call_args = vec![
            Value::Number(f64::from(x)),
            Value::Number(f64::from(y)),
            Value::Number(walk_speed.unwrap_or(f64::NAN)),
        ];
        let reply = loader.call("player.walkTo", call_args)?;
        Ok(decode("player.walkTo", reply)?)
    }
}

pub(crate) mod players {
    use crate::bridge::{CallError, Loader, Value, decode};

    pub(crate) fn get(loader: &impl Loader, username: &str) -> Result<Value, CallError> {
        let call_args = vec![Value::String(username.to_owned())];
        let reply = loader.call("players.get", call_args)?;
        Ok(decode("players.get", reply)?)
    }

    pub(crate) fn get_all(loader: &impl Loader) -> Result<Value, CallError> {
        let call_args = vec![];
        let reply = loader.call("players.getAll", call_args)?;
        Ok(decode("players.getAll", reply)?)
    }
}

pub(crate) mod quests {
    use crate::bridge::{CallError, Loader, Value, decode};

    pub(crate) fn abandon(loader: &impl Loader, quest_id: i32) -> Result<bool, CallError> {
        let call_args = vec![Value::Number(f64::from(quest_id))];
        let reply = loader.call("quests.abandon", call_args)?;
        Ok(decode("quests.abandon", reply)?)
    }

    pub(crate) fn accept(loader: &impl Loader, quest_id: i32) -> Result<bool, CallError> {
        let call_args = vec![Value::Number(f64::from(quest_id))];
        let reply = loader.call("quests.accept", call_args)?;
        Ok(decode("quests.accept", reply)?)
    }

    pub(crate) fn can_complete(loader: &impl Loader, quest_id: i32) -> Result<bool, CallError> {
        let call_args = vec![Value::Number(f64::from(quest_id))];
        let reply = loader.call("quests.canComplete", call_args)?;
        Ok(decode("quests.canComplete", reply)?)
    }

    pub(crate) fn complete(
        loader: &impl Loader,
        quest_id: i32,
        turn_ins: i32,
        reward_item_id: i32,
    ) -> Result<bool, CallError> {
        let call_args = vec![
            Value::Number(f64::from(quest_id)),
            Value::Number(f64::from(turn_ins)),
            Value::Number(f64::from(reward_item_id)),
        ];
        let reply = loader.call("quests.complete", call_args)?;
        Ok(decode("quests.complete", reply)?)
    }

    pub(crate) fn complete_max(
        loader: &impl Loader,
        quest_id: i32,
        reward_item_id: i32,
    ) -> Result<Option<String>, CallError> {
        let call_args = vec![
            Value::Number(f64::from(quest_id)),
            Value::Number(f64::from(reward_item_id)),
        ];
        let reply = loader.call("quests.completeMax", call_args)?;
        Ok(decode("quests.completeMax", reply)?)
    }

    pub(crate) fn fake_complete(loader: &impl Loader, quest_id: i32) -> Result<bool, CallError> {
        let call_args = vec![Value::Number(f64::from(quest_id))];
        let reply = loader.call("quests.fakeComplete", call_args)?;
        Ok(decode("quests.fakeComplete", reply)?)
    }

    pub(crate) fn get(loader: &impl Loader, quest_id: i32) -> Result<Value, CallError> {
        let call_args = vec![Value::Number(f64::from(quest_id))];
        let reply = loader.call("quests.get", call_args)?;
        Ok(decode("quests.get", reply)?)
    }

    pub(crate) fn get_accepted(loader: &impl Loader) -> Result<Value, CallError> {
        let call_args = vec![];
        let reply = loader.call("quests.getAccepted", call_args)?;
        Ok(decode("quests.getAccepted", reply)?)
    }

    pub(crate) fn get_drop_items(
        loader: &impl Loader,
        quest_ids: Value,
        include_rewards: bool,
        include_requirements: bool,
    ) -> Result<Value, CallError> {
        let call_args = vec![
            quest_ids,
            Value::Bool(include_rewards),
            Value::Bool(include_requirements),
        ];
        let reply = loader.call("quests.getDropItems", call_args)?;
        Ok(decode("quests.getDropItems", reply)?)
    }

    pub(crate) fn get_eligibility(
        loader: &impl Loader,
        quest_ids: Value,
    ) -> Result<Value, CallError> {
        let call_args = vec![quest_ids];
        let reply = loader.call("quests.getEligibility", call_args)?;
        Ok(decode("quests.getEligibility", reply)?)
    }

    pub(crate) fn get_history(loader: &impl Loader, quest_id: i32) -> Result<Value, CallError> {
        let call_args = vec![Value::Number(f64::from(quest_id))];
        let reply = loader.call("quests.getHistory", call_args)?;
        Ok(decode("quests.getHistory", reply)?)
    }

    pub(crate) fn get_loaded(loader: &impl Loader) -> Result<Value, CallError> {
        let call_args = vec![];
        let reply = loader.call("quests.getLoaded", call_args)?;
        Ok(decode("quests.getLoaded", reply)?)
    }

    pub(crate) fn get_max_turn_ins(loader: &impl Loader, quest_id: i32) -> Result<i32, CallError> {
        let call_args = vec![Value::Number(f64::from(quest_id))];
        let reply = loader.call("quests.getMaxTurnIns", call_args)?;
        Ok(decode("quests.getMaxTurnIns", reply)?)
    }

    pub(crate) fn get_presence(loader: &impl Loader, quest_ids: Value) -> Result<Value, CallError> {
        let call_args = vec![quest_ids];
        let reply = loader.call("quests.getPresence", call_args)?;
        Ok(decode("quests.getPresence", reply)?)
    }

    pub(crate) fn is_available(loader: &impl Loader, quest_id: i32) -> Result<bool, CallError> {
        let call_args = vec![Value::Number(f64::from(quest_id))];
        let reply = loader.call("quests.isAvailable", call_args)?;
        Ok(decode("quests.isAvailable", reply)?)
    }

    pub(crate) fn is_in_progress(loader: &impl Loader, quest_id: i32) -> Result<bool, CallError> {
        let call_args = vec![Value::Number(f64::from(quest_id))];
        let reply = loader.call("quests.isInProgress", call_args)?;
        Ok(decode("quests.isInProgress", reply)?)
    }

    pub(crate) fn load(
        loader: &impl Loader,
        quest_ids: &str,
        silent: bool,
    ) -> Result<Option<String>, CallError> {
        let call_args = vec![Value::String(quest_ids.to_owned()), Value::Bool(silent)];
        let reply = loader.call("quests.load", call_args)?;
        Ok(decode("quests.load", reply)?)
    }
}

pub(crate) mod settings {
    use crate::bridge::{CallError, Loader, Value, decode};

    pub(crate) fn enemy_magnet(loader: &impl Loader) -> Result<(), CallError> {
        let call_args = vec![];
        let reply = loader.call("settings.enemyMagnet", call_args)?;
        Ok(decode("settings.enemyMagnet", reply)?)
    }

    pub(crate) fn provoke_cell(loader: &impl Loader) -> Result<(), CallError> {
        let call_args = vec![];
        let reply = loader.call("settings.provokeCell", call_args)?;
        Ok(decode("settings.provokeCell", reply)?)
    }

    pub(crate) fn reset_custom_guild(loader: &impl Loader) -> Result<(), CallError> {
        let call_args = vec![];
        let reply = loader.call("settings.resetCustomGuild", call_args)?;
        Ok(decode("settings.resetCustomGuild", reply)?)
    }

    pub(crate) fn reset_custom_name(loader: &impl Loader) -> Result<(), CallError> {
        let call_args = vec![];
        let reply = loader.call("settings.resetCustomName", call_args)?;
        Ok(decode("settings.resetCustomName", reply)?)
    }

    pub(crate) fn set_ads_visible(loader: &impl Loader, visible: bool) -> Result<(), CallError> {
        let call_args = vec![Value::Bool(visible)];
        let reply = loader.call("settings.setAdsVisible", call_args)?;
        Ok(decode("settings.setAdsVisible", reply)?)
    }

    pub(crate) fn set_animations_enabled(
        loader: &impl Loader,
        enabled: bool,
    ) -> Result<(), CallError> {
        let call_args = vec![Value::Bool(enabled)];
        let reply = loader.call("settings.setAnimationsEnabled", call_args)?;
        Ok(decode("settings.setAnimationsEnabled", reply)?)
    }

    pub(crate) fn set_aura_huds_active(
        loader: &impl Loader,
        active: bool,
    ) -> Result<(), CallError> {
        let call_args = vec![Value::Bool(active)];
        let reply = loader.call("settings.setAuraHudsActive", call_args)?;
        Ok(decode("settings.setAuraHudsActive", reply)?)
    }

    pub(crate) fn set_collisions_enabled(
        loader: &impl Loader,
        enabled: bool,
    ) -> Result<(), CallError> {
        let call_args = vec![Value::Bool(enabled)];
        let reply = loader.call("settings.setCollisionsEnabled", call_args)?;
        Ok(decode("settings.setCollisionsEnabled", reply)?)
    }

    pub(crate) fn set_custom_guild(loader: &impl Loader, name: &str) -> Result<(), CallError> {
        let call_args = vec![Value::String(name.to_owned())];
        let reply = loader.call("settings.setCustomGuild", call_args)?;
        Ok(decode("settings.setCustomGuild", reply)?)
    }

    pub(crate) fn set_custom_name(loader: &impl Loader, name: &str) -> Result<(), CallError> {
        let call_args = vec![Value::String(name.to_owned())];
        let reply = loader.call("settings.setCustomName", call_args)?;
        Ok(decode("settings.setCustomName", reply)?)
    }

    pub(crate) fn set_frame_rate(loader: &impl Loader, fps: i32) -> Result<(), CallError> {
        let call_args = vec![Value::Number(f64::from(fps))];
        let reply = loader.call("settings.setFrameRate", call_args)?;
        Ok(decode("settings.setFrameRate", reply)?)
    }

    pub(crate) fn set_infinite_range(loader: &impl Loader, enabled: bool) -> Result<(), CallError> {
        let call_args = vec![Value::Bool(enabled)];
        let reply = loader.call("settings.setInfiniteRange", call_args)?;
        Ok(decode("settings.setInfiniteRange", reply)?)
    }

    pub(crate) fn set_other_players_visible(
        loader: &impl Loader,
        visible: bool,
    ) -> Result<(), CallError> {
        let call_args = vec![Value::Bool(visible)];
        let reply = loader.call("settings.setOtherPlayersVisible", call_args)?;
        Ok(decode("settings.setOtherPlayersVisible", reply)?)
    }

    pub(crate) fn set_stage_frame_rate(loader: &impl Loader, fps: i32) -> Result<(), CallError> {
        let call_args = vec![Value::Number(f64::from(fps))];
        let reply = loader.call("settings.setStageFrameRate", call_args)?;
        Ok(decode("settings.setStageFrameRate", reply)?)
    }

    pub(crate) fn set_walk_speed(loader: &impl Loader, speed: i32) -> Result<(), CallError> {
        let call_args = vec![Value::Number(f64::from(speed))];
        let reply = loader.call("settings.setWalkSpeed", call_args)?;
        Ok(decode("settings.setWalkSpeed", reply)?)
    }

    pub(crate) fn set_world_visible(loader: &impl Loader, visible: bool) -> Result<(), CallError> {
        let call_args = vec![Value::Bool(visible)];
        let reply = loader.call("settings.setWorldVisible", call_args)?;
        Ok(decode("settings.setWorldVisible", reply)?)
    }

    pub(crate) fn skip_cutscenes(loader: &impl Loader) -> Result<(), CallError> {
        let call_args = vec![];
        let reply = loader.call("settings.skipCutscenes", call_args)?;
        Ok(decode("settings.skipCutscenes", reply)?)
    }
}

pub(crate) mod shops {
    use crate::bridge::{CallError, Loader, Value, decode};

    pub(crate) fn buy(
        loader: &impl Loader,
        selector: Value,
        quantity: Option<i32>,
    ) -> Result<bool, CallError> {
        let call_args = vec![selector, Value::Number(f64::from(quantity.unwrap_or(1)))];
        let reply = loader.call("shops.buy", call_args)?;
        Ok(decode("shops.buy", reply)?)
    }

    pub(crate) fn can_buy_item(
        loader: &impl Loader,
        selector: Value,
        quantity: Option<i32>,
    ) -> Result<bool, CallError> {
        let call_args = vec![selector, Value::Number(f64::from(quantity.unwrap_or(1)))];
        let reply = loader.call("shops.canBuyItem", call_args)?;
        Ok(decode("shops.canBuyItem", reply)?)
    }

    pub(crate) fn can_enhance(loader: &impl Loader, selector: Value) -> Result<bool, CallError> {
        let call_args = vec![selector];
        let reply = loader.call("shops.canEnhance", call_args)?;
        Ok(decode("shops.canEnhance", reply)?)
    }

    pub(crate) fn close(loader: &impl Loader, shop_id: Option<i32>) -> Result<bool, CallError> {
        let call_args = vec![Value::Number(f64::from(shop_id.unwrap_or(0)))];
        let reply = loader.call("shops.close", call_args)?;
        Ok(decode("shops.close", reply)?)
    }

    pub(crate) fn enhance(
        loader: &impl Loader,
        selector: Value,
        item_id: i32,
    ) -> Result<bool, CallError> {
        let call_args = vec![selector, Value::Number(f64::from(item_id))];
        let reply = loader.call("shops.enhance", call_args)?;
        Ok(decode("shops.enhance", reply)?)
    }

    pub(crate) fn get_item(loader: &impl Loader, selector: Value) -> Result<Value, CallError> {
        let call_args = vec![selector];
        let reply = loader.call("shops.getItem", call_args)?;
        Ok(decode("shops.getItem", reply)?)
    }

    pub(crate) fn get_max_buy_quantity(
        loader: &impl Loader,
        selector: Value,
    ) -> Result<i32, CallError> {
        let call_args = vec![selector];
        let reply = loader.call("shops.getMaxBuyQuantity", call_args)?;
        Ok(decode("shops.getMaxBuyQuantity", reply)?)
    }

    pub(crate) fn get_shop(loader: &impl Loader) -> Result<Value, CallError> {
        let call_args = vec![];
        let reply = loader.call("shops.getShop", call_args)?;
        Ok(decode("shops.getShop", reply)?)
    }

    pub(crate) fn is_open(loader: &impl Loader, shop_id: Option<i32>) -> Result<bool, CallError> {
        let call_args = vec![Value::Number(f64::from(shop_id.unwrap_or(0)))];
        let reply = loader.call("shops.isOpen", call_args)?;
        Ok(decode("shops.isOpen", reply)?)
    }

    pub(crate) fn load(loader: &impl Loader, shop_id: i32) -> Result<(), CallError> {
        let call_args = vec![Value::Number(f64::from(shop_id))];
        let reply = loader.call("shops.load", call_args)?;
        Ok(decode("shops.load", reply)?)
    }

    pub(crate) fn load_hair_shop(loader: &impl Loader, shop_id: i32) -> Result<(), CallError> {
        let call_args = vec![Value::Number(f64::from(shop_id))];
        let reply = loader.call("shops.loadHairShop", call_args)?;
        Ok(decode("shops.loadHairShop", reply)?)
    }

    pub(crate) fn open_armor_customizer(loader: &impl Loader) -> Result<(), CallError> {
        let call_args = vec![];
        let reply = loader.call("shops.openArmorCustomizer", call_args)?;
        Ok(decode("shops.openArmorCustomizer", reply)?)
    }

    pub(crate) fn sell(
        loader: &impl Loader,
        selector: Value,
        quantity: Option<i32>,
    ) -> Result<bool, CallError> {
        let call_args = vec![selector, Value::Number(f64::from(quantity.unwrap_or(-1)))];
        let reply = loader.call("shops.sell", call_args)?;
        Ok(decode("shops.sell", reply)?)
    }
}

pub(crate) mod skua {
    use crate::bridge::{CallError, Loader, Value, decode};

    pub(crate) fn attack_monster_id(
        loader: &impl Loader,
        id: i32,
    ) -> Result<Option<String>, CallError> {
        let call_args = vec![Value::Number(f64::from(id))];
        let reply = loader.call("skua.attackMonsterID", call_args)?;
        Ok(decode("skua.attackMonsterID", reply)?)
    }

    pub(crate) fn attack_monster_name(
        loader: &impl Loader,
        name: &str,
    ) -> Result<Option<String>, CallError> {
        let call_args = vec![Value::String(name.to_owned())];
        let reply = loader.call("skua.attackMonsterName", call_args)?;
        Ok(decode("skua.attackMonsterName", reply)?)
    }

    pub(crate) fn attack_player(
        loader: &impl Loader,
        name: &str,
    ) -> Result<Option<String>, CallError> {
        let call_args = vec![Value::String(name.to_owned())];
        let reply = loader.call("skua.attackPlayer", call_args)?;
        Ok(decode("skua.attackPlayer", reply)?)
    }

    pub(crate) fn available_monsters(loader: &impl Loader) -> Result<Option<String>, CallError> {
        let call_args = vec![];
        let reply = loader.call("skua.availableMonsters", call_args)?;
        Ok(decode("skua.availableMonsters", reply)?)
    }

    pub(crate) fn buy_item_by_id(
        loader: &impl Loader,
        id: i32,
        shop_item_id: i32,
        quantity: Option<i32>,
    ) -> Result<(), CallError> {
        let call_args = vec![
            Value::Number(f64::from(id)),
            Value::Number(f64::from(shop_item_id)),
            Value::Number(f64::from(quantity.unwrap_or(-1))),
        ];
        let reply = loader.call("skua.buyItemByID", call_args)?;
        Ok(decode("skua.buyItemByID", reply)?)
    }

    pub(crate) fn buy_item_by_name(
        loader: &impl Loader,
        name: &str,
        quantity: Option<i32>,
    ) -> Result<(), CallError> {
        let call_args = vec![
            Value::String(name.to_owned()),
            Value::Number(f64::from(quantity.unwrap_or(-1))),
        ];
        let reply = loader.call("skua.buyItemByName", call_args)?;
        Ok(decode("skua.buyItemByName", reply)?)
    }

    pub(crate) fn can_use_skill(
        loader: &impl Loader,
        index: i32,
        ignore_target: Option<bool>,
    ) -> Result<Option<String>, CallError> {
        let call_args = vec![
            Value::Number(f64::from(index)),
            Value::Bool(ignore_target.unwrap_or(false)),
        ];
        let reply = loader.call("skua.canUseSkill", call_args)?;
        Ok(decode("skua.canUseSkill", reply)?)
    }

    pub(crate) fn click_server(
        loader: &impl Loader,
        server_name: &str,
    ) -> Result<Option<String>, CallError> {
        let call_args = vec![Value::String(server_name.to_owned())];
        let reply = loader.call("skua.clickServer", call_args)?;
        Ok(decode("skua.clickServer", reply)?)
    }

    pub(crate) fn connect_to_server(
        loader: &impl Loader,
        server: &str,
    ) -> Result<Option<String>, CallError> {
        let call_args = vec![Value::String(server.to_owned())];
        let reply = loader.call("skua.connectToServer", call_args)?;
        Ok(decode("skua.connectToServer", reply)?)
    }

    pub(crate) fn disable_death_ad(loader: &impl Loader, enable: bool) -> Result<(), CallError> {
        let call_args = vec![Value::Bool(enable)];
        let reply = loader.call("skua.disableDeathAd", call_args)?;
        Ok(decode("skua.disableDeathAd", reply)?)
    }

    pub(crate) fn disable_fx(loader: &impl Loader, enabled: bool) -> Result<(), CallError> {
        let call_args = vec![Value::Bool(enabled)];
        let reply = loader.call("skua.disableFX", call_args)?;
        Ok(decode("skua.disableFX", reply)?)
    }

    pub(crate) fn find_items_by_id(
        loader: &impl Loader,
        path: &str,
        item_id: i32,
        counts_only: Option<bool>,
    ) -> Result<Option<String>, CallError> {
        let call_args = vec![
            Value::String(path.to_owned()),
            Value::Number(f64::from(item_id)),
            Value::Bool(counts_only.unwrap_or(false)),
        ];
        let reply = loader.call("skua.findItemsById", call_args)?;
        Ok(decode("skua.findItemsById", reply)?)
    }

    pub(crate) fn find_items_by_name(
        loader: &impl Loader,
        path: &str,
        name: &str,
        counts_only: Option<bool>,
    ) -> Result<Option<String>, CallError> {
        let call_args = vec![
            Value::String(path.to_owned()),
            Value::String(name.to_owned()),
            Value::Bool(counts_only.unwrap_or(false)),
        ];
        let reply = loader.call("skua.findItemsByName", call_args)?;
        Ok(decode("skua.findItemsByName", reply)?)
    }

    pub(crate) fn gender(loader: &impl Loader) -> Result<Option<String>, CallError> {
        let call_args = vec![];
        let reply = loader.call("skua.gender", call_args)?;
        Ok(decode("skua.gender", reply)?)
    }

    pub(crate) fn get_aura_rule_stacks(
        loader: &impl Loader,
        subject: &str,
        aura_name: &str,
    ) -> Result<Option<String>, CallError> {
        let call_args = vec![
            Value::String(subject.to_owned()),
            Value::String(aura_name.to_owned()),
        ];
        let reply = loader.call("skua.GetAuraRuleStacks", call_args)?;
        Ok(decode("skua.GetAuraRuleStacks", reply)?)
    }

    pub(crate) fn get_aura_snapshots(
        loader: &impl Loader,
        subject: &str,
    ) -> Result<Option<String>, CallError> {
        let call_args = vec![Value::String(subject.to_owned())];
        let reply = loader.call("skua.GetAuraSnapshots", call_args)?;
        Ok(decode("skua.GetAuraSnapshots", reply)?)
    }

    pub(crate) fn get_auras_value(
        loader: &impl Loader,
        subject: &str,
        aura_name: &str,
    ) -> Result<f64, CallError> {
        let call_args = vec![
            Value::String(subject.to_owned()),
            Value::String(aura_name.to_owned()),
        ];
        let reply = loader.call("skua.GetAurasValue", call_args)?;
        Ok(decode("skua.GetAurasValue", reply)?)
    }

    pub(crate) fn get_avatar(loader: &impl Loader, id: i32) -> Result<Option<String>, CallError> {
        let call_args = vec![Value::Number(f64::from(id))];
        let reply = loader.call("skua.getAvatar", call_args)?;
        Ok(decode("skua.getAvatar", reply)?)
    }

    pub(crate) fn get_loadouts(loader: &impl Loader) -> Result<Option<String>, CallError> {
        let call_args = vec![];
        let reply = loader.call("skua.getLoadouts", call_args)?;
        Ok(decode("skua.getLoadouts", reply)?)
    }

    pub(crate) fn get_monster_aura_by_id(
        loader: &impl Loader,
        mon_id: i32,
    ) -> Result<Option<String>, CallError> {
        let call_args = vec![Value::Number(f64::from(mon_id))];
        let reply = loader.call("skua.GetMonsterAuraByID", call_args)?;
        Ok(decode("skua.GetMonsterAuraByID", reply)?)
    }

    pub(crate) fn get_monster_aura_by_name(
        loader: &impl Loader,
        monster_name: &str,
    ) -> Result<Option<String>, CallError> {
        let call_args = vec![Value::String(monster_name.to_owned())];
        let reply = loader.call("skua.GetMonsterAuraByName", call_args)?;
        Ok(decode("skua.GetMonsterAuraByName", reply)?)
    }

    pub(crate) fn get_monsters(
        loader: &impl Loader,
        here_only: Option<bool>,
    ) -> Result<Option<String>, CallError> {
        let call_args = vec![Value::Bool(here_only.unwrap_or(false))];
        let reply = loader.call("skua.getMonsters", call_args)?;
        Ok(decode("skua.getMonsters", reply)?)
    }

    pub(crate) fn get_player_aura(
        loader: &impl Loader,
        player_name: &str,
    ) -> Result<Option<String>, CallError> {
        let call_args = vec![Value::String(player_name.to_owned())];
        let reply = loader.call("skua.GetPlayerAura", call_args)?;
        Ok(decode("skua.GetPlayerAura", reply)?)
    }

    pub(crate) fn get_shop_item(loader: &impl Loader, name: &str) -> Result<Value, CallError> {
        let call_args = vec![Value::String(name.to_owned())];
        let reply = loader.call("skua.getShopItem", call_args)?;
        Ok(decode("skua.getShopItem", reply)?)
    }

    pub(crate) fn get_shop_item_by_id(
        loader: &impl Loader,
        item_id: i32,
        shop_item_id: i32,
    ) -> Result<Value, CallError> {
        let call_args = vec![
            Value::Number(f64::from(item_id)),
            Value::Number(f64::from(shop_item_id)),
        ];
        let reply = loader.call("skua.getShopItemByID", call_args)?;
        Ok(decode("skua.getShopItemByID", reply)?)
    }

    pub(crate) fn get_subject_auras(
        loader: &impl Loader,
        subject: &str,
    ) -> Result<Value, CallError> {
        let call_args = vec![Value::String(subject.to_owned())];
        let reply = loader.call("skua.getSubjectAuras", call_args)?;
        Ok(decode("skua.getSubjectAuras", reply)?)
    }

    pub(crate) fn get_target_monster(loader: &impl Loader) -> Result<Option<String>, CallError> {
        let call_args = vec![];
        let reply = loader.call("skua.getTargetMonster", call_args)?;
        Ok(decode("skua.getTargetMonster", reply)?)
    }

    pub(crate) fn get_unmet_purchase_requirements(
        loader: &impl Loader,
        item_id: i32,
        shop_item_id: i32,
        quantity: Option<i32>,
    ) -> Result<Option<String>, CallError> {
        let call_args = vec![
            Value::Number(f64::from(item_id)),
            Value::Number(f64::from(shop_item_id)),
            Value::Number(f64::from(quantity.unwrap_or(-1))),
        ];
        let reply = loader.call("skua.getUnmetPurchaseRequirements", call_args)?;
        Ok(decode("skua.getUnmetPurchaseRequirements", reply)?)
    }

    pub(crate) fn global_cooldown_remaining(
        loader: &impl Loader,
    ) -> Result<Option<String>, CallError> {
        let call_args = vec![];
        let reply = loader.call("skua.globalCooldownRemaining", call_args)?;
        Ok(decode("skua.globalCooldownRemaining", reply)?)
    }

    pub(crate) fn has_any_active_aura(
        loader: &impl Loader,
        subject: &str,
        aura_names: &str,
    ) -> Result<Option<String>, CallError> {
        let call_args = vec![
            Value::String(subject.to_owned()),
            Value::String(aura_names.to_owned()),
        ];
        let reply = loader.call("skua.HasAnyActiveAura", call_args)?;
        Ok(decode("skua.HasAnyActiveAura", reply)?)
    }

    pub(crate) fn has_inventory_categories(
        loader: &impl Loader,
    ) -> Result<Option<String>, CallError> {
        let call_args = vec![];
        let reply = loader.call("skua.hasInventoryCategories", call_args)?;
        Ok(decode("skua.hasInventoryCategories", reply)?)
    }

    pub(crate) fn has_target(loader: &impl Loader) -> Result<bool, CallError> {
        let call_args = vec![];
        let reply = loader.call("skua.hasTarget", call_args)?;
        Ok(decode("skua.hasTarget", reply)?)
    }

    pub(crate) fn hide_players(loader: &impl Loader, enabled: bool) -> Result<(), CallError> {
        let call_args = vec![Value::Bool(enabled)];
        let reply = loader.call("skua.hidePlayers", call_args)?;
        Ok(decode("skua.hidePlayers", reply)?)
    }

    pub(crate) fn infinite_range(loader: &impl Loader) -> Result<(), CallError> {
        let call_args = vec![];
        let reply = loader.call("skua.infiniteRange", call_args)?;
        Ok(decode("skua.infiniteRange", reply)?)
    }

    pub(crate) fn inventory_bag_used_slots(loader: &impl Loader) -> Result<i32, CallError> {
        let call_args = vec![];
        let reply = loader.call("skua.inventoryBagUsedSlots", call_args)?;
        Ok(decode("skua.inventoryBagUsedSlots", reply)?)
    }

    pub(crate) fn inventory_has_space_for(
        loader: &impl Loader,
        item_json: &str,
        quantity: Option<i32>,
        purchase: Option<bool>,
        outgoing_json: Option<&str>,
    ) -> Result<Option<String>, CallError> {
        let call_args = vec![
            Value::String(item_json.to_owned()),
            Value::Number(f64::from(quantity.unwrap_or(1))),
            Value::Bool(purchase.unwrap_or(false)),
            outgoing_json.map_or(Value::Null, |value| Value::String(value.to_owned())),
        ];
        let reply = loader.call("skua.inventoryHasSpaceFor", call_args)?;
        Ok(decode("skua.inventoryHasSpaceFor", reply)?)
    }

    pub(crate) fn inventory_misc_slots(loader: &impl Loader) -> Result<i32, CallError> {
        let call_args = vec![];
        let reply = loader.call("skua.inventoryMiscSlots", call_args)?;
        Ok(decode("skua.inventoryMiscSlots", reply)?)
    }

    pub(crate) fn inventory_misc_used_slots(loader: &impl Loader) -> Result<i32, CallError> {
        let call_args = vec![];
        let reply = loader.call("skua.inventoryMiscUsedSlots", call_args)?;
        Ok(decode("skua.inventoryMiscUsedSlots", reply)?)
    }

    pub(crate) fn inventory_pool(
        loader: &impl Loader,
        item_json: &str,
    ) -> Result<Option<String>, CallError> {
        let call_args = vec![Value::String(item_json.to_owned())];
        let reply = loader.call("skua.inventoryPool", call_args)?;
        Ok(decode("skua.inventoryPool", reply)?)
    }

    pub(crate) fn is_favorite_item(
        loader: &impl Loader,
        item_id: i32,
    ) -> Result<Option<String>, CallError> {
        let call_args = vec![Value::Number(f64::from(item_id))];
        let reply = loader.call("skua.isFavoriteItem", call_args)?;
        Ok(decode("skua.isFavoriteItem", reply)?)
    }

    pub(crate) fn is_kicked(loader: &impl Loader) -> Result<Option<String>, CallError> {
        let call_args = vec![];
        let reply = loader.call("skua.isKicked", call_args)?;
        Ok(decode("skua.isKicked", reply)?)
    }

    pub(crate) fn is_logged_in(loader: &impl Loader) -> Result<Option<String>, CallError> {
        let call_args = vec![];
        let reply = loader.call("skua.isLoggedIn", call_args)?;
        Ok(decode("skua.isLoggedIn", reply)?)
    }

    pub(crate) fn is_player_loaded(loader: &impl Loader) -> Result<bool, CallError> {
        let call_args = vec![];
        let reply = loader.call("skua.isPlayerLoaded", call_args)?;
        Ok(decode("skua.isPlayerLoaded", reply)?)
    }

    pub(crate) fn jump_correct_room(
        loader: &impl Loader,
        cell: &str,
        pad: &str,
        auto_correct: Option<bool>,
        client_only: Option<bool>,
    ) -> Result<(), CallError> {
        let call_args = vec![
            Value::String(cell.to_owned()),
            Value::String(pad.to_owned()),
            Value::Bool(auto_correct.unwrap_or(true)),
            Value::Bool(client_only.unwrap_or(false)),
        ];
        let reply = loader.call("skua.jumpCorrectRoom", call_args)?;
        Ok(decode("skua.jumpCorrectRoom", reply)?)
    }

    pub(crate) fn kill_lag(loader: &impl Loader, enable: bool) -> Result<(), CallError> {
        let call_args = vec![Value::Bool(enable)];
        let reply = loader.call("skua.killLag", call_args)?;
        Ok(decode("skua.killLag", reply)?)
    }

    pub(crate) fn magnetize(loader: &impl Loader) -> Result<(), CallError> {
        let call_args = vec![];
        let reply = loader.call("skua.magnetize", call_args)?;
        Ok(decode("skua.magnetize", reply)?)
    }

    pub(crate) fn rebuild_aura_array(
        loader: &impl Loader,
        auras: Value,
    ) -> Result<Value, CallError> {
        let call_args = vec![auras];
        let reply = loader.call("skua.rebuildAuraArray", call_args)?;
        Ok(decode("skua.rebuildAuraArray", reply)?)
    }

    pub(crate) fn rebuildmon_tree(loader: &impl Loader, mon_id: i32) -> Result<Value, CallError> {
        let call_args = vec![Value::Number(f64::from(mon_id))];
        let reply = loader.call("skua.rebuildmonTree", call_args)?;
        Ok(decode("skua.rebuildmonTree", reply)?)
    }

    pub(crate) fn rebuilduo_tree(
        loader: &impl Loader,
        player_name: &str,
    ) -> Result<Value, CallError> {
        let call_args = vec![Value::String(player_name.to_owned())];
        let reply = loader.call("skua.rebuilduoTree", call_args)?;
        Ok(decode("skua.rebuilduoTree", reply)?)
    }

    pub(crate) fn reject_except(
        loader: &impl Loader,
        whitelist: &str,
    ) -> Result<Option<String>, CallError> {
        let call_args = vec![Value::String(whitelist.to_owned())];
        let reply = loader.call("skua.rejectExcept", call_args)?;
        Ok(decode("skua.rejectExcept", reply)?)
    }

    pub(crate) fn skill_cooldown_remaining(
        loader: &impl Loader,
        index: i32,
    ) -> Result<Option<String>, CallError> {
        let call_args = vec![Value::Number(f64::from(index))];
        let reply = loader.call("skua.skillCooldownRemaining", call_args)?;
        Ok(decode("skua.skillCooldownRemaining", reply)?)
    }

    pub(crate) fn skip_cutscenes(loader: &impl Loader) -> Result<(), CallError> {
        let call_args = vec![];
        let reply = loader.call("skua.skipCutscenes", call_args)?;
        Ok(decode("skua.skipCutscenes", reply)?)
    }

    pub(crate) fn untarget_self(loader: &impl Loader) -> Result<(), CallError> {
        let call_args = vec![];
        let reply = loader.call("skua.untargetSelf", call_args)?;
        Ok(decode("skua.untargetSelf", reply)?)
    }

    pub(crate) fn use_skill(loader: &impl Loader, index: i32) -> Result<Option<String>, CallError> {
        let call_args = vec![Value::Number(f64::from(index))];
        let reply = loader.call("skua.useSkill", call_args)?;
        Ok(decode("skua.useSkill", reply)?)
    }

    pub(crate) fn walk_to(
        loader: &impl Loader,
        x_pos: i32,
        y_pos: i32,
        walk_speed: i32,
    ) -> Result<(), CallError> {
        let call_args = vec![
            Value::Number(f64::from(x_pos)),
            Value::Number(f64::from(y_pos)),
            Value::Number(f64::from(walk_speed)),
        ];
        let reply = loader.call("skua.walkTo", call_args)?;
        Ok(decode("skua.walkTo", reply)?)
    }
}

pub(crate) mod temp_inventory {
    use crate::bridge::{CallError, Loader, Value, decode};

    pub(crate) fn get_item(loader: &impl Loader, selector: Value) -> Result<Value, CallError> {
        let call_args = vec![selector];
        let reply = loader.call("tempInventory.getItem", call_args)?;
        Ok(decode("tempInventory.getItem", reply)?)
    }

    pub(crate) fn get_items(loader: &impl Loader) -> Result<Value, CallError> {
        let call_args = vec![];
        let reply = loader.call("tempInventory.getItems", call_args)?;
        Ok(decode("tempInventory.getItems", reply)?)
    }
}

pub(crate) mod world {
    use crate::bridge::{CallError, Loader, Value, decode};

    pub(crate) fn find_monsters(
        loader: &impl Loader,
        cell: Option<&str>,
        id: Option<f64>,
        name: Option<&str>,
        first: Option<bool>,
        index: Option<i32>,
    ) -> Result<Value, CallError> {
        let call_args = vec![
            cell.map_or(Value::Null, |value| Value::String(value.to_owned())),
            Value::Number(id.unwrap_or(0.0)),
            name.map_or(Value::Null, |value| Value::String(value.to_owned())),
            Value::Bool(first.unwrap_or(false)),
            Value::Number(f64::from(index.unwrap_or(-1))),
        ];
        let reply = loader.call("world.findMonsters", call_args)?;
        Ok(decode("world.findMonsters", reply)?)
    }

    pub(crate) fn get_available_monster_map_ids(loader: &impl Loader) -> Result<Value, CallError> {
        let call_args = vec![];
        let reply = loader.call("world.getAvailableMonsterMapIds", call_args)?;
        Ok(decode("world.getAvailableMonsterMapIds", reply)?)
    }

    pub(crate) fn get_available_monsters_here(loader: &impl Loader) -> Result<Value, CallError> {
        let call_args = vec![];
        let reply = loader.call("world.getAvailableMonstersHere", call_args)?;
        Ok(decode("world.getAvailableMonstersHere", reply)?)
    }

    pub(crate) fn get_cell_pads(loader: &impl Loader) -> Result<Value, CallError> {
        let call_args = vec![];
        let reply = loader.call("world.getCellPads", call_args)?;
        Ok(decode("world.getCellPads", reply)?)
    }

    pub(crate) fn get_cells(loader: &impl Loader) -> Result<Value, CallError> {
        let call_args = vec![];
        let reply = loader.call("world.getCells", call_args)?;
        Ok(decode("world.getCells", reply)?)
    }

    pub(crate) fn get_jump_choices(
        loader: &impl Loader,
        include_cells: bool,
    ) -> Result<Value, CallError> {
        let call_args = vec![Value::Bool(include_cells)];
        let reply = loader.call("world.getJumpChoices", call_args)?;
        Ok(decode("world.getJumpChoices", reply)?)
    }

    pub(crate) fn get_location(loader: &impl Loader) -> Result<Value, CallError> {
        let call_args = vec![];
        let reply = loader.call("world.getLocation", call_args)?;
        Ok(decode("world.getLocation", reply)?)
    }

    pub(crate) fn get_map_item(loader: &impl Loader, item_id: i32) -> Result<(), CallError> {
        let call_args = vec![Value::Number(f64::from(item_id))];
        let reply = loader.call("world.getMapItem", call_args)?;
        Ok(decode("world.getMapItem", reply)?)
    }

    pub(crate) fn get_monster(loader: &impl Loader, selector: Value) -> Result<Value, CallError> {
        let call_args = vec![selector];
        let reply = loader.call("world.getMonster", call_args)?;
        Ok(decode("world.getMonster", reply)?)
    }

    pub(crate) fn get_monsters(
        loader: &impl Loader,
        cell: Option<&str>,
    ) -> Result<Value, CallError> {
        let call_args = vec![cell.map_or(Value::Null, |value| Value::String(value.to_owned()))];
        let reply = loader.call("world.getMonsters", call_args)?;
        Ok(decode("world.getMonsters", reply)?)
    }

    pub(crate) fn is_action_available(
        loader: &impl Loader,
        game_action: crate::bridge::GameAction,
    ) -> Result<bool, CallError> {
        let call_args = vec![Value::from(game_action)];
        let reply = loader.call("world.isActionAvailable", call_args)?;
        Ok(decode("world.isActionAvailable", reply)?)
    }

    pub(crate) fn is_cell_ready(
        loader: &impl Loader,
        cell: &str,
        pad: Option<&str>,
    ) -> Result<bool, CallError> {
        let call_args = vec![
            Value::String(cell.to_owned()),
            pad.map_or(Value::Null, |value| Value::String(value.to_owned())),
        ];
        let reply = loader.call("world.isCellReady", call_args)?;
        Ok(decode("world.isCellReady", reply)?)
    }

    pub(crate) fn is_monster_available(
        loader: &impl Loader,
        monster_map_id: f64,
    ) -> Result<bool, CallError> {
        let call_args = vec![Value::Number(monster_map_id)];
        let reply = loader.call("world.isMonsterAvailable", call_args)?;
        Ok(decode("world.isMonsterAvailable", reply)?)
    }

    pub(crate) fn load_swf(loader: &impl Loader, swf: &str) -> Result<(), CallError> {
        let call_args = vec![Value::String(swf.to_owned())];
        let reply = loader.call("world.loadSwf", call_args)?;
        Ok(decode("world.loadSwf", reply)?)
    }

    pub(crate) fn reload(loader: &impl Loader) -> Result<(), CallError> {
        let call_args = vec![];
        let reply = loader.call("world.reload", call_args)?;
        Ok(decode("world.reload", reply)?)
    }

    pub(crate) fn request_monster_drops(
        loader: &impl Loader,
        monster_map_id: f64,
    ) -> Result<bool, CallError> {
        let call_args = vec![Value::Number(monster_map_id)];
        let reply = loader.call("world.requestMonsterDrops", call_args)?;
        Ok(decode("world.requestMonsterDrops", reply)?)
    }

    pub(crate) fn set_spawn_point(
        loader: &impl Loader,
        cell: Option<&str>,
        pad: Option<&str>,
    ) -> Result<(), CallError> {
        let call_args = vec![
            cell.map_or(Value::Null, |value| Value::String(value.to_owned())),
            pad.map_or(Value::Null, |value| Value::String(value.to_owned())),
        ];
        let reply = loader.call("world.setSpawnPoint", call_args)?;
        Ok(decode("world.setSpawnPoint", reply)?)
    }
}
