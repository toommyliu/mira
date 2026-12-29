// AUTO-GENERATED FILE. DO NOT EDIT.
#![allow(dead_code)]

use super::{DecodeError, Value, arg, decode};

pub(crate) const EXPORTS: &[&str] = &[
    "auth.connectTo",
    "auth.getConnectionDialog",
    "auth.getCurrentServer",
    "auth.getKickSeconds",
    "auth.getPassword",
    "auth.getServers",
    "auth.getUsername",
    "auth.isLoggedIn",
    "auth.isServerSelectionShown",
    "auth.isTemporarilyKicked",
    "auth.login",
    "auth.logout",
    "bank.deposit",
    "bank.getAvailableSlots",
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
    "drops.contains",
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
    "flash.getGameObject",
    "flash.getGameObjectKey",
    "flash.getGameObjectS",
    "flash.isNull",
    "flash.selectArrayObjects",
    "flash.setArrayObject",
    "flash.setGameObject",
    "flash.setGameObjectKey",
    "house.getAvailableSlots",
    "house.getItem",
    "house.getItems",
    "house.getQuantity",
    "house.getSlots",
    "house.getUsedSlots",
    "house.isOwn",
    "inventory.bestEnhancedItem",
    "inventory.equip",
    "inventory.getAvailableSlots",
    "inventory.getBoostCandidates",
    "inventory.getItem",
    "inventory.getItems",
    "inventory.getQuantity",
    "inventory.getSlots",
    "inventory.getUsedSlots",
    "inventory.hasItem",
    "inventory.isEquipped",
    "inventory.unequip",
    "inventory.use",
    "inventory.wear",
    "items.getEnhancementPatterns",
    "items.held",
    "items.holdings",
    "items.locate",
    "outfits.equip",
    "outfits.get",
    "outfits.getNames",
    "outfits.isEquipped",
    "outfits.wear",
    "packets.sendToClient",
    "packets.sendToServer",
    "packets.setServerLines",
    "player.getAcs",
    "player.getAura",
    "player.getAuras",
    "player.getAvatarState",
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
    "player.getUserId",
    "player.goToPlayer",
    "player.hasActiveBoost",
    "player.hasAura",
    "player.hasAvatar",
    "player.isAfk",
    "player.isAlive",
    "player.isFullyRested",
    "player.isInGameAt",
    "player.isMember",
    "player.joinMap",
    "player.jump",
    "player.jumpLocal",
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
    "quests.getDropNames",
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
    "settings.refresh",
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
    "settings.setPresenting",
    "settings.setRedacted",
    "settings.setSkipCutscenes",
    "settings.setStageFrameRate",
    "settings.setWalkSpeed",
    "settings.setWorldVisible",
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
    "skua.activeQuests",
    "skua.attackPlayer",
    "skua.availableMonsters",
    "skua.canUseSkill",
    "skua.cellPlayers",
    "skua.completedQuests",
    "skua.currentClassCandidates",
    "skua.currentMonsters",
    "skua.disableDeathAd",
    "skua.dropReady",
    "skua.findAddedItem",
    "skua.findItemsById",
    "skua.findItemsByName",
    "skua.freeSlots",
    "skua.GetAuraRuleStacks",
    "skua.GetAuraSnapshots",
    "skua.getAuraStacks",
    "skua.GetAurasValue",
    "skua.GetMonsterAuraByID",
    "skua.GetMonsterAuraByName",
    "skua.getMonsters",
    "skua.GetPlayerAura",
    "skua.getTargetMonster",
    "skua.getUnmetPurchaseRequirements",
    "skua.globalCooldownRemaining",
    "skua.hasActiveAura",
    "skua.HasAnyActiveAura",
    "skua.hasInventoryCategories",
    "skua.hasItem",
    "skua.hasTarget",
    "skua.houseItemStacks",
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
    "skua.mapLoaded",
    "skua.mapTitle",
    "skua.monsterDeath",
    "skua.monsterSpawnReady",
    "skua.questRangeReady",
    "skua.questReady",
    "skua.rejectExcept",
    "skua.restReady",
    "skua.selfAuras",
    "skua.sendClientPacket",
    "skua.skillTurn",
    "skua.targetAuras",
    "skua.untargetSelf",
    "skua.walkTo",
    "tempInventory.getItem",
    "tempInventory.getItems",
    "tempInventory.getQuantity",
    "world.findMonster",
    "world.getAreaId",
    "world.getAreaName",
    "world.getAvailableMonsterMapIds",
    "world.getAvailableMonstersHere",
    "world.getCellPads",
    "world.getCells",
    "world.getJumpChoices",
    "world.getLocation",
    "world.getMapItem",
    "world.getMonster",
    "world.getMonsters",
    "world.getPendingMapLoad",
    "world.hasPad",
    "world.isActionAvailable",
    "world.isCellReady",
    "world.isMonsterAvailable",
    "world.loadSwf",
    "world.reload",
    "world.requestMonsterDrops",
    "world.restoreReturnInfo",
    "world.retryMapLoad",
    "world.setSpawnPoint",
    "world.takeReturnInfo",
];

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Event {
    Connection { status: String },
    ConnectionDialog { mounted: bool },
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
            "onConnectionDialog" => Self::ConnectionDialog {
                mounted: decode("onConnectionDialog", arg(args, 0))?,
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
    use crate::bridge::{BridgeError, Loader, Value, decode};

    pub(crate) fn connect_to(loader: &impl Loader, server: &str) -> Result<Value, BridgeError> {
        let call_args = vec![Value::String(server.to_owned())];
        let reply = loader.call("auth.connectTo", call_args)?;
        Ok(decode("auth.connectTo", reply)?)
    }

    pub(crate) fn get_connection_dialog(
        loader: &impl Loader,
    ) -> Result<Option<String>, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("auth.getConnectionDialog", call_args)?;
        Ok(decode("auth.getConnectionDialog", reply)?)
    }

    pub(crate) fn get_current_server(loader: &impl Loader) -> Result<Option<String>, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("auth.getCurrentServer", call_args)?;
        Ok(decode("auth.getCurrentServer", reply)?)
    }

    pub(crate) fn get_kick_seconds(loader: &impl Loader) -> Result<f64, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("auth.getKickSeconds", call_args)?;
        Ok(decode("auth.getKickSeconds", reply)?)
    }

    pub(crate) fn get_password(loader: &impl Loader) -> Result<Option<String>, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("auth.getPassword", call_args)?;
        Ok(decode("auth.getPassword", reply)?)
    }

    pub(crate) fn get_servers(loader: &impl Loader) -> Result<Value, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("auth.getServers", call_args)?;
        Ok(decode("auth.getServers", reply)?)
    }

    pub(crate) fn get_username(loader: &impl Loader) -> Result<Option<String>, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("auth.getUsername", call_args)?;
        Ok(decode("auth.getUsername", reply)?)
    }

    pub(crate) fn is_logged_in(loader: &impl Loader) -> Result<bool, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("auth.isLoggedIn", call_args)?;
        Ok(decode("auth.isLoggedIn", reply)?)
    }

    pub(crate) fn is_server_selection_shown(loader: &impl Loader) -> Result<bool, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("auth.isServerSelectionShown", call_args)?;
        Ok(decode("auth.isServerSelectionShown", reply)?)
    }

    pub(crate) fn is_temporarily_kicked(loader: &impl Loader) -> Result<bool, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("auth.isTemporarilyKicked", call_args)?;
        Ok(decode("auth.isTemporarilyKicked", reply)?)
    }

    pub(crate) fn login(
        loader: &impl Loader,
        username: &str,
        password: &str,
    ) -> Result<(), BridgeError> {
        let call_args = vec![
            Value::String(username.to_owned()),
            Value::String(password.to_owned()),
        ];
        let reply = loader.call("auth.login", call_args)?;
        Ok(decode("auth.login", reply)?)
    }

    pub(crate) fn logout(loader: &impl Loader) -> Result<(), BridgeError> {
        let call_args = vec![];
        let reply = loader.call("auth.logout", call_args)?;
        Ok(decode("auth.logout", reply)?)
    }
}

pub(crate) mod bank {
    use crate::bridge::{BridgeError, Loader, Value, decode};

    pub(crate) fn deposit(loader: &impl Loader, selector: Value) -> Result<bool, BridgeError> {
        let call_args = vec![selector];
        let reply = loader.call("bank.deposit", call_args)?;
        Ok(decode("bank.deposit", reply)?)
    }

    pub(crate) fn get_available_slots(loader: &impl Loader) -> Result<i32, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("bank.getAvailableSlots", call_args)?;
        Ok(decode("bank.getAvailableSlots", reply)?)
    }

    pub(crate) fn get_boost_candidates(loader: &impl Loader) -> Result<Value, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("bank.getBoostCandidates", call_args)?;
        Ok(decode("bank.getBoostCandidates", reply)?)
    }

    pub(crate) fn get_item(loader: &impl Loader, selector: Value) -> Result<Value, BridgeError> {
        let call_args = vec![selector];
        let reply = loader.call("bank.getItem", call_args)?;
        Ok(decode("bank.getItem", reply)?)
    }

    pub(crate) fn get_items(loader: &impl Loader) -> Result<Value, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("bank.getItems", call_args)?;
        Ok(decode("bank.getItems", reply)?)
    }

    pub(crate) fn get_slots(loader: &impl Loader) -> Result<i32, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("bank.getSlots", call_args)?;
        Ok(decode("bank.getSlots", reply)?)
    }

    pub(crate) fn get_used_slots(loader: &impl Loader) -> Result<i32, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("bank.getUsedSlots", call_args)?;
        Ok(decode("bank.getUsedSlots", reply)?)
    }

    pub(crate) fn is_loaded(loader: &impl Loader) -> Result<bool, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("bank.isLoaded", call_args)?;
        Ok(decode("bank.isLoaded", reply)?)
    }

    pub(crate) fn is_open(loader: &impl Loader) -> Result<bool, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("bank.isOpen", call_args)?;
        Ok(decode("bank.isOpen", reply)?)
    }

    pub(crate) fn load_items(loader: &impl Loader) -> Result<(), BridgeError> {
        let call_args = vec![];
        let reply = loader.call("bank.loadItems", call_args)?;
        Ok(decode("bank.loadItems", reply)?)
    }

    pub(crate) fn open(loader: &impl Loader) -> Result<bool, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("bank.open", call_args)?;
        Ok(decode("bank.open", reply)?)
    }

    pub(crate) fn swap(
        loader: &impl Loader,
        inventory_selector: Value,
        bank_selector: Value,
    ) -> Result<bool, BridgeError> {
        let call_args = vec![inventory_selector, bank_selector];
        let reply = loader.call("bank.swap", call_args)?;
        Ok(decode("bank.swap", reply)?)
    }

    pub(crate) fn withdraw(loader: &impl Loader, selector: Value) -> Result<bool, BridgeError> {
        let call_args = vec![selector];
        let reply = loader.call("bank.withdraw", call_args)?;
        Ok(decode("bank.withdraw", reply)?)
    }
}

pub(crate) mod combat {
    use crate::bridge::{BridgeError, Loader, Value, decode};

    pub(crate) fn attack_monster(
        loader: &impl Loader,
        selector: Value,
    ) -> Result<bool, BridgeError> {
        let call_args = vec![selector];
        let reply = loader.call("combat.attackMonster", call_args)?;
        Ok(decode("combat.attackMonster", reply)?)
    }

    pub(crate) fn cancel_auto_attack(loader: &impl Loader) -> Result<(), BridgeError> {
        let call_args = vec![];
        let reply = loader.call("combat.cancelAutoAttack", call_args)?;
        Ok(decode("combat.cancelAutoAttack", reply)?)
    }

    pub(crate) fn cancel_target(loader: &impl Loader) -> Result<(), BridgeError> {
        let call_args = vec![];
        let reply = loader.call("combat.cancelTarget", call_args)?;
        Ok(decode("combat.cancelTarget", reply)?)
    }

    pub(crate) fn can_use_skill(loader: &impl Loader, index: i32) -> Result<bool, BridgeError> {
        let call_args = vec![Value::Number(f64::from(index))];
        let reply = loader.call("combat.canUseSkill", call_args)?;
        Ok(decode("combat.canUseSkill", reply)?)
    }

    pub(crate) fn cast_consumable_on_monster(
        loader: &impl Loader,
        selector: Value,
        expected_item_id: i32,
    ) -> Result<Value, BridgeError> {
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
        skill_mask: i32,
    ) -> Result<Value, BridgeError> {
        let call_args = vec![
            Value::String(cell.to_owned()),
            Value::Number(monster_map_id),
            Value::Bool(first_attack),
            Value::Bool(player_auras),
            Value::Bool(target_auras),
            Value::Bool(allies),
            Value::Number(f64::from(skill_mask)),
        ];
        let reply = loader.call("combat.engageMonster", call_args)?;
        Ok(decode("combat.engageMonster", reply)?)
    }

    pub(crate) fn get_consumable_skill_item(loader: &impl Loader) -> Result<Value, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("combat.getConsumableSkillItem", call_args)?;
        Ok(decode("combat.getConsumableSkillItem", reply)?)
    }

    pub(crate) fn get_skill_cooldown_remaining(
        loader: &impl Loader,
        index: i32,
    ) -> Result<i32, BridgeError> {
        let call_args = vec![Value::Number(f64::from(index))];
        let reply = loader.call("combat.getSkillCooldownRemaining", call_args)?;
        Ok(decode("combat.getSkillCooldownRemaining", reply)?)
    }

    pub(crate) fn get_snapshot(
        loader: &impl Loader,
        player_auras: bool,
        target_auras: bool,
        include_allies: bool,
        skill_mask: i32,
    ) -> Result<Value, BridgeError> {
        let call_args = vec![
            Value::Bool(player_auras),
            Value::Bool(target_auras),
            Value::Bool(include_allies),
            Value::Number(f64::from(skill_mask)),
        ];
        let reply = loader.call("combat.getSnapshot", call_args)?;
        Ok(decode("combat.getSnapshot", reply)?)
    }

    pub(crate) fn get_target(loader: &impl Loader) -> Result<Value, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("combat.getTarget", call_args)?;
        Ok(decode("combat.getTarget", reply)?)
    }

    pub(crate) fn has_target(loader: &impl Loader) -> Result<bool, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("combat.hasTarget", call_args)?;
        Ok(decode("combat.hasTarget", reply)?)
    }

    pub(crate) fn use_skill(
        loader: &impl Loader,
        index: &str,
        selector: Option<Value>,
        force: Option<bool>,
    ) -> Result<bool, BridgeError> {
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
    use crate::bridge::{BridgeError, Loader, Value, decode};

    pub(crate) fn accept(loader: &impl Loader, selector: Value) -> Result<i32, BridgeError> {
        let call_args = vec![selector];
        let reply = loader.call("drops.accept", call_args)?;
        Ok(decode("drops.accept", reply)?)
    }

    pub(crate) fn contains(
        loader: &impl Loader,
        selector: Value,
        quantity: i32,
    ) -> Result<bool, BridgeError> {
        let call_args = vec![selector, Value::Number(f64::from(quantity))];
        let reply = loader.call("drops.contains", call_args)?;
        Ok(decode("drops.contains", reply)?)
    }

    pub(crate) fn get_item(loader: &impl Loader, selector: Value) -> Result<Value, BridgeError> {
        let call_args = vec![selector];
        let reply = loader.call("drops.getItem", call_args)?;
        Ok(decode("drops.getItem", reply)?)
    }

    pub(crate) fn get_items(loader: &impl Loader) -> Result<Value, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("drops.getItems", call_args)?;
        Ok(decode("drops.getItems", reply)?)
    }

    pub(crate) fn is_using_custom_drops(loader: &impl Loader) -> Result<bool, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("drops.isUsingCustomDrops", call_args)?;
        Ok(decode("drops.isUsingCustomDrops", reply)?)
    }

    pub(crate) fn reject(loader: &impl Loader, selector: Value) -> Result<bool, BridgeError> {
        let call_args = vec![selector];
        let reply = loader.call("drops.reject", call_args)?;
        Ok(decode("drops.reject", reply)?)
    }

    pub(crate) fn toggle_ui(loader: &impl Loader) -> Result<(), BridgeError> {
        let call_args = vec![];
        let reply = loader.call("drops.toggleUi", call_args)?;
        Ok(decode("drops.toggleUi", reply)?)
    }
}

pub(crate) mod extras {
    use crate::bridge::{BridgeError, Loader, Value, decode};

    pub(crate) fn set_aura_text_enabled(
        loader: &impl Loader,
        enabled: bool,
    ) -> Result<(), BridgeError> {
        let call_args = vec![Value::Bool(enabled)];
        let reply = loader.call("extras.setAuraTextEnabled", call_args)?;
        Ok(decode("extras.setAuraTextEnabled", reply)?)
    }

    pub(crate) fn set_bank_search_enabled(
        loader: &impl Loader,
        enabled: bool,
    ) -> Result<(), BridgeError> {
        let call_args = vec![Value::Bool(enabled)];
        let reply = loader.call("extras.setBankSearchEnabled", call_args)?;
        Ok(decode("extras.setBankSearchEnabled", reply)?)
    }

    pub(crate) fn set_chat_recall_enabled(
        loader: &impl Loader,
        enabled: bool,
    ) -> Result<(), BridgeError> {
        let call_args = vec![Value::Bool(enabled)];
        let reply = loader.call("extras.setChatRecallEnabled", call_args)?;
        Ok(decode("extras.setChatRecallEnabled", reply)?)
    }

    pub(crate) fn set_copy_menus_enabled(
        loader: &impl Loader,
        enabled: bool,
    ) -> Result<(), BridgeError> {
        let call_args = vec![Value::Bool(enabled)];
        let reply = loader.call("extras.setCopyMenusEnabled", call_args)?;
        Ok(decode("extras.setCopyMenusEnabled", reply)?)
    }

    pub(crate) fn set_damage_text_enabled(
        loader: &impl Loader,
        enabled: bool,
    ) -> Result<(), BridgeError> {
        let call_args = vec![Value::Bool(enabled)];
        let reply = loader.call("extras.setDamageTextEnabled", call_args)?;
        Ok(decode("extras.setDamageTextEnabled", reply)?)
    }

    pub(crate) fn set_hide_music_button_enabled(
        loader: &impl Loader,
        enabled: bool,
    ) -> Result<(), BridgeError> {
        let call_args = vec![Value::Bool(enabled)];
        let reply = loader.call("extras.setHideMusicButtonEnabled", call_args)?;
        Ok(decode("extras.setHideMusicButtonEnabled", reply)?)
    }

    pub(crate) fn set_percentages_enabled(
        loader: &impl Loader,
        enabled: bool,
    ) -> Result<(), BridgeError> {
        let call_args = vec![Value::Bool(enabled)];
        let reply = loader.call("extras.setPercentagesEnabled", call_args)?;
        Ok(decode("extras.setPercentagesEnabled", reply)?)
    }

    pub(crate) fn set_timers_enabled(
        loader: &impl Loader,
        enabled: bool,
    ) -> Result<(), BridgeError> {
        let call_args = vec![Value::Bool(enabled)];
        let reply = loader.call("extras.setTimersEnabled", call_args)?;
        Ok(decode("extras.setTimersEnabled", reply)?)
    }
}

pub(crate) mod flash {
    use crate::bridge::{BridgeError, Loader, Value, decode};

    pub(crate) fn call_game_function(
        loader: &impl Loader,
        path: &str,
        args: Vec<Value>,
    ) -> Result<Option<String>, BridgeError> {
        let mut call_args = vec![Value::String(path.to_owned())];
        call_args.extend(args);
        let reply = loader.call("flash.callGameFunction", call_args)?;
        Ok(decode("flash.callGameFunction", reply)?)
    }

    pub(crate) fn call_game_function0(
        loader: &impl Loader,
        path: &str,
    ) -> Result<Option<String>, BridgeError> {
        let call_args = vec![Value::String(path.to_owned())];
        let reply = loader.call("flash.callGameFunction0", call_args)?;
        Ok(decode("flash.callGameFunction0", reply)?)
    }

    pub(crate) fn get_array_object(
        loader: &impl Loader,
        path: &str,
        index: i32,
    ) -> Result<Option<String>, BridgeError> {
        let call_args = vec![
            Value::String(path.to_owned()),
            Value::Number(f64::from(index)),
        ];
        let reply = loader.call("flash.getArrayObject", call_args)?;
        Ok(decode("flash.getArrayObject", reply)?)
    }

    pub(crate) fn get_game_object(
        loader: &impl Loader,
        path: &str,
    ) -> Result<Option<String>, BridgeError> {
        let call_args = vec![Value::String(path.to_owned())];
        let reply = loader.call("flash.getGameObject", call_args)?;
        Ok(decode("flash.getGameObject", reply)?)
    }

    pub(crate) fn get_game_object_key(
        loader: &impl Loader,
        path: &str,
        key: &str,
    ) -> Result<Option<String>, BridgeError> {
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
    ) -> Result<Option<String>, BridgeError> {
        let call_args = vec![Value::String(path.to_owned())];
        let reply = loader.call("flash.getGameObjectS", call_args)?;
        Ok(decode("flash.getGameObjectS", reply)?)
    }

    pub(crate) fn is_null(loader: &impl Loader, path: &str) -> Result<bool, BridgeError> {
        let call_args = vec![Value::String(path.to_owned())];
        let reply = loader.call("flash.isNull", call_args)?;
        Ok(decode("flash.isNull", reply)?)
    }

    pub(crate) fn select_array_objects(
        loader: &impl Loader,
        path: &str,
        selector: &str,
    ) -> Result<Option<String>, BridgeError> {
        let call_args = vec![
            Value::String(path.to_owned()),
            Value::String(selector.to_owned()),
        ];
        let reply = loader.call("flash.selectArrayObjects", call_args)?;
        Ok(decode("flash.selectArrayObjects", reply)?)
    }

    pub(crate) fn set_array_object(
        loader: &impl Loader,
        path: &str,
        index: i32,
        value: Value,
    ) -> Result<(), BridgeError> {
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
    ) -> Result<(), BridgeError> {
        let call_args = vec![Value::String(path.to_owned()), value];
        let reply = loader.call("flash.setGameObject", call_args)?;
        Ok(decode("flash.setGameObject", reply)?)
    }

    pub(crate) fn set_game_object_key(
        loader: &impl Loader,
        path: &str,
        key: &str,
        value: Value,
    ) -> Result<(), BridgeError> {
        let call_args = vec![
            Value::String(path.to_owned()),
            Value::String(key.to_owned()),
            value,
        ];
        let reply = loader.call("flash.setGameObjectKey", call_args)?;
        Ok(decode("flash.setGameObjectKey", reply)?)
    }
}

pub(crate) mod house {
    use crate::bridge::{BridgeError, Loader, Value, decode};

    pub(crate) fn get_available_slots(loader: &impl Loader) -> Result<i32, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("house.getAvailableSlots", call_args)?;
        Ok(decode("house.getAvailableSlots", reply)?)
    }

    pub(crate) fn get_item(loader: &impl Loader, selector: Value) -> Result<Value, BridgeError> {
        let call_args = vec![selector];
        let reply = loader.call("house.getItem", call_args)?;
        Ok(decode("house.getItem", reply)?)
    }

    pub(crate) fn get_items(loader: &impl Loader) -> Result<Value, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("house.getItems", call_args)?;
        Ok(decode("house.getItems", reply)?)
    }

    pub(crate) fn get_quantity(loader: &impl Loader, selector: Value) -> Result<i32, BridgeError> {
        let call_args = vec![selector];
        let reply = loader.call("house.getQuantity", call_args)?;
        Ok(decode("house.getQuantity", reply)?)
    }

    pub(crate) fn get_slots(loader: &impl Loader) -> Result<i32, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("house.getSlots", call_args)?;
        Ok(decode("house.getSlots", reply)?)
    }

    pub(crate) fn get_used_slots(loader: &impl Loader) -> Result<i32, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("house.getUsedSlots", call_args)?;
        Ok(decode("house.getUsedSlots", reply)?)
    }

    pub(crate) fn is_own(loader: &impl Loader) -> Result<bool, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("house.isOwn", call_args)?;
        Ok(decode("house.isOwn", reply)?)
    }
}

pub(crate) mod inventory {
    use crate::bridge::{BridgeError, Loader, Value, decode};

    pub(crate) fn best_enhanced_item(
        loader: &impl Loader,
        wanted: Value,
    ) -> Result<i32, BridgeError> {
        let call_args = vec![wanted];
        let reply = loader.call("inventory.bestEnhancedItem", call_args)?;
        Ok(decode("inventory.bestEnhancedItem", reply)?)
    }

    pub(crate) fn equip(loader: &impl Loader, selector: Value) -> Result<bool, BridgeError> {
        let call_args = vec![selector];
        let reply = loader.call("inventory.equip", call_args)?;
        Ok(decode("inventory.equip", reply)?)
    }

    pub(crate) fn get_available_slots(
        loader: &impl Loader,
        pool: &str,
    ) -> Result<i32, BridgeError> {
        let call_args = vec![Value::String(pool.to_owned())];
        let reply = loader.call("inventory.getAvailableSlots", call_args)?;
        Ok(decode("inventory.getAvailableSlots", reply)?)
    }

    pub(crate) fn get_boost_candidates(loader: &impl Loader) -> Result<Value, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("inventory.getBoostCandidates", call_args)?;
        Ok(decode("inventory.getBoostCandidates", reply)?)
    }

    pub(crate) fn get_item(loader: &impl Loader, selector: Value) -> Result<Value, BridgeError> {
        let call_args = vec![selector];
        let reply = loader.call("inventory.getItem", call_args)?;
        Ok(decode("inventory.getItem", reply)?)
    }

    pub(crate) fn get_items(loader: &impl Loader) -> Result<Value, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("inventory.getItems", call_args)?;
        Ok(decode("inventory.getItems", reply)?)
    }

    pub(crate) fn get_quantity(loader: &impl Loader, selector: Value) -> Result<i32, BridgeError> {
        let call_args = vec![selector];
        let reply = loader.call("inventory.getQuantity", call_args)?;
        Ok(decode("inventory.getQuantity", reply)?)
    }

    pub(crate) fn get_slots(loader: &impl Loader) -> Result<i32, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("inventory.getSlots", call_args)?;
        Ok(decode("inventory.getSlots", reply)?)
    }

    pub(crate) fn get_used_slots(loader: &impl Loader, pool: &str) -> Result<i32, BridgeError> {
        let call_args = vec![Value::String(pool.to_owned())];
        let reply = loader.call("inventory.getUsedSlots", call_args)?;
        Ok(decode("inventory.getUsedSlots", reply)?)
    }

    pub(crate) fn has_item(loader: &impl Loader, selector: Value) -> Result<bool, BridgeError> {
        let call_args = vec![selector];
        let reply = loader.call("inventory.hasItem", call_args)?;
        Ok(decode("inventory.hasItem", reply)?)
    }

    pub(crate) fn is_equipped(loader: &impl Loader, selector: Value) -> Result<bool, BridgeError> {
        let call_args = vec![selector];
        let reply = loader.call("inventory.isEquipped", call_args)?;
        Ok(decode("inventory.isEquipped", reply)?)
    }

    pub(crate) fn unequip(loader: &impl Loader, selector: Value) -> Result<bool, BridgeError> {
        let call_args = vec![selector];
        let reply = loader.call("inventory.unequip", call_args)?;
        Ok(decode("inventory.unequip", reply)?)
    }

    pub(crate) fn r#use(loader: &impl Loader, selector: Value) -> Result<bool, BridgeError> {
        let call_args = vec![selector];
        let reply = loader.call("inventory.use", call_args)?;
        Ok(decode("inventory.use", reply)?)
    }

    pub(crate) fn wear(loader: &impl Loader, selector: Value) -> Result<bool, BridgeError> {
        let call_args = vec![selector];
        let reply = loader.call("inventory.wear", call_args)?;
        Ok(decode("inventory.wear", reply)?)
    }
}

pub(crate) mod items {
    use crate::bridge::{BridgeError, Loader, Value, decode};

    pub(crate) fn get_enhancement_patterns(loader: &impl Loader) -> Result<Value, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("items.getEnhancementPatterns", call_args)?;
        Ok(decode("items.getEnhancementPatterns", reply)?)
    }

    pub(crate) fn held(loader: &impl Loader, selector: Value) -> Result<Value, BridgeError> {
        let call_args = vec![selector];
        let reply = loader.call("items.held", call_args)?;
        Ok(decode("items.held", reply)?)
    }

    pub(crate) fn holdings(loader: &impl Loader, ids: Value) -> Result<Value, BridgeError> {
        let call_args = vec![ids];
        let reply = loader.call("items.holdings", call_args)?;
        Ok(decode("items.holdings", reply)?)
    }

    pub(crate) fn locate(loader: &impl Loader, selector: Value) -> Result<Value, BridgeError> {
        let call_args = vec![selector];
        let reply = loader.call("items.locate", call_args)?;
        Ok(decode("items.locate", reply)?)
    }
}

pub(crate) mod outfits {
    use crate::bridge::{BridgeError, Loader, Value, decode};

    pub(crate) fn equip(
        loader: &impl Loader,
        name: &str,
        keep_colors: Option<bool>,
    ) -> Result<bool, BridgeError> {
        let call_args = vec![
            Value::String(name.to_owned()),
            Value::Bool(keep_colors.unwrap_or(false)),
        ];
        let reply = loader.call("outfits.equip", call_args)?;
        Ok(decode("outfits.equip", reply)?)
    }

    pub(crate) fn get(loader: &impl Loader, name: &str) -> Result<Value, BridgeError> {
        let call_args = vec![Value::String(name.to_owned())];
        let reply = loader.call("outfits.get", call_args)?;
        Ok(decode("outfits.get", reply)?)
    }

    pub(crate) fn get_names(loader: &impl Loader) -> Result<Value, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("outfits.getNames", call_args)?;
        Ok(decode("outfits.getNames", reply)?)
    }

    pub(crate) fn is_equipped(loader: &impl Loader, item_ids: Value) -> Result<bool, BridgeError> {
        let call_args = vec![item_ids];
        let reply = loader.call("outfits.isEquipped", call_args)?;
        Ok(decode("outfits.isEquipped", reply)?)
    }

    pub(crate) fn wear(
        loader: &impl Loader,
        name: &str,
        keep_colors: Option<bool>,
    ) -> Result<bool, BridgeError> {
        let call_args = vec![
            Value::String(name.to_owned()),
            Value::Bool(keep_colors.unwrap_or(false)),
        ];
        let reply = loader.call("outfits.wear", call_args)?;
        Ok(decode("outfits.wear", reply)?)
    }
}

pub(crate) mod packets {
    use crate::bridge::{BridgeError, Loader, Value, decode};

    pub(crate) fn send_to_client(
        loader: &impl Loader,
        packet: &str,
        r#type: &str,
    ) -> Result<(), BridgeError> {
        let call_args = vec![
            Value::String(packet.to_owned()),
            Value::String(r#type.to_owned()),
        ];
        let reply = loader.call("packets.sendToClient", call_args)?;
        Ok(decode("packets.sendToClient", reply)?)
    }

    pub(crate) fn send_to_server(loader: &impl Loader, packet: &str) -> Result<(), BridgeError> {
        let call_args = vec![Value::String(packet.to_owned())];
        let reply = loader.call("packets.sendToServer", call_args)?;
        Ok(decode("packets.sendToServer", reply)?)
    }

    pub(crate) fn set_server_lines(loader: &impl Loader, enabled: bool) -> Result<(), BridgeError> {
        let call_args = vec![Value::Bool(enabled)];
        let reply = loader.call("packets.setServerLines", call_args)?;
        Ok(decode("packets.setServerLines", reply)?)
    }
}

pub(crate) mod player {
    use crate::bridge::{BridgeError, Loader, Value, decode};

    pub(crate) fn get_acs(loader: &impl Loader) -> Result<i32, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("player.getAcs", call_args)?;
        Ok(decode("player.getAcs", reply)?)
    }

    pub(crate) fn get_aura(loader: &impl Loader, name: &str) -> Result<Value, BridgeError> {
        let call_args = vec![Value::String(name.to_owned())];
        let reply = loader.call("player.getAura", call_args)?;
        Ok(decode("player.getAura", reply)?)
    }

    pub(crate) fn get_auras(loader: &impl Loader) -> Result<Value, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("player.getAuras", call_args)?;
        Ok(decode("player.getAuras", reply)?)
    }

    pub(crate) fn get_avatar_state(loader: &impl Loader) -> Result<Value, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("player.getAvatarState", call_args)?;
        Ok(decode("player.getAvatarState", reply)?)
    }

    pub(crate) fn get_cell(loader: &impl Loader) -> Result<Option<String>, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("player.getCell", call_args)?;
        Ok(decode("player.getCell", reply)?)
    }

    pub(crate) fn get_char_id(loader: &impl Loader) -> Result<i32, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("player.getCharId", call_args)?;
        Ok(decode("player.getCharId", reply)?)
    }

    pub(crate) fn get_class_name(loader: &impl Loader) -> Result<Option<String>, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("player.getClassName", call_args)?;
        Ok(decode("player.getClassName", reply)?)
    }

    pub(crate) fn get_data(loader: &impl Loader) -> Result<Value, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("player.getData", call_args)?;
        Ok(decode("player.getData", reply)?)
    }

    pub(crate) fn get_faction(loader: &impl Loader, query: Value) -> Result<Value, BridgeError> {
        let call_args = vec![query];
        let reply = loader.call("player.getFaction", call_args)?;
        Ok(decode("player.getFaction", reply)?)
    }

    pub(crate) fn get_faction_rank(loader: &impl Loader, query: Value) -> Result<i32, BridgeError> {
        let call_args = vec![query];
        let reply = loader.call("player.getFactionRank", call_args)?;
        Ok(decode("player.getFactionRank", reply)?)
    }

    pub(crate) fn get_faction_rep(loader: &impl Loader, query: Value) -> Result<i32, BridgeError> {
        let call_args = vec![query];
        let reply = loader.call("player.getFactionRep", call_args)?;
        Ok(decode("player.getFactionRep", reply)?)
    }

    pub(crate) fn get_factions(loader: &impl Loader) -> Result<Value, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("player.getFactions", call_args)?;
        Ok(decode("player.getFactions", reply)?)
    }

    pub(crate) fn get_gender(loader: &impl Loader) -> Result<Option<String>, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("player.getGender", call_args)?;
        Ok(decode("player.getGender", reply)?)
    }

    pub(crate) fn get_gold(loader: &impl Loader) -> Result<i32, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("player.getGold", call_args)?;
        Ok(decode("player.getGold", reply)?)
    }

    pub(crate) fn get_hp(loader: &impl Loader) -> Result<i32, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("player.getHp", call_args)?;
        Ok(decode("player.getHp", reply)?)
    }

    pub(crate) fn get_level(loader: &impl Loader) -> Result<i32, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("player.getLevel", call_args)?;
        Ok(decode("player.getLevel", reply)?)
    }

    pub(crate) fn get_map(loader: &impl Loader) -> Result<Option<String>, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("player.getMap", call_args)?;
        Ok(decode("player.getMap", reply)?)
    }

    pub(crate) fn get_max_hp(loader: &impl Loader) -> Result<i32, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("player.getMaxHp", call_args)?;
        Ok(decode("player.getMaxHp", reply)?)
    }

    pub(crate) fn get_max_mp(loader: &impl Loader) -> Result<i32, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("player.getMaxMp", call_args)?;
        Ok(decode("player.getMaxMp", reply)?)
    }

    pub(crate) fn get_mp(loader: &impl Loader) -> Result<i32, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("player.getMp", call_args)?;
        Ok(decode("player.getMp", reply)?)
    }

    pub(crate) fn get_pad(loader: &impl Loader) -> Result<Option<String>, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("player.getPad", call_args)?;
        Ok(decode("player.getPad", reply)?)
    }

    pub(crate) fn get_position(loader: &impl Loader) -> Result<Value, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("player.getPosition", call_args)?;
        Ok(decode("player.getPosition", reply)?)
    }

    pub(crate) fn get_readiness(loader: &impl Loader) -> Result<i32, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("player.getReadiness", call_args)?;
        Ok(decode("player.getReadiness", reply)?)
    }

    pub(crate) fn get_user_id(loader: &impl Loader) -> Result<i32, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("player.getUserId", call_args)?;
        Ok(decode("player.getUserId", reply)?)
    }

    pub(crate) fn go_to_player(
        loader: &impl Loader,
        name: &str,
    ) -> Result<Option<String>, BridgeError> {
        let call_args = vec![Value::String(name.to_owned())];
        let reply = loader.call("player.goToPlayer", call_args)?;
        Ok(decode("player.goToPlayer", reply)?)
    }

    pub(crate) fn has_active_boost(
        loader: &impl Loader,
        boost_type: &str,
    ) -> Result<bool, BridgeError> {
        let call_args = vec![Value::String(boost_type.to_owned())];
        let reply = loader.call("player.hasActiveBoost", call_args)?;
        Ok(decode("player.hasActiveBoost", reply)?)
    }

    pub(crate) fn has_aura(loader: &impl Loader, name: &str) -> Result<bool, BridgeError> {
        let call_args = vec![Value::String(name.to_owned())];
        let reply = loader.call("player.hasAura", call_args)?;
        Ok(decode("player.hasAura", reply)?)
    }

    pub(crate) fn has_avatar(loader: &impl Loader) -> Result<bool, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("player.hasAvatar", call_args)?;
        Ok(decode("player.hasAvatar", reply)?)
    }

    pub(crate) fn is_afk(loader: &impl Loader) -> Result<bool, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("player.isAfk", call_args)?;
        Ok(decode("player.isAfk", reply)?)
    }

    pub(crate) fn is_alive(loader: &impl Loader) -> Result<bool, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("player.isAlive", call_args)?;
        Ok(decode("player.isAlive", reply)?)
    }

    pub(crate) fn is_fully_rested(loader: &impl Loader) -> Result<Value, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("player.isFullyRested", call_args)?;
        Ok(decode("player.isFullyRested", reply)?)
    }

    pub(crate) fn is_in_game_at(
        loader: &impl Loader,
        cell: Option<&str>,
    ) -> Result<bool, BridgeError> {
        let call_args = vec![cell.map_or(Value::Null, |value| Value::String(value.to_owned()))];
        let reply = loader.call("player.isInGameAt", call_args)?;
        Ok(decode("player.isInGameAt", reply)?)
    }

    pub(crate) fn is_member(loader: &impl Loader) -> Result<bool, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("player.isMember", call_args)?;
        Ok(decode("player.isMember", reply)?)
    }

    pub(crate) fn join_map(
        loader: &impl Loader,
        map: &str,
        cell: Option<&str>,
        pad: Option<&str>,
    ) -> Result<(), BridgeError> {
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
    ) -> Result<(), BridgeError> {
        let call_args = vec![
            Value::String(cell.to_owned()),
            Value::String(pad.unwrap_or("Spawn").to_owned()),
        ];
        let reply = loader.call("player.jump", call_args)?;
        Ok(decode("player.jump", reply)?)
    }

    pub(crate) fn jump_local(
        loader: &impl Loader,
        cell: &str,
        pad: &str,
    ) -> Result<(), BridgeError> {
        let call_args = vec![
            Value::String(cell.to_owned()),
            Value::String(pad.to_owned()),
        ];
        let reply = loader.call("player.jumpLocal", call_args)?;
        Ok(decode("player.jumpLocal", reply)?)
    }

    pub(crate) fn rest(loader: &impl Loader) -> Result<bool, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("player.rest", call_args)?;
        Ok(decode("player.rest", reply)?)
    }

    pub(crate) fn walk_to(
        loader: &impl Loader,
        x: i32,
        y: i32,
        walk_speed: Option<f64>,
    ) -> Result<bool, BridgeError> {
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
    use crate::bridge::{BridgeError, Loader, Value, decode};

    pub(crate) fn get(loader: &impl Loader, username: &str) -> Result<Value, BridgeError> {
        let call_args = vec![Value::String(username.to_owned())];
        let reply = loader.call("players.get", call_args)?;
        Ok(decode("players.get", reply)?)
    }

    pub(crate) fn get_all(loader: &impl Loader) -> Result<Value, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("players.getAll", call_args)?;
        Ok(decode("players.getAll", reply)?)
    }
}

pub(crate) mod quests {
    use crate::bridge::{BridgeError, Loader, Value, decode};

    pub(crate) fn abandon(loader: &impl Loader, quest_id: i32) -> Result<bool, BridgeError> {
        let call_args = vec![Value::Number(f64::from(quest_id))];
        let reply = loader.call("quests.abandon", call_args)?;
        Ok(decode("quests.abandon", reply)?)
    }

    pub(crate) fn accept(loader: &impl Loader, quest_id: i32) -> Result<bool, BridgeError> {
        let call_args = vec![Value::Number(f64::from(quest_id))];
        let reply = loader.call("quests.accept", call_args)?;
        Ok(decode("quests.accept", reply)?)
    }

    pub(crate) fn can_complete(loader: &impl Loader, quest_id: i32) -> Result<bool, BridgeError> {
        let call_args = vec![Value::Number(f64::from(quest_id))];
        let reply = loader.call("quests.canComplete", call_args)?;
        Ok(decode("quests.canComplete", reply)?)
    }

    pub(crate) fn complete(
        loader: &impl Loader,
        quest_id: i32,
        turn_ins: i32,
        reward_item_id: i32,
    ) -> Result<bool, BridgeError> {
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
    ) -> Result<Option<String>, BridgeError> {
        let call_args = vec![
            Value::Number(f64::from(quest_id)),
            Value::Number(f64::from(reward_item_id)),
        ];
        let reply = loader.call("quests.completeMax", call_args)?;
        Ok(decode("quests.completeMax", reply)?)
    }

    pub(crate) fn fake_complete(loader: &impl Loader, quest_id: i32) -> Result<bool, BridgeError> {
        let call_args = vec![Value::Number(f64::from(quest_id))];
        let reply = loader.call("quests.fakeComplete", call_args)?;
        Ok(decode("quests.fakeComplete", reply)?)
    }

    pub(crate) fn get(loader: &impl Loader, quest_id: i32) -> Result<Value, BridgeError> {
        let call_args = vec![Value::Number(f64::from(quest_id))];
        let reply = loader.call("quests.get", call_args)?;
        Ok(decode("quests.get", reply)?)
    }

    pub(crate) fn get_accepted(loader: &impl Loader) -> Result<Value, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("quests.getAccepted", call_args)?;
        Ok(decode("quests.getAccepted", reply)?)
    }

    pub(crate) fn get_drop_names(
        loader: &impl Loader,
        quest_ids: Value,
        include_rewards: bool,
        include_requirements: bool,
    ) -> Result<Value, BridgeError> {
        let call_args = vec![
            quest_ids,
            Value::Bool(include_rewards),
            Value::Bool(include_requirements),
        ];
        let reply = loader.call("quests.getDropNames", call_args)?;
        Ok(decode("quests.getDropNames", reply)?)
    }

    pub(crate) fn get_eligibility(
        loader: &impl Loader,
        quest_ids: Value,
    ) -> Result<Value, BridgeError> {
        let call_args = vec![quest_ids];
        let reply = loader.call("quests.getEligibility", call_args)?;
        Ok(decode("quests.getEligibility", reply)?)
    }

    pub(crate) fn get_history(loader: &impl Loader, quest_id: i32) -> Result<Value, BridgeError> {
        let call_args = vec![Value::Number(f64::from(quest_id))];
        let reply = loader.call("quests.getHistory", call_args)?;
        Ok(decode("quests.getHistory", reply)?)
    }

    pub(crate) fn get_loaded(loader: &impl Loader) -> Result<Value, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("quests.getLoaded", call_args)?;
        Ok(decode("quests.getLoaded", reply)?)
    }

    pub(crate) fn get_max_turn_ins(
        loader: &impl Loader,
        quest_id: i32,
    ) -> Result<i32, BridgeError> {
        let call_args = vec![Value::Number(f64::from(quest_id))];
        let reply = loader.call("quests.getMaxTurnIns", call_args)?;
        Ok(decode("quests.getMaxTurnIns", reply)?)
    }

    pub(crate) fn get_presence(
        loader: &impl Loader,
        quest_ids: Value,
    ) -> Result<Value, BridgeError> {
        let call_args = vec![quest_ids];
        let reply = loader.call("quests.getPresence", call_args)?;
        Ok(decode("quests.getPresence", reply)?)
    }

    pub(crate) fn is_available(loader: &impl Loader, quest_id: i32) -> Result<bool, BridgeError> {
        let call_args = vec![Value::Number(f64::from(quest_id))];
        let reply = loader.call("quests.isAvailable", call_args)?;
        Ok(decode("quests.isAvailable", reply)?)
    }

    pub(crate) fn is_in_progress(loader: &impl Loader, quest_id: i32) -> Result<bool, BridgeError> {
        let call_args = vec![Value::Number(f64::from(quest_id))];
        let reply = loader.call("quests.isInProgress", call_args)?;
        Ok(decode("quests.isInProgress", reply)?)
    }

    pub(crate) fn load(
        loader: &impl Loader,
        quest_ids: &str,
        silent: bool,
    ) -> Result<Option<String>, BridgeError> {
        let call_args = vec![Value::String(quest_ids.to_owned()), Value::Bool(silent)];
        let reply = loader.call("quests.load", call_args)?;
        Ok(decode("quests.load", reply)?)
    }
}

pub(crate) mod settings {
    use crate::bridge::{BridgeError, Loader, Value, decode};

    pub(crate) fn enemy_magnet(loader: &impl Loader) -> Result<(), BridgeError> {
        let call_args = vec![];
        let reply = loader.call("settings.enemyMagnet", call_args)?;
        Ok(decode("settings.enemyMagnet", reply)?)
    }

    pub(crate) fn provoke_cell(loader: &impl Loader) -> Result<(), BridgeError> {
        let call_args = vec![];
        let reply = loader.call("settings.provokeCell", call_args)?;
        Ok(decode("settings.provokeCell", reply)?)
    }

    pub(crate) fn refresh(
        loader: &impl Loader,
        infinite_range: bool,
        walk_speed: i32,
        provoke: bool,
        magnet: bool,
    ) -> Result<(), BridgeError> {
        let call_args = vec![
            Value::Bool(infinite_range),
            Value::Number(f64::from(walk_speed)),
            Value::Bool(provoke),
            Value::Bool(magnet),
        ];
        let reply = loader.call("settings.refresh", call_args)?;
        Ok(decode("settings.refresh", reply)?)
    }

    pub(crate) fn reset_custom_guild(loader: &impl Loader) -> Result<(), BridgeError> {
        let call_args = vec![];
        let reply = loader.call("settings.resetCustomGuild", call_args)?;
        Ok(decode("settings.resetCustomGuild", reply)?)
    }

    pub(crate) fn reset_custom_name(loader: &impl Loader) -> Result<(), BridgeError> {
        let call_args = vec![];
        let reply = loader.call("settings.resetCustomName", call_args)?;
        Ok(decode("settings.resetCustomName", reply)?)
    }

    pub(crate) fn set_ads_visible(loader: &impl Loader, visible: bool) -> Result<(), BridgeError> {
        let call_args = vec![Value::Bool(visible)];
        let reply = loader.call("settings.setAdsVisible", call_args)?;
        Ok(decode("settings.setAdsVisible", reply)?)
    }

    pub(crate) fn set_animations_enabled(
        loader: &impl Loader,
        enabled: bool,
    ) -> Result<(), BridgeError> {
        let call_args = vec![Value::Bool(enabled)];
        let reply = loader.call("settings.setAnimationsEnabled", call_args)?;
        Ok(decode("settings.setAnimationsEnabled", reply)?)
    }

    pub(crate) fn set_aura_huds_active(
        loader: &impl Loader,
        active: bool,
    ) -> Result<(), BridgeError> {
        let call_args = vec![Value::Bool(active)];
        let reply = loader.call("settings.setAuraHudsActive", call_args)?;
        Ok(decode("settings.setAuraHudsActive", reply)?)
    }

    pub(crate) fn set_collisions_enabled(
        loader: &impl Loader,
        enabled: bool,
    ) -> Result<(), BridgeError> {
        let call_args = vec![Value::Bool(enabled)];
        let reply = loader.call("settings.setCollisionsEnabled", call_args)?;
        Ok(decode("settings.setCollisionsEnabled", reply)?)
    }

    pub(crate) fn set_custom_guild(loader: &impl Loader, name: &str) -> Result<(), BridgeError> {
        let call_args = vec![Value::String(name.to_owned())];
        let reply = loader.call("settings.setCustomGuild", call_args)?;
        Ok(decode("settings.setCustomGuild", reply)?)
    }

    pub(crate) fn set_custom_name(loader: &impl Loader, name: &str) -> Result<(), BridgeError> {
        let call_args = vec![Value::String(name.to_owned())];
        let reply = loader.call("settings.setCustomName", call_args)?;
        Ok(decode("settings.setCustomName", reply)?)
    }

    pub(crate) fn set_frame_rate(loader: &impl Loader, fps: i32) -> Result<(), BridgeError> {
        let call_args = vec![Value::Number(f64::from(fps))];
        let reply = loader.call("settings.setFrameRate", call_args)?;
        Ok(decode("settings.setFrameRate", reply)?)
    }

    pub(crate) fn set_infinite_range(
        loader: &impl Loader,
        enabled: bool,
    ) -> Result<(), BridgeError> {
        let call_args = vec![Value::Bool(enabled)];
        let reply = loader.call("settings.setInfiniteRange", call_args)?;
        Ok(decode("settings.setInfiniteRange", reply)?)
    }

    pub(crate) fn set_other_players_visible(
        loader: &impl Loader,
        visible: bool,
    ) -> Result<(), BridgeError> {
        let call_args = vec![Value::Bool(visible)];
        let reply = loader.call("settings.setOtherPlayersVisible", call_args)?;
        Ok(decode("settings.setOtherPlayersVisible", reply)?)
    }

    pub(crate) fn set_presenting(loader: &impl Loader, visible: bool) -> Result<(), BridgeError> {
        let call_args = vec![Value::Bool(visible)];
        let reply = loader.call("settings.setPresenting", call_args)?;
        Ok(decode("settings.setPresenting", reply)?)
    }

    pub(crate) fn set_redacted(loader: &impl Loader, enabled: bool) -> Result<(), BridgeError> {
        let call_args = vec![Value::Bool(enabled)];
        let reply = loader.call("settings.setRedacted", call_args)?;
        Ok(decode("settings.setRedacted", reply)?)
    }

    pub(crate) fn set_skip_cutscenes(
        loader: &impl Loader,
        enabled: bool,
    ) -> Result<(), BridgeError> {
        let call_args = vec![Value::Bool(enabled)];
        let reply = loader.call("settings.setSkipCutscenes", call_args)?;
        Ok(decode("settings.setSkipCutscenes", reply)?)
    }

    pub(crate) fn set_stage_frame_rate(loader: &impl Loader, fps: i32) -> Result<(), BridgeError> {
        let call_args = vec![Value::Number(f64::from(fps))];
        let reply = loader.call("settings.setStageFrameRate", call_args)?;
        Ok(decode("settings.setStageFrameRate", reply)?)
    }

    pub(crate) fn set_walk_speed(loader: &impl Loader, speed: i32) -> Result<(), BridgeError> {
        let call_args = vec![Value::Number(f64::from(speed))];
        let reply = loader.call("settings.setWalkSpeed", call_args)?;
        Ok(decode("settings.setWalkSpeed", reply)?)
    }

    pub(crate) fn set_world_visible(
        loader: &impl Loader,
        visible: bool,
    ) -> Result<(), BridgeError> {
        let call_args = vec![Value::Bool(visible)];
        let reply = loader.call("settings.setWorldVisible", call_args)?;
        Ok(decode("settings.setWorldVisible", reply)?)
    }
}

pub(crate) mod shops {
    use crate::bridge::{BridgeError, Loader, Value, decode};

    pub(crate) fn buy(
        loader: &impl Loader,
        selector: Value,
        quantity: Option<i32>,
    ) -> Result<bool, BridgeError> {
        let call_args = vec![selector, Value::Number(f64::from(quantity.unwrap_or(1)))];
        let reply = loader.call("shops.buy", call_args)?;
        Ok(decode("shops.buy", reply)?)
    }

    pub(crate) fn can_buy_item(
        loader: &impl Loader,
        selector: Value,
        quantity: Option<i32>,
    ) -> Result<bool, BridgeError> {
        let call_args = vec![selector, Value::Number(f64::from(quantity.unwrap_or(1)))];
        let reply = loader.call("shops.canBuyItem", call_args)?;
        Ok(decode("shops.canBuyItem", reply)?)
    }

    pub(crate) fn can_enhance(loader: &impl Loader, selector: Value) -> Result<bool, BridgeError> {
        let call_args = vec![selector];
        let reply = loader.call("shops.canEnhance", call_args)?;
        Ok(decode("shops.canEnhance", reply)?)
    }

    pub(crate) fn close(loader: &impl Loader, shop_id: Option<i32>) -> Result<bool, BridgeError> {
        let call_args = vec![Value::Number(f64::from(shop_id.unwrap_or(0)))];
        let reply = loader.call("shops.close", call_args)?;
        Ok(decode("shops.close", reply)?)
    }

    pub(crate) fn enhance(
        loader: &impl Loader,
        selector: Value,
        item_id: i32,
    ) -> Result<bool, BridgeError> {
        let call_args = vec![selector, Value::Number(f64::from(item_id))];
        let reply = loader.call("shops.enhance", call_args)?;
        Ok(decode("shops.enhance", reply)?)
    }

    pub(crate) fn get_item(loader: &impl Loader, selector: Value) -> Result<Value, BridgeError> {
        let call_args = vec![selector];
        let reply = loader.call("shops.getItem", call_args)?;
        Ok(decode("shops.getItem", reply)?)
    }

    pub(crate) fn get_max_buy_quantity(
        loader: &impl Loader,
        selector: Value,
    ) -> Result<i32, BridgeError> {
        let call_args = vec![selector];
        let reply = loader.call("shops.getMaxBuyQuantity", call_args)?;
        Ok(decode("shops.getMaxBuyQuantity", reply)?)
    }

    pub(crate) fn get_shop(loader: &impl Loader) -> Result<Value, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("shops.getShop", call_args)?;
        Ok(decode("shops.getShop", reply)?)
    }

    pub(crate) fn is_open(loader: &impl Loader, shop_id: Option<i32>) -> Result<bool, BridgeError> {
        let call_args = vec![Value::Number(f64::from(shop_id.unwrap_or(0)))];
        let reply = loader.call("shops.isOpen", call_args)?;
        Ok(decode("shops.isOpen", reply)?)
    }

    pub(crate) fn load(loader: &impl Loader, shop_id: i32) -> Result<(), BridgeError> {
        let call_args = vec![Value::Number(f64::from(shop_id))];
        let reply = loader.call("shops.load", call_args)?;
        Ok(decode("shops.load", reply)?)
    }

    pub(crate) fn load_hair_shop(loader: &impl Loader, shop_id: i32) -> Result<(), BridgeError> {
        let call_args = vec![Value::Number(f64::from(shop_id))];
        let reply = loader.call("shops.loadHairShop", call_args)?;
        Ok(decode("shops.loadHairShop", reply)?)
    }

    pub(crate) fn open_armor_customizer(loader: &impl Loader) -> Result<(), BridgeError> {
        let call_args = vec![];
        let reply = loader.call("shops.openArmorCustomizer", call_args)?;
        Ok(decode("shops.openArmorCustomizer", reply)?)
    }

    pub(crate) fn sell(
        loader: &impl Loader,
        selector: Value,
        quantity: Option<i32>,
    ) -> Result<bool, BridgeError> {
        let call_args = vec![selector, Value::Number(f64::from(quantity.unwrap_or(-1)))];
        let reply = loader.call("shops.sell", call_args)?;
        Ok(decode("shops.sell", reply)?)
    }
}

pub(crate) mod skua {
    use crate::bridge::{BridgeError, Loader, Value, decode};

    pub(crate) fn active_quests(loader: &impl Loader) -> Result<Option<String>, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("skua.activeQuests", call_args)?;
        Ok(decode("skua.activeQuests", reply)?)
    }

    pub(crate) fn attack_player(
        loader: &impl Loader,
        name: &str,
    ) -> Result<Option<String>, BridgeError> {
        let call_args = vec![Value::String(name.to_owned())];
        let reply = loader.call("skua.attackPlayer", call_args)?;
        Ok(decode("skua.attackPlayer", reply)?)
    }

    pub(crate) fn available_monsters(loader: &impl Loader) -> Result<Option<String>, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("skua.availableMonsters", call_args)?;
        Ok(decode("skua.availableMonsters", reply)?)
    }

    pub(crate) fn can_use_skill(
        loader: &impl Loader,
        index: i32,
        ignore_target: Option<bool>,
    ) -> Result<Option<String>, BridgeError> {
        let call_args = vec![
            Value::Number(f64::from(index)),
            Value::Bool(ignore_target.unwrap_or(false)),
        ];
        let reply = loader.call("skua.canUseSkill", call_args)?;
        Ok(decode("skua.canUseSkill", reply)?)
    }

    pub(crate) fn cell_players(loader: &impl Loader) -> Result<Option<String>, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("skua.cellPlayers", call_args)?;
        Ok(decode("skua.cellPlayers", reply)?)
    }

    pub(crate) fn completed_quests(loader: &impl Loader) -> Result<Option<String>, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("skua.completedQuests", call_args)?;
        Ok(decode("skua.completedQuests", reply)?)
    }

    pub(crate) fn current_class_candidates(
        loader: &impl Loader,
    ) -> Result<Option<String>, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("skua.currentClassCandidates", call_args)?;
        Ok(decode("skua.currentClassCandidates", reply)?)
    }

    pub(crate) fn current_monsters(loader: &impl Loader) -> Result<Option<String>, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("skua.currentMonsters", call_args)?;
        Ok(decode("skua.currentMonsters", reply)?)
    }

    pub(crate) fn disable_death_ad(loader: &impl Loader, enable: bool) -> Result<(), BridgeError> {
        let call_args = vec![Value::Bool(enable)];
        let reply = loader.call("skua.disableDeathAd", call_args)?;
        Ok(decode("skua.disableDeathAd", reply)?)
    }

    pub(crate) fn drop_ready(
        loader: &impl Loader,
        query: Value,
        present: bool,
    ) -> Result<bool, BridgeError> {
        let call_args = vec![query, Value::Bool(present)];
        let reply = loader.call("skua.dropReady", call_args)?;
        Ok(decode("skua.dropReady", reply)?)
    }

    pub(crate) fn find_added_item(
        loader: &impl Loader,
        item_id: i32,
    ) -> Result<Option<String>, BridgeError> {
        let call_args = vec![Value::Number(f64::from(item_id))];
        let reply = loader.call("skua.findAddedItem", call_args)?;
        Ok(decode("skua.findAddedItem", reply)?)
    }

    pub(crate) fn find_items_by_id(
        loader: &impl Loader,
        path: &str,
        item_id: i32,
    ) -> Result<Option<String>, BridgeError> {
        let call_args = vec![
            Value::String(path.to_owned()),
            Value::Number(f64::from(item_id)),
        ];
        let reply = loader.call("skua.findItemsById", call_args)?;
        Ok(decode("skua.findItemsById", reply)?)
    }

    pub(crate) fn find_items_by_name(
        loader: &impl Loader,
        path: &str,
        name: &str,
    ) -> Result<Option<String>, BridgeError> {
        let call_args = vec![
            Value::String(path.to_owned()),
            Value::String(name.to_owned()),
        ];
        let reply = loader.call("skua.findItemsByName", call_args)?;
        Ok(decode("skua.findItemsByName", reply)?)
    }

    pub(crate) fn free_slots(loader: &impl Loader, kind: &str) -> Result<i32, BridgeError> {
        let call_args = vec![Value::String(kind.to_owned())];
        let reply = loader.call("skua.freeSlots", call_args)?;
        Ok(decode("skua.freeSlots", reply)?)
    }

    pub(crate) fn get_aura_rule_stacks(
        loader: &impl Loader,
        subject: &str,
        aura_name: &str,
    ) -> Result<Option<String>, BridgeError> {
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
    ) -> Result<Option<String>, BridgeError> {
        let call_args = vec![Value::String(subject.to_owned())];
        let reply = loader.call("skua.GetAuraSnapshots", call_args)?;
        Ok(decode("skua.GetAuraSnapshots", reply)?)
    }

    pub(crate) fn get_aura_stacks(
        loader: &impl Loader,
        subject: &str,
        aura_name: &str,
    ) -> Result<i32, BridgeError> {
        let call_args = vec![
            Value::String(subject.to_owned()),
            Value::String(aura_name.to_owned()),
        ];
        let reply = loader.call("skua.getAuraStacks", call_args)?;
        Ok(decode("skua.getAuraStacks", reply)?)
    }

    pub(crate) fn get_auras_value(
        loader: &impl Loader,
        subject: &str,
        aura_name: &str,
    ) -> Result<f64, BridgeError> {
        let call_args = vec![
            Value::String(subject.to_owned()),
            Value::String(aura_name.to_owned()),
        ];
        let reply = loader.call("skua.GetAurasValue", call_args)?;
        Ok(decode("skua.GetAurasValue", reply)?)
    }

    pub(crate) fn get_monster_aura_by_id(
        loader: &impl Loader,
        mon_id: i32,
    ) -> Result<Option<String>, BridgeError> {
        let call_args = vec![Value::Number(f64::from(mon_id))];
        let reply = loader.call("skua.GetMonsterAuraByID", call_args)?;
        Ok(decode("skua.GetMonsterAuraByID", reply)?)
    }

    pub(crate) fn get_monster_aura_by_name(
        loader: &impl Loader,
        monster_name: &str,
    ) -> Result<Option<String>, BridgeError> {
        let call_args = vec![Value::String(monster_name.to_owned())];
        let reply = loader.call("skua.GetMonsterAuraByName", call_args)?;
        Ok(decode("skua.GetMonsterAuraByName", reply)?)
    }

    pub(crate) fn get_monsters(loader: &impl Loader) -> Result<Option<String>, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("skua.getMonsters", call_args)?;
        Ok(decode("skua.getMonsters", reply)?)
    }

    pub(crate) fn get_player_aura(
        loader: &impl Loader,
        player_name: &str,
    ) -> Result<Option<String>, BridgeError> {
        let call_args = vec![Value::String(player_name.to_owned())];
        let reply = loader.call("skua.GetPlayerAura", call_args)?;
        Ok(decode("skua.GetPlayerAura", reply)?)
    }

    pub(crate) fn get_target_monster(loader: &impl Loader) -> Result<Option<String>, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("skua.getTargetMonster", call_args)?;
        Ok(decode("skua.getTargetMonster", reply)?)
    }

    pub(crate) fn get_unmet_purchase_requirements(
        loader: &impl Loader,
        item_id: i32,
        shop_item_id: i32,
        quantity: Option<i32>,
    ) -> Result<Option<String>, BridgeError> {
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
    ) -> Result<Option<String>, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("skua.globalCooldownRemaining", call_args)?;
        Ok(decode("skua.globalCooldownRemaining", reply)?)
    }

    pub(crate) fn has_active_aura(
        loader: &impl Loader,
        subject: &str,
        names: Value,
    ) -> Result<bool, BridgeError> {
        let call_args = vec![Value::String(subject.to_owned()), names];
        let reply = loader.call("skua.hasActiveAura", call_args)?;
        Ok(decode("skua.hasActiveAura", reply)?)
    }

    pub(crate) fn has_any_active_aura(
        loader: &impl Loader,
        subject: &str,
        aura_names: &str,
    ) -> Result<Option<String>, BridgeError> {
        let call_args = vec![
            Value::String(subject.to_owned()),
            Value::String(aura_names.to_owned()),
        ];
        let reply = loader.call("skua.HasAnyActiveAura", call_args)?;
        Ok(decode("skua.HasAnyActiveAura", reply)?)
    }

    pub(crate) fn has_inventory_categories(
        loader: &impl Loader,
    ) -> Result<Option<String>, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("skua.hasInventoryCategories", call_args)?;
        Ok(decode("skua.hasInventoryCategories", reply)?)
    }

    pub(crate) fn has_item(
        loader: &impl Loader,
        name: &str,
        quantity: i32,
        temporary: bool,
    ) -> Result<bool, BridgeError> {
        let call_args = vec![
            Value::String(name.to_owned()),
            Value::Number(f64::from(quantity)),
            Value::Bool(temporary),
        ];
        let reply = loader.call("skua.hasItem", call_args)?;
        Ok(decode("skua.hasItem", reply)?)
    }

    pub(crate) fn has_target(loader: &impl Loader) -> Result<bool, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("skua.hasTarget", call_args)?;
        Ok(decode("skua.hasTarget", reply)?)
    }

    pub(crate) fn house_item_stacks(
        loader: &impl Loader,
        name: &str,
    ) -> Result<Option<String>, BridgeError> {
        let call_args = vec![Value::String(name.to_owned())];
        let reply = loader.call("skua.houseItemStacks", call_args)?;
        Ok(decode("skua.houseItemStacks", reply)?)
    }

    pub(crate) fn inventory_bag_used_slots(loader: &impl Loader) -> Result<i32, BridgeError> {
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
    ) -> Result<Option<String>, BridgeError> {
        let call_args = vec![
            Value::String(item_json.to_owned()),
            Value::Number(f64::from(quantity.unwrap_or(1))),
            Value::Bool(purchase.unwrap_or(false)),
            outgoing_json.map_or(Value::Null, |value| Value::String(value.to_owned())),
        ];
        let reply = loader.call("skua.inventoryHasSpaceFor", call_args)?;
        Ok(decode("skua.inventoryHasSpaceFor", reply)?)
    }

    pub(crate) fn inventory_misc_slots(loader: &impl Loader) -> Result<i32, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("skua.inventoryMiscSlots", call_args)?;
        Ok(decode("skua.inventoryMiscSlots", reply)?)
    }

    pub(crate) fn inventory_misc_used_slots(loader: &impl Loader) -> Result<i32, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("skua.inventoryMiscUsedSlots", call_args)?;
        Ok(decode("skua.inventoryMiscUsedSlots", reply)?)
    }

    pub(crate) fn inventory_pool(
        loader: &impl Loader,
        item_json: &str,
    ) -> Result<Option<String>, BridgeError> {
        let call_args = vec![Value::String(item_json.to_owned())];
        let reply = loader.call("skua.inventoryPool", call_args)?;
        Ok(decode("skua.inventoryPool", reply)?)
    }

    pub(crate) fn is_favorite_item(
        loader: &impl Loader,
        item_id: i32,
    ) -> Result<Option<String>, BridgeError> {
        let call_args = vec![Value::Number(f64::from(item_id))];
        let reply = loader.call("skua.isFavoriteItem", call_args)?;
        Ok(decode("skua.isFavoriteItem", reply)?)
    }

    pub(crate) fn is_kicked(loader: &impl Loader) -> Result<Option<String>, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("skua.isKicked", call_args)?;
        Ok(decode("skua.isKicked", reply)?)
    }

    pub(crate) fn is_logged_in(loader: &impl Loader) -> Result<Option<String>, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("skua.isLoggedIn", call_args)?;
        Ok(decode("skua.isLoggedIn", reply)?)
    }

    pub(crate) fn is_player_loaded(loader: &impl Loader) -> Result<bool, BridgeError> {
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
    ) -> Result<(), BridgeError> {
        let call_args = vec![
            Value::String(cell.to_owned()),
            Value::String(pad.to_owned()),
            Value::Bool(auto_correct.unwrap_or(true)),
            Value::Bool(client_only.unwrap_or(false)),
        ];
        let reply = loader.call("skua.jumpCorrectRoom", call_args)?;
        Ok(decode("skua.jumpCorrectRoom", reply)?)
    }

    pub(crate) fn map_loaded(loader: &impl Loader) -> Result<bool, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("skua.mapLoaded", call_args)?;
        Ok(decode("skua.mapLoaded", reply)?)
    }

    pub(crate) fn map_title(loader: &impl Loader) -> Result<Option<String>, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("skua.mapTitle", call_args)?;
        Ok(decode("skua.mapTitle", reply)?)
    }

    pub(crate) fn monster_death(loader: &impl Loader) -> Result<bool, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("skua.monsterDeath", call_args)?;
        Ok(decode("skua.monsterDeath", reply)?)
    }

    pub(crate) fn monster_spawn_ready(
        loader: &impl Loader,
        query: Value,
    ) -> Result<Value, BridgeError> {
        let call_args = vec![query];
        let reply = loader.call("skua.monsterSpawnReady", call_args)?;
        Ok(decode("skua.monsterSpawnReady", reply)?)
    }

    pub(crate) fn quest_range_ready(
        loader: &impl Loader,
        start_id: i32,
        end_id: i32,
        initial: f64,
    ) -> Result<Value, BridgeError> {
        let call_args = vec![
            Value::Number(f64::from(start_id)),
            Value::Number(f64::from(end_id)),
            Value::Number(initial),
        ];
        let reply = loader.call("skua.questRangeReady", call_args)?;
        Ok(decode("skua.questRangeReady", reply)?)
    }

    pub(crate) fn quest_ready(
        loader: &impl Loader,
        quest_id: i32,
        in_progress: bool,
    ) -> Result<bool, BridgeError> {
        let call_args = vec![Value::Number(f64::from(quest_id)), Value::Bool(in_progress)];
        let reply = loader.call("skua.questReady", call_args)?;
        Ok(decode("skua.questReady", reply)?)
    }

    pub(crate) fn reject_except(
        loader: &impl Loader,
        whitelist: &str,
    ) -> Result<Option<String>, BridgeError> {
        let call_args = vec![Value::String(whitelist.to_owned())];
        let reply = loader.call("skua.rejectExcept", call_args)?;
        Ok(decode("skua.rejectExcept", reply)?)
    }

    pub(crate) fn rest_ready(loader: &impl Loader) -> Result<Value, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("skua.restReady", call_args)?;
        Ok(decode("skua.restReady", reply)?)
    }

    pub(crate) fn self_auras(loader: &impl Loader) -> Result<Option<String>, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("skua.selfAuras", call_args)?;
        Ok(decode("skua.selfAuras", reply)?)
    }

    pub(crate) fn send_client_packet(
        loader: &impl Loader,
        packet: &str,
        r#type: &str,
    ) -> Result<(), BridgeError> {
        let call_args = vec![
            Value::String(packet.to_owned()),
            Value::String(r#type.to_owned()),
        ];
        let reply = loader.call("skua.sendClientPacket", call_args)?;
        Ok(decode("skua.sendClientPacket", reply)?)
    }

    pub(crate) fn skill_turn(
        loader: &impl Loader,
        ignore_target: bool,
    ) -> Result<Value, BridgeError> {
        let call_args = vec![Value::Bool(ignore_target)];
        let reply = loader.call("skua.skillTurn", call_args)?;
        Ok(decode("skua.skillTurn", reply)?)
    }

    pub(crate) fn target_auras(loader: &impl Loader) -> Result<Option<String>, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("skua.targetAuras", call_args)?;
        Ok(decode("skua.targetAuras", reply)?)
    }

    pub(crate) fn untarget_self(loader: &impl Loader) -> Result<(), BridgeError> {
        let call_args = vec![];
        let reply = loader.call("skua.untargetSelf", call_args)?;
        Ok(decode("skua.untargetSelf", reply)?)
    }

    pub(crate) fn walk_to(
        loader: &impl Loader,
        x_pos: i32,
        y_pos: i32,
        walk_speed: i32,
    ) -> Result<(), BridgeError> {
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
    use crate::bridge::{BridgeError, Loader, Value, decode};

    pub(crate) fn get_item(loader: &impl Loader, selector: Value) -> Result<Value, BridgeError> {
        let call_args = vec![selector];
        let reply = loader.call("tempInventory.getItem", call_args)?;
        Ok(decode("tempInventory.getItem", reply)?)
    }

    pub(crate) fn get_items(loader: &impl Loader) -> Result<Value, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("tempInventory.getItems", call_args)?;
        Ok(decode("tempInventory.getItems", reply)?)
    }

    pub(crate) fn get_quantity(loader: &impl Loader, selector: Value) -> Result<i32, BridgeError> {
        let call_args = vec![selector];
        let reply = loader.call("tempInventory.getQuantity", call_args)?;
        Ok(decode("tempInventory.getQuantity", reply)?)
    }
}

pub(crate) mod world {
    use crate::bridge::{BridgeError, Loader, Value, decode};

    pub(crate) fn find_monster(
        loader: &impl Loader,
        selector: Value,
        here: bool,
    ) -> Result<Value, BridgeError> {
        let call_args = vec![selector, Value::Bool(here)];
        let reply = loader.call("world.findMonster", call_args)?;
        Ok(decode("world.findMonster", reply)?)
    }

    pub(crate) fn get_area_id(loader: &impl Loader) -> Result<f64, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("world.getAreaId", call_args)?;
        Ok(decode("world.getAreaId", reply)?)
    }

    pub(crate) fn get_area_name(loader: &impl Loader) -> Result<Option<String>, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("world.getAreaName", call_args)?;
        Ok(decode("world.getAreaName", reply)?)
    }

    pub(crate) fn get_available_monster_map_ids(
        loader: &impl Loader,
        first_only: bool,
    ) -> Result<Value, BridgeError> {
        let call_args = vec![Value::Bool(first_only)];
        let reply = loader.call("world.getAvailableMonsterMapIds", call_args)?;
        Ok(decode("world.getAvailableMonsterMapIds", reply)?)
    }

    pub(crate) fn get_available_monsters_here(
        loader: &impl Loader,
        first: Option<Value>,
    ) -> Result<Value, BridgeError> {
        let call_args = vec![first.unwrap_or(Value::Null)];
        let reply = loader.call("world.getAvailableMonstersHere", call_args)?;
        Ok(decode("world.getAvailableMonstersHere", reply)?)
    }

    pub(crate) fn get_cell_pads(loader: &impl Loader) -> Result<Value, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("world.getCellPads", call_args)?;
        Ok(decode("world.getCellPads", reply)?)
    }

    pub(crate) fn get_cells(loader: &impl Loader) -> Result<Value, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("world.getCells", call_args)?;
        Ok(decode("world.getCells", reply)?)
    }

    pub(crate) fn get_jump_choices(
        loader: &impl Loader,
        include_cells: bool,
    ) -> Result<Value, BridgeError> {
        let call_args = vec![Value::Bool(include_cells)];
        let reply = loader.call("world.getJumpChoices", call_args)?;
        Ok(decode("world.getJumpChoices", reply)?)
    }

    pub(crate) fn get_location(loader: &impl Loader) -> Result<Value, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("world.getLocation", call_args)?;
        Ok(decode("world.getLocation", reply)?)
    }

    pub(crate) fn get_map_item(loader: &impl Loader, item_id: i32) -> Result<(), BridgeError> {
        let call_args = vec![Value::Number(f64::from(item_id))];
        let reply = loader.call("world.getMapItem", call_args)?;
        Ok(decode("world.getMapItem", reply)?)
    }

    pub(crate) fn get_monster(loader: &impl Loader, selector: Value) -> Result<Value, BridgeError> {
        let call_args = vec![selector];
        let reply = loader.call("world.getMonster", call_args)?;
        Ok(decode("world.getMonster", reply)?)
    }

    pub(crate) fn get_monsters(
        loader: &impl Loader,
        cell: Option<&str>,
        query: Option<Value>,
        first_here: Option<&str>,
    ) -> Result<Value, BridgeError> {
        let call_args = vec![
            cell.map_or(Value::Null, |value| Value::String(value.to_owned())),
            query.unwrap_or(Value::Null),
            first_here.map_or(Value::Null, |value| Value::String(value.to_owned())),
        ];
        let reply = loader.call("world.getMonsters", call_args)?;
        Ok(decode("world.getMonsters", reply)?)
    }

    pub(crate) fn get_pending_map_load(
        loader: &impl Loader,
    ) -> Result<Option<String>, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("world.getPendingMapLoad", call_args)?;
        Ok(decode("world.getPendingMapLoad", reply)?)
    }

    pub(crate) fn has_pad(loader: &impl Loader, pad: &str) -> Result<bool, BridgeError> {
        let call_args = vec![Value::String(pad.to_owned())];
        let reply = loader.call("world.hasPad", call_args)?;
        Ok(decode("world.hasPad", reply)?)
    }

    pub(crate) fn is_action_available(
        loader: &impl Loader,
        game_action: crate::bridge::GameAction,
    ) -> Result<bool, BridgeError> {
        let call_args = vec![Value::from(game_action)];
        let reply = loader.call("world.isActionAvailable", call_args)?;
        Ok(decode("world.isActionAvailable", reply)?)
    }

    pub(crate) fn is_cell_ready(
        loader: &impl Loader,
        cell: &str,
        pad: Option<&str>,
    ) -> Result<bool, BridgeError> {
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
    ) -> Result<bool, BridgeError> {
        let call_args = vec![Value::Number(monster_map_id)];
        let reply = loader.call("world.isMonsterAvailable", call_args)?;
        Ok(decode("world.isMonsterAvailable", reply)?)
    }

    pub(crate) fn load_swf(loader: &impl Loader, swf: &str) -> Result<(), BridgeError> {
        let call_args = vec![Value::String(swf.to_owned())];
        let reply = loader.call("world.loadSwf", call_args)?;
        Ok(decode("world.loadSwf", reply)?)
    }

    pub(crate) fn reload(loader: &impl Loader) -> Result<(), BridgeError> {
        let call_args = vec![];
        let reply = loader.call("world.reload", call_args)?;
        Ok(decode("world.reload", reply)?)
    }

    pub(crate) fn request_monster_drops(
        loader: &impl Loader,
        monster_map_id: f64,
    ) -> Result<bool, BridgeError> {
        let call_args = vec![Value::Number(monster_map_id)];
        let reply = loader.call("world.requestMonsterDrops", call_args)?;
        Ok(decode("world.requestMonsterDrops", reply)?)
    }

    pub(crate) fn restore_return_info(
        loader: &impl Loader,
        saved: Value,
    ) -> Result<(), BridgeError> {
        let call_args = vec![saved];
        let reply = loader.call("world.restoreReturnInfo", call_args)?;
        Ok(decode("world.restoreReturnInfo", reply)?)
    }

    pub(crate) fn retry_map_load(
        loader: &impl Loader,
        loader_name: &str,
    ) -> Result<(), BridgeError> {
        let call_args = vec![Value::String(loader_name.to_owned())];
        let reply = loader.call("world.retryMapLoad", call_args)?;
        Ok(decode("world.retryMapLoad", reply)?)
    }

    pub(crate) fn set_spawn_point(
        loader: &impl Loader,
        cell: Option<&str>,
        pad: Option<&str>,
    ) -> Result<(), BridgeError> {
        let call_args = vec![
            cell.map_or(Value::Null, |value| Value::String(value.to_owned())),
            pad.map_or(Value::Null, |value| Value::String(value.to_owned())),
        ];
        let reply = loader.call("world.setSpawnPoint", call_args)?;
        Ok(decode("world.setSpawnPoint", reply)?)
    }

    pub(crate) fn take_return_info(loader: &impl Loader) -> Result<Value, BridgeError> {
        let call_args = vec![];
        let reply = loader.call("world.takeReturnInfo", call_args)?;
        Ok(decode("world.takeReturnInfo", reply)?)
    }
}
