// AUTO-GENERATED FILE. DO NOT EDIT.
#![allow(dead_code)]

use super::{BridgeError, DecodeError, Value, arg, decode};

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

pub(crate) trait AuthBackend {
    fn connect_to(&self, server: String) -> Result<Value, BridgeError>;
    fn get_connection_dialog(&self) -> Result<Option<String>, BridgeError>;
    fn get_current_server(&self) -> Result<Option<String>, BridgeError>;
    fn get_kick_seconds(&self) -> Result<f64, BridgeError>;
    fn get_password(&self) -> Result<Option<String>, BridgeError>;
    fn get_servers(&self) -> Result<Value, BridgeError>;
    fn get_username(&self) -> Result<Option<String>, BridgeError>;
    fn is_logged_in(&self) -> Result<bool, BridgeError>;
    fn is_server_selection_shown(&self) -> Result<bool, BridgeError>;
    fn is_temporarily_kicked(&self) -> Result<bool, BridgeError>;
    fn login(&self, username: String, password: String) -> Result<(), BridgeError>;
    fn logout(&self) -> Result<(), BridgeError>;
}
pub(crate) trait BankBackend {
    fn deposit(&self, selector: Value) -> Result<bool, BridgeError>;
    fn get_available_slots(&self) -> Result<i32, BridgeError>;
    fn get_boost_candidates(&self) -> Result<Value, BridgeError>;
    fn get_item(&self, selector: Value) -> Result<Value, BridgeError>;
    fn get_items(&self) -> Result<Value, BridgeError>;
    fn get_slots(&self) -> Result<i32, BridgeError>;
    fn get_used_slots(&self) -> Result<i32, BridgeError>;
    fn is_loaded(&self) -> Result<bool, BridgeError>;
    fn is_open(&self) -> Result<bool, BridgeError>;
    fn load_items(&self) -> Result<(), BridgeError>;
    fn open(&self) -> Result<bool, BridgeError>;
    fn swap(&self, inventory_selector: Value, bank_selector: Value) -> Result<bool, BridgeError>;
    fn withdraw(&self, selector: Value) -> Result<bool, BridgeError>;
}
pub(crate) trait CombatBackend {
    fn attack_monster(&self, selector: Value) -> Result<bool, BridgeError>;
    fn cancel_auto_attack(&self) -> Result<(), BridgeError>;
    fn cancel_target(&self) -> Result<(), BridgeError>;
    fn can_use_skill(&self, index: i32) -> Result<bool, BridgeError>;
    fn cast_consumable_on_monster(
        &self,
        selector: Value,
        expected_item_id: i32,
    ) -> Result<Value, BridgeError>;
    fn engage_monster(
        &self,
        cell: String,
        monster_map_id: f64,
        first_attack: bool,
        player_auras: bool,
        target_auras: bool,
        allies: bool,
        skill_mask: i32,
    ) -> Result<Value, BridgeError>;
    fn get_consumable_skill_item(&self) -> Result<Value, BridgeError>;
    fn get_skill_cooldown_remaining(&self, index: i32) -> Result<i32, BridgeError>;
    fn get_snapshot(
        &self,
        player_auras: bool,
        target_auras: bool,
        include_allies: bool,
        skill_mask: i32,
    ) -> Result<Value, BridgeError>;
    fn get_target(&self) -> Result<Value, BridgeError>;
    fn has_target(&self) -> Result<bool, BridgeError>;
    fn use_skill(
        &self,
        index: String,
        selector: Option<Value>,
        force: bool,
    ) -> Result<bool, BridgeError>;
}
pub(crate) trait DropsBackend {
    fn accept(&self, selector: Value) -> Result<i32, BridgeError>;
    fn contains(&self, selector: Value, quantity: i32) -> Result<bool, BridgeError>;
    fn get_item(&self, selector: Value) -> Result<Value, BridgeError>;
    fn get_items(&self) -> Result<Value, BridgeError>;
    fn is_using_custom_drops(&self) -> Result<bool, BridgeError>;
    fn reject(&self, selector: Value) -> Result<bool, BridgeError>;
    fn toggle_ui(&self) -> Result<(), BridgeError>;
}
pub(crate) trait FlashBackend {
    fn call_game_function(
        &self,
        path: String,
        args: Vec<Value>,
    ) -> Result<Option<String>, BridgeError>;
    fn call_game_function0(&self, path: String) -> Result<Option<String>, BridgeError>;
    fn get_array_object(&self, path: String, index: i32) -> Result<Option<String>, BridgeError>;
    fn get_game_object(&self, path: String) -> Result<Option<String>, BridgeError>;
    fn get_game_object_key(&self, path: String, key: String)
    -> Result<Option<String>, BridgeError>;
    fn get_game_object_s(&self, path: String) -> Result<Option<String>, BridgeError>;
    fn is_null(&self, path: String) -> Result<bool, BridgeError>;
    fn select_array_objects(
        &self,
        path: String,
        selector: String,
    ) -> Result<Option<String>, BridgeError>;
    fn set_array_object(&self, path: String, index: i32, value: Value) -> Result<(), BridgeError>;
    fn set_game_object(&self, path: String, value: Value) -> Result<(), BridgeError>;
    fn set_game_object_key(
        &self,
        path: String,
        key: String,
        value: Value,
    ) -> Result<(), BridgeError>;
}
pub(crate) trait HouseBackend {
    fn get_available_slots(&self) -> Result<i32, BridgeError>;
    fn get_item(&self, selector: Value) -> Result<Value, BridgeError>;
    fn get_items(&self) -> Result<Value, BridgeError>;
    fn get_quantity(&self, selector: Value) -> Result<i32, BridgeError>;
    fn get_slots(&self) -> Result<i32, BridgeError>;
    fn get_used_slots(&self) -> Result<i32, BridgeError>;
    fn is_own(&self) -> Result<bool, BridgeError>;
}
pub(crate) trait InventoryBackend {
    fn best_enhanced_item(&self, wanted: Value) -> Result<i32, BridgeError>;
    fn equip(&self, selector: Value) -> Result<bool, BridgeError>;
    fn get_available_slots(&self, pool: String) -> Result<i32, BridgeError>;
    fn get_boost_candidates(&self) -> Result<Value, BridgeError>;
    fn get_item(&self, selector: Value) -> Result<Value, BridgeError>;
    fn get_items(&self) -> Result<Value, BridgeError>;
    fn get_quantity(&self, selector: Value) -> Result<i32, BridgeError>;
    fn get_slots(&self) -> Result<i32, BridgeError>;
    fn get_used_slots(&self, pool: String) -> Result<i32, BridgeError>;
    fn has_item(&self, selector: Value) -> Result<bool, BridgeError>;
    fn is_equipped(&self, selector: Value) -> Result<bool, BridgeError>;
    fn unequip(&self, selector: Value) -> Result<bool, BridgeError>;
    fn r#use(&self, selector: Value) -> Result<bool, BridgeError>;
    fn wear(&self, selector: Value) -> Result<bool, BridgeError>;
}
pub(crate) trait ItemsBackend {
    fn get_enhancement_patterns(&self) -> Result<Value, BridgeError>;
    fn held(&self, selector: Value) -> Result<Value, BridgeError>;
    fn holdings(&self, ids: Value) -> Result<Value, BridgeError>;
    fn locate(&self, selector: Value) -> Result<Value, BridgeError>;
}
pub(crate) trait OutfitsBackend {
    fn equip(&self, name: String, keep_colors: bool) -> Result<bool, BridgeError>;
    fn get(&self, name: String) -> Result<Value, BridgeError>;
    fn get_names(&self) -> Result<Value, BridgeError>;
    fn is_equipped(&self, item_ids: Value) -> Result<bool, BridgeError>;
    fn wear(&self, name: String, keep_colors: bool) -> Result<bool, BridgeError>;
}
pub(crate) trait PacketsBackend {
    fn send_to_client(&self, packet: String, r#type: String) -> Result<(), BridgeError>;
    fn send_to_server(&self, packet: String) -> Result<(), BridgeError>;
    fn set_server_lines(&self, enabled: bool) -> Result<(), BridgeError>;
}
pub(crate) trait PlayerBackend {
    fn get_acs(&self) -> Result<i32, BridgeError>;
    fn get_aura(&self, name: String) -> Result<Value, BridgeError>;
    fn get_auras(&self) -> Result<Value, BridgeError>;
    fn get_avatar_state(&self) -> Result<Value, BridgeError>;
    fn get_cell(&self) -> Result<Option<String>, BridgeError>;
    fn get_char_id(&self) -> Result<i32, BridgeError>;
    fn get_class_name(&self) -> Result<Option<String>, BridgeError>;
    fn get_data(&self) -> Result<Value, BridgeError>;
    fn get_faction(&self, query: Value) -> Result<Value, BridgeError>;
    fn get_faction_rank(&self, query: Value) -> Result<i32, BridgeError>;
    fn get_faction_rep(&self, query: Value) -> Result<i32, BridgeError>;
    fn get_factions(&self) -> Result<Value, BridgeError>;
    fn get_gender(&self) -> Result<Option<String>, BridgeError>;
    fn get_gold(&self) -> Result<i32, BridgeError>;
    fn get_hp(&self) -> Result<i32, BridgeError>;
    fn get_level(&self) -> Result<i32, BridgeError>;
    fn get_map(&self) -> Result<Option<String>, BridgeError>;
    fn get_max_hp(&self) -> Result<i32, BridgeError>;
    fn get_max_mp(&self) -> Result<i32, BridgeError>;
    fn get_mp(&self) -> Result<i32, BridgeError>;
    fn get_pad(&self) -> Result<Option<String>, BridgeError>;
    fn get_position(&self) -> Result<Value, BridgeError>;
    fn get_readiness(&self) -> Result<i32, BridgeError>;
    fn get_user_id(&self) -> Result<i32, BridgeError>;
    fn go_to_player(&self, name: String) -> Result<Option<String>, BridgeError>;
    fn has_active_boost(&self, boost_type: String) -> Result<bool, BridgeError>;
    fn has_aura(&self, name: String) -> Result<bool, BridgeError>;
    fn has_avatar(&self) -> Result<bool, BridgeError>;
    fn is_afk(&self) -> Result<bool, BridgeError>;
    fn is_alive(&self) -> Result<bool, BridgeError>;
    fn is_fully_rested(&self) -> Result<Value, BridgeError>;
    fn is_in_game_at(&self, cell: Option<String>) -> Result<bool, BridgeError>;
    fn is_member(&self) -> Result<bool, BridgeError>;
    fn join_map(&self, map: String, cell: String, pad: String) -> Result<(), BridgeError>;
    fn jump(&self, cell: String, pad: String) -> Result<(), BridgeError>;
    fn jump_local(&self, cell: String, pad: String) -> Result<(), BridgeError>;
    fn rest(&self) -> Result<bool, BridgeError>;
    fn walk_to(&self, x: i32, y: i32, walk_speed: f64) -> Result<bool, BridgeError>;
}
pub(crate) trait PlayersBackend {
    fn get(&self, username: String) -> Result<Value, BridgeError>;
    fn get_all(&self) -> Result<Value, BridgeError>;
}
pub(crate) trait QuestsBackend {
    fn abandon(&self, quest_id: i32) -> Result<bool, BridgeError>;
    fn accept(&self, quest_id: i32) -> Result<bool, BridgeError>;
    fn can_complete(&self, quest_id: i32) -> Result<bool, BridgeError>;
    fn complete(
        &self,
        quest_id: i32,
        turn_ins: i32,
        reward_item_id: i32,
    ) -> Result<bool, BridgeError>;
    fn complete_max(
        &self,
        quest_id: i32,
        reward_item_id: i32,
    ) -> Result<Option<String>, BridgeError>;
    fn fake_complete(&self, quest_id: i32) -> Result<bool, BridgeError>;
    fn get(&self, quest_id: i32) -> Result<Value, BridgeError>;
    fn get_accepted(&self) -> Result<Value, BridgeError>;
    fn get_drop_names(
        &self,
        quest_ids: Value,
        include_rewards: bool,
        include_requirements: bool,
    ) -> Result<Value, BridgeError>;
    fn get_eligibility(&self, quest_ids: Value) -> Result<Value, BridgeError>;
    fn get_history(&self, quest_id: i32) -> Result<Value, BridgeError>;
    fn get_loaded(&self) -> Result<Value, BridgeError>;
    fn get_max_turn_ins(&self, quest_id: i32) -> Result<i32, BridgeError>;
    fn get_presence(&self, quest_ids: Value) -> Result<Value, BridgeError>;
    fn is_available(&self, quest_id: i32) -> Result<bool, BridgeError>;
    fn is_in_progress(&self, quest_id: i32) -> Result<bool, BridgeError>;
    fn load(&self, quest_ids: String, silent: bool) -> Result<Option<String>, BridgeError>;
}
pub(crate) trait SettingsBackend {
    fn enemy_magnet(&self) -> Result<(), BridgeError>;
    fn provoke_cell(&self) -> Result<(), BridgeError>;
    fn refresh(
        &self,
        infinite_range: bool,
        walk_speed: i32,
        provoke: bool,
        magnet: bool,
    ) -> Result<(), BridgeError>;
    fn reset_custom_guild(&self) -> Result<(), BridgeError>;
    fn reset_custom_name(&self) -> Result<(), BridgeError>;
    fn set_ads_visible(&self, visible: bool) -> Result<(), BridgeError>;
    fn set_animations_enabled(&self, enabled: bool) -> Result<(), BridgeError>;
    fn set_aura_huds_active(&self, active: bool) -> Result<(), BridgeError>;
    fn set_collisions_enabled(&self, enabled: bool) -> Result<(), BridgeError>;
    fn set_custom_guild(&self, name: String) -> Result<(), BridgeError>;
    fn set_custom_name(&self, name: String) -> Result<(), BridgeError>;
    fn set_frame_rate(&self, fps: i32) -> Result<(), BridgeError>;
    fn set_infinite_range(&self, enabled: bool) -> Result<(), BridgeError>;
    fn set_other_players_visible(&self, visible: bool) -> Result<(), BridgeError>;
    fn set_presenting(&self, visible: bool) -> Result<(), BridgeError>;
    fn set_redacted(&self, enabled: bool) -> Result<(), BridgeError>;
    fn set_skip_cutscenes(&self, enabled: bool) -> Result<(), BridgeError>;
    fn set_stage_frame_rate(&self, fps: i32) -> Result<(), BridgeError>;
    fn set_walk_speed(&self, speed: i32) -> Result<(), BridgeError>;
    fn set_world_visible(&self, visible: bool) -> Result<(), BridgeError>;
}
pub(crate) trait ShopsBackend {
    fn buy(&self, selector: Value, quantity: i32) -> Result<bool, BridgeError>;
    fn can_buy_item(&self, selector: Value, quantity: i32) -> Result<bool, BridgeError>;
    fn can_enhance(&self, selector: Value) -> Result<bool, BridgeError>;
    fn close(&self, shop_id: i32) -> Result<bool, BridgeError>;
    fn enhance(&self, selector: Value, item_id: i32) -> Result<bool, BridgeError>;
    fn get_item(&self, selector: Value) -> Result<Value, BridgeError>;
    fn get_max_buy_quantity(&self, selector: Value) -> Result<i32, BridgeError>;
    fn get_shop(&self) -> Result<Value, BridgeError>;
    fn is_open(&self, shop_id: i32) -> Result<bool, BridgeError>;
    fn load(&self, shop_id: i32) -> Result<(), BridgeError>;
    fn load_hair_shop(&self, shop_id: i32) -> Result<(), BridgeError>;
    fn open_armor_customizer(&self) -> Result<(), BridgeError>;
    fn sell(&self, selector: Value, quantity: i32) -> Result<bool, BridgeError>;
}
pub(crate) trait SkuaBackend {
    fn active_quests(&self) -> Result<Option<String>, BridgeError>;
    fn attack_player(&self, name: String) -> Result<Option<String>, BridgeError>;
    fn available_monsters(&self) -> Result<Option<String>, BridgeError>;
    fn can_use_skill(&self, index: i32, ignore_target: bool)
    -> Result<Option<String>, BridgeError>;
    fn cell_players(&self) -> Result<Option<String>, BridgeError>;
    fn completed_quests(&self) -> Result<Option<String>, BridgeError>;
    fn current_class_candidates(&self) -> Result<Option<String>, BridgeError>;
    fn current_monsters(&self) -> Result<Option<String>, BridgeError>;
    fn disable_death_ad(&self, enable: bool) -> Result<(), BridgeError>;
    fn drop_ready(&self, query: Value, present: bool) -> Result<bool, BridgeError>;
    fn find_added_item(&self, item_id: i32) -> Result<Option<String>, BridgeError>;
    fn find_items_by_id(&self, path: String, item_id: i32) -> Result<Option<String>, BridgeError>;
    fn find_items_by_name(&self, path: String, name: String)
    -> Result<Option<String>, BridgeError>;
    fn free_slots(&self, kind: String) -> Result<i32, BridgeError>;
    fn get_aura_rule_stacks(
        &self,
        subject: String,
        aura_name: String,
    ) -> Result<Option<String>, BridgeError>;
    fn get_aura_snapshots(&self, subject: String) -> Result<Option<String>, BridgeError>;
    fn get_aura_stacks(&self, subject: String, aura_name: String) -> Result<i32, BridgeError>;
    fn get_auras_value(&self, subject: String, aura_name: String) -> Result<f64, BridgeError>;
    fn get_monster_aura_by_id(&self, mon_id: i32) -> Result<Option<String>, BridgeError>;
    fn get_monster_aura_by_name(&self, monster_name: String)
    -> Result<Option<String>, BridgeError>;
    fn get_monsters(&self) -> Result<Option<String>, BridgeError>;
    fn get_player_aura(&self, player_name: String) -> Result<Option<String>, BridgeError>;
    fn get_target_monster(&self) -> Result<Option<String>, BridgeError>;
    fn get_unmet_purchase_requirements(
        &self,
        item_id: i32,
        shop_item_id: i32,
        quantity: i32,
    ) -> Result<Option<String>, BridgeError>;
    fn global_cooldown_remaining(&self) -> Result<Option<String>, BridgeError>;
    fn has_active_aura(&self, subject: String, names: Value) -> Result<bool, BridgeError>;
    fn has_any_active_aura(
        &self,
        subject: String,
        aura_names: String,
    ) -> Result<Option<String>, BridgeError>;
    fn has_inventory_categories(&self) -> Result<Option<String>, BridgeError>;
    fn has_item(&self, name: String, quantity: i32, temporary: bool) -> Result<bool, BridgeError>;
    fn has_target(&self) -> Result<bool, BridgeError>;
    fn house_item_stacks(&self, name: String) -> Result<Option<String>, BridgeError>;
    fn inventory_bag_used_slots(&self) -> Result<i32, BridgeError>;
    fn inventory_has_space_for(
        &self,
        item_json: String,
        quantity: i32,
        purchase: bool,
        outgoing_json: Option<String>,
    ) -> Result<Option<String>, BridgeError>;
    fn inventory_misc_slots(&self) -> Result<i32, BridgeError>;
    fn inventory_misc_used_slots(&self) -> Result<i32, BridgeError>;
    fn inventory_pool(&self, item_json: String) -> Result<Option<String>, BridgeError>;
    fn is_favorite_item(&self, item_id: i32) -> Result<Option<String>, BridgeError>;
    fn is_kicked(&self) -> Result<Option<String>, BridgeError>;
    fn is_logged_in(&self) -> Result<Option<String>, BridgeError>;
    fn is_player_loaded(&self) -> Result<bool, BridgeError>;
    fn jump_correct_room(
        &self,
        cell: String,
        pad: String,
        auto_correct: bool,
        client_only: bool,
    ) -> Result<(), BridgeError>;
    fn map_loaded(&self) -> Result<bool, BridgeError>;
    fn map_title(&self) -> Result<Option<String>, BridgeError>;
    fn monster_death(&self) -> Result<bool, BridgeError>;
    fn monster_spawn_ready(&self, query: Value) -> Result<Value, BridgeError>;
    fn quest_range_ready(
        &self,
        start_id: i32,
        end_id: i32,
        initial: f64,
    ) -> Result<Value, BridgeError>;
    fn quest_ready(&self, quest_id: i32, in_progress: bool) -> Result<bool, BridgeError>;
    fn reject_except(&self, whitelist: String) -> Result<Option<String>, BridgeError>;
    fn rest_ready(&self) -> Result<Value, BridgeError>;
    fn self_auras(&self) -> Result<Option<String>, BridgeError>;
    fn send_client_packet(&self, packet: String, r#type: String) -> Result<(), BridgeError>;
    fn skill_turn(&self, ignore_target: bool) -> Result<Value, BridgeError>;
    fn target_auras(&self) -> Result<Option<String>, BridgeError>;
    fn untarget_self(&self) -> Result<(), BridgeError>;
    fn walk_to(&self, x_pos: i32, y_pos: i32, walk_speed: i32) -> Result<(), BridgeError>;
}
pub(crate) trait TempInventoryBackend {
    fn get_item(&self, selector: Value) -> Result<Value, BridgeError>;
    fn get_items(&self) -> Result<Value, BridgeError>;
    fn get_quantity(&self, selector: Value) -> Result<i32, BridgeError>;
}
pub(crate) trait WorldBackend {
    fn find_monster(&self, selector: Value, here: bool) -> Result<Value, BridgeError>;
    fn get_area_id(&self) -> Result<f64, BridgeError>;
    fn get_area_name(&self) -> Result<Option<String>, BridgeError>;
    fn get_available_monster_map_ids(&self, first_only: bool) -> Result<Value, BridgeError>;
    fn get_available_monsters_here(&self, first: Option<Value>) -> Result<Value, BridgeError>;
    fn get_cell_pads(&self) -> Result<Value, BridgeError>;
    fn get_cells(&self) -> Result<Value, BridgeError>;
    fn get_jump_choices(&self, include_cells: bool) -> Result<Value, BridgeError>;
    fn get_location(&self) -> Result<Value, BridgeError>;
    fn get_map_item(&self, item_id: i32) -> Result<(), BridgeError>;
    fn get_monster(&self, selector: Value) -> Result<Value, BridgeError>;
    fn get_monsters(
        &self,
        cell: Option<String>,
        query: Option<Value>,
        first_here: Option<String>,
    ) -> Result<Value, BridgeError>;
    fn get_pending_map_load(&self) -> Result<Option<String>, BridgeError>;
    fn has_pad(&self, pad: String) -> Result<bool, BridgeError>;
    fn is_action_available(
        &self,
        game_action: crate::bridge::GameAction,
    ) -> Result<bool, BridgeError>;
    fn is_cell_ready(&self, cell: String, pad: Option<String>) -> Result<bool, BridgeError>;
    fn is_monster_available(&self, monster_map_id: f64) -> Result<bool, BridgeError>;
    fn load_swf(&self, swf: String) -> Result<(), BridgeError>;
    fn reload(&self) -> Result<(), BridgeError>;
    fn request_monster_drops(&self, monster_map_id: f64) -> Result<bool, BridgeError>;
    fn restore_return_info(&self, saved: Value) -> Result<(), BridgeError>;
    fn retry_map_load(&self, loader_name: String) -> Result<(), BridgeError>;
    fn set_spawn_point(&self, cell: Option<String>, pad: Option<String>)
    -> Result<(), BridgeError>;
    fn take_return_info(&self) -> Result<Value, BridgeError>;
}
pub(crate) trait Backend:
    AuthBackend
    + BankBackend
    + CombatBackend
    + DropsBackend
    + FlashBackend
    + HouseBackend
    + InventoryBackend
    + ItemsBackend
    + OutfitsBackend
    + PacketsBackend
    + PlayerBackend
    + PlayersBackend
    + QuestsBackend
    + SettingsBackend
    + ShopsBackend
    + SkuaBackend
    + TempInventoryBackend
    + WorldBackend
{
}
impl<
    T: AuthBackend
        + BankBackend
        + CombatBackend
        + DropsBackend
        + FlashBackend
        + HouseBackend
        + InventoryBackend
        + ItemsBackend
        + OutfitsBackend
        + PacketsBackend
        + PlayerBackend
        + PlayersBackend
        + QuestsBackend
        + SettingsBackend
        + ShopsBackend
        + SkuaBackend
        + TempInventoryBackend
        + WorldBackend,
> Backend for T
{
}
pub(crate) fn dispatch(
    backend: &impl Backend,
    callback: &'static str,
    args: Vec<Value>,
) -> Result<Value, BridgeError> {
    let mut args = super::decode::Arguments::new(callback, args);
    Ok(match callback {
        "auth.connectTo" => AuthBackend::connect_to(backend, args.take()?)?,
        "auth.getConnectionDialog" => {
            AuthBackend::get_connection_dialog(backend)?.map_or(Value::Null, Value::String)
        }
        "auth.getCurrentServer" => {
            AuthBackend::get_current_server(backend)?.map_or(Value::Null, Value::String)
        }
        "auth.getKickSeconds" => Value::Number(AuthBackend::get_kick_seconds(backend)?),
        "auth.getPassword" => {
            AuthBackend::get_password(backend)?.map_or(Value::Null, Value::String)
        }
        "auth.getServers" => AuthBackend::get_servers(backend)?,
        "auth.getUsername" => {
            AuthBackend::get_username(backend)?.map_or(Value::Null, Value::String)
        }
        "auth.isLoggedIn" => Value::Bool(AuthBackend::is_logged_in(backend)?),
        "auth.isServerSelectionShown" => {
            Value::Bool(AuthBackend::is_server_selection_shown(backend)?)
        }
        "auth.isTemporarilyKicked" => Value::Bool(AuthBackend::is_temporarily_kicked(backend)?),
        "auth.login" => {
            AuthBackend::login(backend, args.take()?, args.take()?)?;
            Value::Undefined
        }
        "auth.logout" => {
            AuthBackend::logout(backend)?;
            Value::Undefined
        }
        "bank.deposit" => Value::Bool(BankBackend::deposit(backend, args.take()?)?),
        "bank.getAvailableSlots" => {
            Value::Number(f64::from(BankBackend::get_available_slots(backend)?))
        }
        "bank.getBoostCandidates" => BankBackend::get_boost_candidates(backend)?,
        "bank.getItem" => BankBackend::get_item(backend, args.take()?)?,
        "bank.getItems" => BankBackend::get_items(backend)?,
        "bank.getSlots" => Value::Number(f64::from(BankBackend::get_slots(backend)?)),
        "bank.getUsedSlots" => Value::Number(f64::from(BankBackend::get_used_slots(backend)?)),
        "bank.isLoaded" => Value::Bool(BankBackend::is_loaded(backend)?),
        "bank.isOpen" => Value::Bool(BankBackend::is_open(backend)?),
        "bank.loadItems" => {
            BankBackend::load_items(backend)?;
            Value::Undefined
        }
        "bank.open" => Value::Bool(BankBackend::open(backend)?),
        "bank.swap" => Value::Bool(BankBackend::swap(backend, args.take()?, args.take()?)?),
        "bank.withdraw" => Value::Bool(BankBackend::withdraw(backend, args.take()?)?),
        "combat.attackMonster" => {
            Value::Bool(CombatBackend::attack_monster(backend, args.take()?)?)
        }
        "combat.cancelAutoAttack" => {
            CombatBackend::cancel_auto_attack(backend)?;
            Value::Undefined
        }
        "combat.cancelTarget" => {
            CombatBackend::cancel_target(backend)?;
            Value::Undefined
        }
        "combat.canUseSkill" => Value::Bool(CombatBackend::can_use_skill(backend, args.take()?)?),
        "combat.castConsumableOnMonster" => {
            CombatBackend::cast_consumable_on_monster(backend, args.take()?, args.take()?)?
        }
        "combat.engageMonster" => CombatBackend::engage_monster(
            backend,
            args.take()?,
            args.take()?,
            args.take()?,
            args.take()?,
            args.take()?,
            args.take()?,
            args.take()?,
        )?,
        "combat.getConsumableSkillItem" => CombatBackend::get_consumable_skill_item(backend)?,
        "combat.getSkillCooldownRemaining" => Value::Number(f64::from(
            CombatBackend::get_skill_cooldown_remaining(backend, args.take()?)?,
        )),
        "combat.getSnapshot" => CombatBackend::get_snapshot(
            backend,
            args.take()?,
            args.take()?,
            args.take()?,
            args.take()?,
        )?,
        "combat.getTarget" => CombatBackend::get_target(backend)?,
        "combat.hasTarget" => Value::Bool(CombatBackend::has_target(backend)?),
        "combat.useSkill" => Value::Bool(CombatBackend::use_skill(
            backend,
            args.take()?,
            args.nullable()?,
            args.or_else(|| false)?,
        )?),
        "drops.accept" => Value::Number(f64::from(DropsBackend::accept(backend, args.take()?)?)),
        "drops.contains" => {
            Value::Bool(DropsBackend::contains(backend, args.take()?, args.take()?)?)
        }
        "drops.getItem" => DropsBackend::get_item(backend, args.take()?)?,
        "drops.getItems" => DropsBackend::get_items(backend)?,
        "drops.isUsingCustomDrops" => Value::Bool(DropsBackend::is_using_custom_drops(backend)?),
        "drops.reject" => Value::Bool(DropsBackend::reject(backend, args.take()?)?),
        "drops.toggleUi" => {
            DropsBackend::toggle_ui(backend)?;
            Value::Undefined
        }
        "extras.setAuraTextEnabled"
        | "extras.setBankSearchEnabled"
        | "extras.setChatRecallEnabled"
        | "extras.setCopyMenusEnabled"
        | "extras.setDamageTextEnabled"
        | "extras.setHideMusicButtonEnabled"
        | "extras.setPercentagesEnabled"
        | "extras.setTimersEnabled" => return Err(BridgeError::Unsupported(callback)),
        "flash.callGameFunction" => {
            FlashBackend::call_game_function(backend, args.take()?, args.values.collect())?
                .map_or(Value::Null, Value::String)
        }
        "flash.callGameFunction0" => FlashBackend::call_game_function0(backend, args.take()?)?
            .map_or(Value::Null, Value::String),
        "flash.getArrayObject" => {
            FlashBackend::get_array_object(backend, args.take()?, args.take()?)?
                .map_or(Value::Null, Value::String)
        }
        "flash.getGameObject" => {
            FlashBackend::get_game_object(backend, args.take()?)?.map_or(Value::Null, Value::String)
        }
        "flash.getGameObjectKey" => {
            FlashBackend::get_game_object_key(backend, args.take()?, args.take()?)?
                .map_or(Value::Null, Value::String)
        }
        "flash.getGameObjectS" => FlashBackend::get_game_object_s(backend, args.take()?)?
            .map_or(Value::Null, Value::String),
        "flash.isNull" => Value::Bool(FlashBackend::is_null(backend, args.take()?)?),
        "flash.selectArrayObjects" => {
            FlashBackend::select_array_objects(backend, args.take()?, args.take()?)?
                .map_or(Value::Null, Value::String)
        }
        "flash.setArrayObject" => {
            FlashBackend::set_array_object(backend, args.take()?, args.take()?, args.take()?)?;
            Value::Undefined
        }
        "flash.setGameObject" => {
            FlashBackend::set_game_object(backend, args.take()?, args.take()?)?;
            Value::Undefined
        }
        "flash.setGameObjectKey" => {
            FlashBackend::set_game_object_key(backend, args.take()?, args.take()?, args.take()?)?;
            Value::Undefined
        }
        "house.getAvailableSlots" => {
            Value::Number(f64::from(HouseBackend::get_available_slots(backend)?))
        }
        "house.getItem" => HouseBackend::get_item(backend, args.take()?)?,
        "house.getItems" => HouseBackend::get_items(backend)?,
        "house.getQuantity" => Value::Number(f64::from(HouseBackend::get_quantity(
            backend,
            args.take()?,
        )?)),
        "house.getSlots" => Value::Number(f64::from(HouseBackend::get_slots(backend)?)),
        "house.getUsedSlots" => Value::Number(f64::from(HouseBackend::get_used_slots(backend)?)),
        "house.isOwn" => Value::Bool(HouseBackend::is_own(backend)?),
        "inventory.bestEnhancedItem" => Value::Number(f64::from(
            InventoryBackend::best_enhanced_item(backend, args.take()?)?,
        )),
        "inventory.equip" => Value::Bool(InventoryBackend::equip(backend, args.take()?)?),
        "inventory.getAvailableSlots" => Value::Number(f64::from(
            InventoryBackend::get_available_slots(backend, args.take()?)?,
        )),
        "inventory.getBoostCandidates" => InventoryBackend::get_boost_candidates(backend)?,
        "inventory.getItem" => InventoryBackend::get_item(backend, args.take()?)?,
        "inventory.getItems" => InventoryBackend::get_items(backend)?,
        "inventory.getQuantity" => Value::Number(f64::from(InventoryBackend::get_quantity(
            backend,
            args.take()?,
        )?)),
        "inventory.getSlots" => Value::Number(f64::from(InventoryBackend::get_slots(backend)?)),
        "inventory.getUsedSlots" => Value::Number(f64::from(InventoryBackend::get_used_slots(
            backend,
            args.take()?,
        )?)),
        "inventory.hasItem" => Value::Bool(InventoryBackend::has_item(backend, args.take()?)?),
        "inventory.isEquipped" => {
            Value::Bool(InventoryBackend::is_equipped(backend, args.take()?)?)
        }
        "inventory.unequip" => Value::Bool(InventoryBackend::unequip(backend, args.take()?)?),
        "inventory.use" => Value::Bool(InventoryBackend::r#use(backend, args.take()?)?),
        "inventory.wear" => Value::Bool(InventoryBackend::wear(backend, args.take()?)?),
        "items.getEnhancementPatterns" => ItemsBackend::get_enhancement_patterns(backend)?,
        "items.held" => ItemsBackend::held(backend, args.take()?)?,
        "items.holdings" => ItemsBackend::holdings(backend, args.take()?)?,
        "items.locate" => ItemsBackend::locate(backend, args.take()?)?,
        "outfits.equip" => Value::Bool(OutfitsBackend::equip(
            backend,
            args.take()?,
            args.or_else(|| false)?,
        )?),
        "outfits.get" => OutfitsBackend::get(backend, args.take()?)?,
        "outfits.getNames" => OutfitsBackend::get_names(backend)?,
        "outfits.isEquipped" => Value::Bool(OutfitsBackend::is_equipped(backend, args.take()?)?),
        "outfits.wear" => Value::Bool(OutfitsBackend::wear(
            backend,
            args.take()?,
            args.or_else(|| false)?,
        )?),
        "packets.sendToClient" => {
            PacketsBackend::send_to_client(backend, args.take()?, args.take()?)?;
            Value::Undefined
        }
        "packets.sendToServer" => {
            PacketsBackend::send_to_server(backend, args.take()?)?;
            Value::Undefined
        }
        "packets.setServerLines" => {
            PacketsBackend::set_server_lines(backend, args.take()?)?;
            Value::Undefined
        }
        "player.getAcs" => Value::Number(f64::from(PlayerBackend::get_acs(backend)?)),
        "player.getAura" => PlayerBackend::get_aura(backend, args.take()?)?,
        "player.getAuras" => PlayerBackend::get_auras(backend)?,
        "player.getAvatarState" => PlayerBackend::get_avatar_state(backend)?,
        "player.getCell" => PlayerBackend::get_cell(backend)?.map_or(Value::Null, Value::String),
        "player.getCharId" => Value::Number(f64::from(PlayerBackend::get_char_id(backend)?)),
        "player.getClassName" => {
            PlayerBackend::get_class_name(backend)?.map_or(Value::Null, Value::String)
        }
        "player.getData" => PlayerBackend::get_data(backend)?,
        "player.getFaction" => PlayerBackend::get_faction(backend, args.take()?)?,
        "player.getFactionRank" => Value::Number(f64::from(PlayerBackend::get_faction_rank(
            backend,
            args.take()?,
        )?)),
        "player.getFactionRep" => Value::Number(f64::from(PlayerBackend::get_faction_rep(
            backend,
            args.take()?,
        )?)),
        "player.getFactions" => PlayerBackend::get_factions(backend)?,
        "player.getGender" => {
            PlayerBackend::get_gender(backend)?.map_or(Value::Null, Value::String)
        }
        "player.getGold" => Value::Number(f64::from(PlayerBackend::get_gold(backend)?)),
        "player.getHp" => Value::Number(f64::from(PlayerBackend::get_hp(backend)?)),
        "player.getLevel" => Value::Number(f64::from(PlayerBackend::get_level(backend)?)),
        "player.getMap" => PlayerBackend::get_map(backend)?.map_or(Value::Null, Value::String),
        "player.getMaxHp" => Value::Number(f64::from(PlayerBackend::get_max_hp(backend)?)),
        "player.getMaxMp" => Value::Number(f64::from(PlayerBackend::get_max_mp(backend)?)),
        "player.getMp" => Value::Number(f64::from(PlayerBackend::get_mp(backend)?)),
        "player.getPad" => PlayerBackend::get_pad(backend)?.map_or(Value::Null, Value::String),
        "player.getPosition" => PlayerBackend::get_position(backend)?,
        "player.getReadiness" => Value::Number(f64::from(PlayerBackend::get_readiness(backend)?)),
        "player.getUserId" => Value::Number(f64::from(PlayerBackend::get_user_id(backend)?)),
        "player.goToPlayer" => {
            PlayerBackend::go_to_player(backend, args.take()?)?.map_or(Value::Null, Value::String)
        }
        "player.hasActiveBoost" => {
            Value::Bool(PlayerBackend::has_active_boost(backend, args.take()?)?)
        }
        "player.hasAura" => Value::Bool(PlayerBackend::has_aura(backend, args.take()?)?),
        "player.hasAvatar" => Value::Bool(PlayerBackend::has_avatar(backend)?),
        "player.isAfk" => Value::Bool(PlayerBackend::is_afk(backend)?),
        "player.isAlive" => Value::Bool(PlayerBackend::is_alive(backend)?),
        "player.isFullyRested" => PlayerBackend::is_fully_rested(backend)?,
        "player.isInGameAt" => {
            Value::Bool(PlayerBackend::is_in_game_at(backend, args.nullable()?)?)
        }
        "player.isMember" => Value::Bool(PlayerBackend::is_member(backend)?),
        "player.joinMap" => {
            PlayerBackend::join_map(
                backend,
                args.take()?,
                args.or_else(|| "Enter".to_owned())?,
                args.or_else(|| "Spawn".to_owned())?,
            )?;
            Value::Undefined
        }
        "player.jump" => {
            PlayerBackend::jump(backend, args.take()?, args.or_else(|| "Spawn".to_owned())?)?;
            Value::Undefined
        }
        "player.jumpLocal" => {
            PlayerBackend::jump_local(backend, args.take()?, args.take()?)?;
            Value::Undefined
        }
        "player.rest" => Value::Bool(PlayerBackend::rest(backend)?),
        "player.walkTo" => Value::Bool(PlayerBackend::walk_to(
            backend,
            args.take()?,
            args.take()?,
            args.or_else(|| f64::NAN)?,
        )?),
        "players.get" => PlayersBackend::get(backend, args.take()?)?,
        "players.getAll" => PlayersBackend::get_all(backend)?,
        "quests.abandon" => Value::Bool(QuestsBackend::abandon(backend, args.take()?)?),
        "quests.accept" => Value::Bool(QuestsBackend::accept(backend, args.take()?)?),
        "quests.canComplete" => Value::Bool(QuestsBackend::can_complete(backend, args.take()?)?),
        "quests.complete" => Value::Bool(QuestsBackend::complete(
            backend,
            args.take()?,
            args.take()?,
            args.take()?,
        )?),
        "quests.completeMax" => QuestsBackend::complete_max(backend, args.take()?, args.take()?)?
            .map_or(Value::Null, Value::String),
        "quests.fakeComplete" => Value::Bool(QuestsBackend::fake_complete(backend, args.take()?)?),
        "quests.get" => QuestsBackend::get(backend, args.take()?)?,
        "quests.getAccepted" => QuestsBackend::get_accepted(backend)?,
        "quests.getDropNames" => {
            QuestsBackend::get_drop_names(backend, args.take()?, args.take()?, args.take()?)?
        }
        "quests.getEligibility" => QuestsBackend::get_eligibility(backend, args.take()?)?,
        "quests.getHistory" => QuestsBackend::get_history(backend, args.take()?)?,
        "quests.getLoaded" => QuestsBackend::get_loaded(backend)?,
        "quests.getMaxTurnIns" => Value::Number(f64::from(QuestsBackend::get_max_turn_ins(
            backend,
            args.take()?,
        )?)),
        "quests.getPresence" => QuestsBackend::get_presence(backend, args.take()?)?,
        "quests.isAvailable" => Value::Bool(QuestsBackend::is_available(backend, args.take()?)?),
        "quests.isInProgress" => Value::Bool(QuestsBackend::is_in_progress(backend, args.take()?)?),
        "quests.load" => QuestsBackend::load(backend, args.take()?, args.take()?)?
            .map_or(Value::Null, Value::String),
        "settings.enemyMagnet" => {
            SettingsBackend::enemy_magnet(backend)?;
            Value::Undefined
        }
        "settings.provokeCell" => {
            SettingsBackend::provoke_cell(backend)?;
            Value::Undefined
        }
        "settings.refresh" => {
            SettingsBackend::refresh(
                backend,
                args.take()?,
                args.take()?,
                args.take()?,
                args.take()?,
            )?;
            Value::Undefined
        }
        "settings.resetCustomGuild" => {
            SettingsBackend::reset_custom_guild(backend)?;
            Value::Undefined
        }
        "settings.resetCustomName" => {
            SettingsBackend::reset_custom_name(backend)?;
            Value::Undefined
        }
        "settings.setAdsVisible" => {
            SettingsBackend::set_ads_visible(backend, args.take()?)?;
            Value::Undefined
        }
        "settings.setAnimationsEnabled" => {
            SettingsBackend::set_animations_enabled(backend, args.take()?)?;
            Value::Undefined
        }
        "settings.setAuraHudsActive" => {
            SettingsBackend::set_aura_huds_active(backend, args.take()?)?;
            Value::Undefined
        }
        "settings.setCollisionsEnabled" => {
            SettingsBackend::set_collisions_enabled(backend, args.take()?)?;
            Value::Undefined
        }
        "settings.setCustomGuild" => {
            SettingsBackend::set_custom_guild(backend, args.take()?)?;
            Value::Undefined
        }
        "settings.setCustomName" => {
            SettingsBackend::set_custom_name(backend, args.take()?)?;
            Value::Undefined
        }
        "settings.setFrameRate" => {
            SettingsBackend::set_frame_rate(backend, args.take()?)?;
            Value::Undefined
        }
        "settings.setInfiniteRange" => {
            SettingsBackend::set_infinite_range(backend, args.take()?)?;
            Value::Undefined
        }
        "settings.setOtherPlayersVisible" => {
            SettingsBackend::set_other_players_visible(backend, args.take()?)?;
            Value::Undefined
        }
        "settings.setPresenting" => {
            SettingsBackend::set_presenting(backend, args.take()?)?;
            Value::Undefined
        }
        "settings.setRedacted" => {
            SettingsBackend::set_redacted(backend, args.take()?)?;
            Value::Undefined
        }
        "settings.setSkipCutscenes" => {
            SettingsBackend::set_skip_cutscenes(backend, args.take()?)?;
            Value::Undefined
        }
        "settings.setStageFrameRate" => {
            SettingsBackend::set_stage_frame_rate(backend, args.take()?)?;
            Value::Undefined
        }
        "settings.setWalkSpeed" => {
            SettingsBackend::set_walk_speed(backend, args.take()?)?;
            Value::Undefined
        }
        "settings.setWorldVisible" => {
            SettingsBackend::set_world_visible(backend, args.take()?)?;
            Value::Undefined
        }
        "shops.buy" => Value::Bool(ShopsBackend::buy(
            backend,
            args.take()?,
            args.or_else(|| 1)?,
        )?),
        "shops.canBuyItem" => Value::Bool(ShopsBackend::can_buy_item(
            backend,
            args.take()?,
            args.or_else(|| 1)?,
        )?),
        "shops.canEnhance" => Value::Bool(ShopsBackend::can_enhance(backend, args.take()?)?),
        "shops.close" => Value::Bool(ShopsBackend::close(backend, args.or_else(|| 0)?)?),
        "shops.enhance" => Value::Bool(ShopsBackend::enhance(backend, args.take()?, args.take()?)?),
        "shops.getItem" => ShopsBackend::get_item(backend, args.take()?)?,
        "shops.getMaxBuyQuantity" => Value::Number(f64::from(ShopsBackend::get_max_buy_quantity(
            backend,
            args.take()?,
        )?)),
        "shops.getShop" => ShopsBackend::get_shop(backend)?,
        "shops.isOpen" => Value::Bool(ShopsBackend::is_open(backend, args.or_else(|| 0)?)?),
        "shops.load" => {
            ShopsBackend::load(backend, args.take()?)?;
            Value::Undefined
        }
        "shops.loadHairShop" => {
            ShopsBackend::load_hair_shop(backend, args.take()?)?;
            Value::Undefined
        }
        "shops.openArmorCustomizer" => {
            ShopsBackend::open_armor_customizer(backend)?;
            Value::Undefined
        }
        "shops.sell" => Value::Bool(ShopsBackend::sell(
            backend,
            args.take()?,
            args.or_else(|| -1)?,
        )?),
        "skua.activeQuests" => {
            SkuaBackend::active_quests(backend)?.map_or(Value::Null, Value::String)
        }
        "skua.attackPlayer" => {
            SkuaBackend::attack_player(backend, args.take()?)?.map_or(Value::Null, Value::String)
        }
        "skua.availableMonsters" => {
            SkuaBackend::available_monsters(backend)?.map_or(Value::Null, Value::String)
        }
        "skua.canUseSkill" => {
            SkuaBackend::can_use_skill(backend, args.take()?, args.or_else(|| false)?)?
                .map_or(Value::Null, Value::String)
        }
        "skua.cellPlayers" => {
            SkuaBackend::cell_players(backend)?.map_or(Value::Null, Value::String)
        }
        "skua.completedQuests" => {
            SkuaBackend::completed_quests(backend)?.map_or(Value::Null, Value::String)
        }
        "skua.currentClassCandidates" => {
            SkuaBackend::current_class_candidates(backend)?.map_or(Value::Null, Value::String)
        }
        "skua.currentMonsters" => {
            SkuaBackend::current_monsters(backend)?.map_or(Value::Null, Value::String)
        }
        "skua.disableDeathAd" => {
            SkuaBackend::disable_death_ad(backend, args.take()?)?;
            Value::Undefined
        }
        "skua.dropReady" => Value::Bool(SkuaBackend::drop_ready(
            backend,
            args.take()?,
            args.take()?,
        )?),
        "skua.findAddedItem" => {
            SkuaBackend::find_added_item(backend, args.take()?)?.map_or(Value::Null, Value::String)
        }
        "skua.findItemsById" => SkuaBackend::find_items_by_id(backend, args.take()?, args.take()?)?
            .map_or(Value::Null, Value::String),
        "skua.findItemsByName" => {
            SkuaBackend::find_items_by_name(backend, args.take()?, args.take()?)?
                .map_or(Value::Null, Value::String)
        }
        "skua.freeSlots" => {
            Value::Number(f64::from(SkuaBackend::free_slots(backend, args.take()?)?))
        }
        "skua.GetAuraRuleStacks" => {
            SkuaBackend::get_aura_rule_stacks(backend, args.take()?, args.take()?)?
                .map_or(Value::Null, Value::String)
        }
        "skua.GetAuraSnapshots" => SkuaBackend::get_aura_snapshots(backend, args.take()?)?
            .map_or(Value::Null, Value::String),
        "skua.getAuraStacks" => Value::Number(f64::from(SkuaBackend::get_aura_stacks(
            backend,
            args.take()?,
            args.take()?,
        )?)),
        "skua.GetAurasValue" => Value::Number(SkuaBackend::get_auras_value(
            backend,
            args.take()?,
            args.take()?,
        )?),
        "skua.GetMonsterAuraByID" => SkuaBackend::get_monster_aura_by_id(backend, args.take()?)?
            .map_or(Value::Null, Value::String),
        "skua.GetMonsterAuraByName" => {
            SkuaBackend::get_monster_aura_by_name(backend, args.take()?)?
                .map_or(Value::Null, Value::String)
        }
        "skua.getMonsters" => {
            SkuaBackend::get_monsters(backend)?.map_or(Value::Null, Value::String)
        }
        "skua.GetPlayerAura" => {
            SkuaBackend::get_player_aura(backend, args.take()?)?.map_or(Value::Null, Value::String)
        }
        "skua.getTargetMonster" => {
            SkuaBackend::get_target_monster(backend)?.map_or(Value::Null, Value::String)
        }
        "skua.getUnmetPurchaseRequirements" => SkuaBackend::get_unmet_purchase_requirements(
            backend,
            args.take()?,
            args.take()?,
            args.or_else(|| -1)?,
        )?
        .map_or(Value::Null, Value::String),
        "skua.globalCooldownRemaining" => {
            SkuaBackend::global_cooldown_remaining(backend)?.map_or(Value::Null, Value::String)
        }
        "skua.hasActiveAura" => Value::Bool(SkuaBackend::has_active_aura(
            backend,
            args.take()?,
            args.take()?,
        )?),
        "skua.HasAnyActiveAura" => {
            SkuaBackend::has_any_active_aura(backend, args.take()?, args.take()?)?
                .map_or(Value::Null, Value::String)
        }
        "skua.hasInventoryCategories" => {
            SkuaBackend::has_inventory_categories(backend)?.map_or(Value::Null, Value::String)
        }
        "skua.hasItem" => Value::Bool(SkuaBackend::has_item(
            backend,
            args.take()?,
            args.take()?,
            args.take()?,
        )?),
        "skua.hasTarget" => Value::Bool(SkuaBackend::has_target(backend)?),
        "skua.houseItemStacks" => SkuaBackend::house_item_stacks(backend, args.take()?)?
            .map_or(Value::Null, Value::String),
        "skua.inventoryBagUsedSlots" => {
            Value::Number(f64::from(SkuaBackend::inventory_bag_used_slots(backend)?))
        }
        "skua.inventoryHasSpaceFor" => SkuaBackend::inventory_has_space_for(
            backend,
            args.take()?,
            args.or_else(|| 1)?,
            args.or_else(|| false)?,
            args.nullable()?,
        )?
        .map_or(Value::Null, Value::String),
        "skua.inventoryMiscSlots" => {
            Value::Number(f64::from(SkuaBackend::inventory_misc_slots(backend)?))
        }
        "skua.inventoryMiscUsedSlots" => {
            Value::Number(f64::from(SkuaBackend::inventory_misc_used_slots(backend)?))
        }
        "skua.inventoryPool" => {
            SkuaBackend::inventory_pool(backend, args.take()?)?.map_or(Value::Null, Value::String)
        }
        "skua.isFavoriteItem" => {
            SkuaBackend::is_favorite_item(backend, args.take()?)?.map_or(Value::Null, Value::String)
        }
        "skua.isKicked" => SkuaBackend::is_kicked(backend)?.map_or(Value::Null, Value::String),
        "skua.isLoggedIn" => SkuaBackend::is_logged_in(backend)?.map_or(Value::Null, Value::String),
        "skua.isPlayerLoaded" => Value::Bool(SkuaBackend::is_player_loaded(backend)?),
        "skua.jumpCorrectRoom" => {
            SkuaBackend::jump_correct_room(
                backend,
                args.take()?,
                args.take()?,
                args.or_else(|| true)?,
                args.or_else(|| false)?,
            )?;
            Value::Undefined
        }
        "skua.mapLoaded" => Value::Bool(SkuaBackend::map_loaded(backend)?),
        "skua.mapTitle" => SkuaBackend::map_title(backend)?.map_or(Value::Null, Value::String),
        "skua.monsterDeath" => Value::Bool(SkuaBackend::monster_death(backend)?),
        "skua.monsterSpawnReady" => SkuaBackend::monster_spawn_ready(backend, args.take()?)?,
        "skua.questRangeReady" => {
            SkuaBackend::quest_range_ready(backend, args.take()?, args.take()?, args.take()?)?
        }
        "skua.questReady" => Value::Bool(SkuaBackend::quest_ready(
            backend,
            args.take()?,
            args.take()?,
        )?),
        "skua.rejectExcept" => {
            SkuaBackend::reject_except(backend, args.take()?)?.map_or(Value::Null, Value::String)
        }
        "skua.restReady" => SkuaBackend::rest_ready(backend)?,
        "skua.selfAuras" => SkuaBackend::self_auras(backend)?.map_or(Value::Null, Value::String),
        "skua.sendClientPacket" => {
            SkuaBackend::send_client_packet(backend, args.take()?, args.take()?)?;
            Value::Undefined
        }
        "skua.skillTurn" => SkuaBackend::skill_turn(backend, args.take()?)?,
        "skua.targetAuras" => {
            SkuaBackend::target_auras(backend)?.map_or(Value::Null, Value::String)
        }
        "skua.untargetSelf" => {
            SkuaBackend::untarget_self(backend)?;
            Value::Undefined
        }
        "skua.walkTo" => {
            SkuaBackend::walk_to(backend, args.take()?, args.take()?, args.take()?)?;
            Value::Undefined
        }
        "tempInventory.getItem" => TempInventoryBackend::get_item(backend, args.take()?)?,
        "tempInventory.getItems" => TempInventoryBackend::get_items(backend)?,
        "tempInventory.getQuantity" => Value::Number(f64::from(
            TempInventoryBackend::get_quantity(backend, args.take()?)?,
        )),
        "world.findMonster" => WorldBackend::find_monster(backend, args.take()?, args.take()?)?,
        "world.getAreaId" => Value::Number(WorldBackend::get_area_id(backend)?),
        "world.getAreaName" => {
            WorldBackend::get_area_name(backend)?.map_or(Value::Null, Value::String)
        }
        "world.getAvailableMonsterMapIds" => {
            WorldBackend::get_available_monster_map_ids(backend, args.take()?)?
        }
        "world.getAvailableMonstersHere" => {
            WorldBackend::get_available_monsters_here(backend, args.nullable()?)?
        }
        "world.getCellPads" => WorldBackend::get_cell_pads(backend)?,
        "world.getCells" => WorldBackend::get_cells(backend)?,
        "world.getJumpChoices" => WorldBackend::get_jump_choices(backend, args.take()?)?,
        "world.getLocation" => WorldBackend::get_location(backend)?,
        "world.getMapItem" => {
            WorldBackend::get_map_item(backend, args.take()?)?;
            Value::Undefined
        }
        "world.getMonster" => WorldBackend::get_monster(backend, args.take()?)?,
        "world.getMonsters" => WorldBackend::get_monsters(
            backend,
            args.nullable()?,
            args.nullable()?,
            args.nullable()?,
        )?,
        "world.getPendingMapLoad" => {
            WorldBackend::get_pending_map_load(backend)?.map_or(Value::Null, Value::String)
        }
        "world.hasPad" => Value::Bool(WorldBackend::has_pad(backend, args.take()?)?),
        "world.isActionAvailable" => {
            Value::Bool(WorldBackend::is_action_available(backend, args.take()?)?)
        }
        "world.isCellReady" => Value::Bool(WorldBackend::is_cell_ready(
            backend,
            args.take()?,
            args.nullable()?,
        )?),
        "world.isMonsterAvailable" => {
            Value::Bool(WorldBackend::is_monster_available(backend, args.take()?)?)
        }
        "world.loadSwf" => {
            WorldBackend::load_swf(backend, args.take()?)?;
            Value::Undefined
        }
        "world.reload" => {
            WorldBackend::reload(backend)?;
            Value::Undefined
        }
        "world.requestMonsterDrops" => {
            Value::Bool(WorldBackend::request_monster_drops(backend, args.take()?)?)
        }
        "world.restoreReturnInfo" => {
            WorldBackend::restore_return_info(backend, args.take()?)?;
            Value::Undefined
        }
        "world.retryMapLoad" => {
            WorldBackend::retry_map_load(backend, args.take()?)?;
            Value::Undefined
        }
        "world.setSpawnPoint" => {
            WorldBackend::set_spawn_point(backend, args.nullable()?, args.nullable()?)?;
            Value::Undefined
        }
        "world.takeReturnInfo" => WorldBackend::take_return_info(backend)?,
        _ => return Err(BridgeError::Unavailable(callback)),
    })
}
#[cfg(test)]
super::backend_tests::mock! {
    AuthBackend {
        "auth.connectTo" => connect_to(String) -> Value;
        "auth.getConnectionDialog" => get_connection_dialog() -> Option<String>;
        "auth.getCurrentServer" => get_current_server() -> Option<String>;
        "auth.getKickSeconds" => get_kick_seconds() -> f64;
        "auth.getPassword" => get_password() -> Option<String>;
        "auth.getServers" => get_servers() -> Value;
        "auth.getUsername" => get_username() -> Option<String>;
        "auth.isLoggedIn" => is_logged_in() -> bool;
        "auth.isServerSelectionShown" => is_server_selection_shown() -> bool;
        "auth.isTemporarilyKicked" => is_temporarily_kicked() -> bool;
        "auth.login" => login(String, String) -> ();
        "auth.logout" => logout() -> ();
    }
    BankBackend {
        "bank.deposit" => deposit(Value) -> bool;
        "bank.getAvailableSlots" => get_available_slots() -> i32;
        "bank.getBoostCandidates" => get_boost_candidates() -> Value;
        "bank.getItem" => get_item(Value) -> Value;
        "bank.getItems" => get_items() -> Value;
        "bank.getSlots" => get_slots() -> i32;
        "bank.getUsedSlots" => get_used_slots() -> i32;
        "bank.isLoaded" => is_loaded() -> bool;
        "bank.isOpen" => is_open() -> bool;
        "bank.loadItems" => load_items() -> ();
        "bank.open" => open() -> bool;
        "bank.swap" => swap(Value, Value) -> bool;
        "bank.withdraw" => withdraw(Value) -> bool;
    }
    CombatBackend {
        "combat.attackMonster" => attack_monster(Value) -> bool;
        "combat.cancelAutoAttack" => cancel_auto_attack() -> ();
        "combat.cancelTarget" => cancel_target() -> ();
        "combat.canUseSkill" => can_use_skill(i32) -> bool;
        "combat.castConsumableOnMonster" => cast_consumable_on_monster(Value, i32) -> Value;
        "combat.engageMonster" => engage_monster(String, f64, bool, bool, bool, bool, i32) -> Value;
        "combat.getConsumableSkillItem" => get_consumable_skill_item() -> Value;
        "combat.getSkillCooldownRemaining" => get_skill_cooldown_remaining(i32) -> i32;
        "combat.getSnapshot" => get_snapshot(bool, bool, bool, i32) -> Value;
        "combat.getTarget" => get_target() -> Value;
        "combat.hasTarget" => has_target() -> bool;
        "combat.useSkill" => use_skill(String, Option<Value>, bool) -> bool;
    }
    DropsBackend {
        "drops.accept" => accept(Value) -> i32;
        "drops.contains" => contains(Value, i32) -> bool;
        "drops.getItem" => get_item(Value) -> Value;
        "drops.getItems" => get_items() -> Value;
        "drops.isUsingCustomDrops" => is_using_custom_drops() -> bool;
        "drops.reject" => reject(Value) -> bool;
        "drops.toggleUi" => toggle_ui() -> ();
    }
    FlashBackend {
        "flash.callGameFunction" => call_game_function(String, Vec<Value>) -> Option<String>;
        "flash.callGameFunction0" => call_game_function0(String) -> Option<String>;
        "flash.getArrayObject" => get_array_object(String, i32) -> Option<String>;
        "flash.getGameObject" => get_game_object(String) -> Option<String>;
        "flash.getGameObjectKey" => get_game_object_key(String, String) -> Option<String>;
        "flash.getGameObjectS" => get_game_object_s(String) -> Option<String>;
        "flash.isNull" => is_null(String) -> bool;
        "flash.selectArrayObjects" => select_array_objects(String, String) -> Option<String>;
        "flash.setArrayObject" => set_array_object(String, i32, Value) -> ();
        "flash.setGameObject" => set_game_object(String, Value) -> ();
        "flash.setGameObjectKey" => set_game_object_key(String, String, Value) -> ();
    }
    HouseBackend {
        "house.getAvailableSlots" => get_available_slots() -> i32;
        "house.getItem" => get_item(Value) -> Value;
        "house.getItems" => get_items() -> Value;
        "house.getQuantity" => get_quantity(Value) -> i32;
        "house.getSlots" => get_slots() -> i32;
        "house.getUsedSlots" => get_used_slots() -> i32;
        "house.isOwn" => is_own() -> bool;
    }
    InventoryBackend {
        "inventory.bestEnhancedItem" => best_enhanced_item(Value) -> i32;
        "inventory.equip" => equip(Value) -> bool;
        "inventory.getAvailableSlots" => get_available_slots(String) -> i32;
        "inventory.getBoostCandidates" => get_boost_candidates() -> Value;
        "inventory.getItem" => get_item(Value) -> Value;
        "inventory.getItems" => get_items() -> Value;
        "inventory.getQuantity" => get_quantity(Value) -> i32;
        "inventory.getSlots" => get_slots() -> i32;
        "inventory.getUsedSlots" => get_used_slots(String) -> i32;
        "inventory.hasItem" => has_item(Value) -> bool;
        "inventory.isEquipped" => is_equipped(Value) -> bool;
        "inventory.unequip" => unequip(Value) -> bool;
        "inventory.use" => r#use(Value) -> bool;
        "inventory.wear" => wear(Value) -> bool;
    }
    ItemsBackend {
        "items.getEnhancementPatterns" => get_enhancement_patterns() -> Value;
        "items.held" => held(Value) -> Value;
        "items.holdings" => holdings(Value) -> Value;
        "items.locate" => locate(Value) -> Value;
    }
    OutfitsBackend {
        "outfits.equip" => equip(String, bool) -> bool;
        "outfits.get" => get(String) -> Value;
        "outfits.getNames" => get_names() -> Value;
        "outfits.isEquipped" => is_equipped(Value) -> bool;
        "outfits.wear" => wear(String, bool) -> bool;
    }
    PacketsBackend {
        "packets.sendToClient" => send_to_client(String, String) -> ();
        "packets.sendToServer" => send_to_server(String) -> ();
        "packets.setServerLines" => set_server_lines(bool) -> ();
    }
    PlayerBackend {
        "player.getAcs" => get_acs() -> i32;
        "player.getAura" => get_aura(String) -> Value;
        "player.getAuras" => get_auras() -> Value;
        "player.getAvatarState" => get_avatar_state() -> Value;
        "player.getCell" => get_cell() -> Option<String>;
        "player.getCharId" => get_char_id() -> i32;
        "player.getClassName" => get_class_name() -> Option<String>;
        "player.getData" => get_data() -> Value;
        "player.getFaction" => get_faction(Value) -> Value;
        "player.getFactionRank" => get_faction_rank(Value) -> i32;
        "player.getFactionRep" => get_faction_rep(Value) -> i32;
        "player.getFactions" => get_factions() -> Value;
        "player.getGender" => get_gender() -> Option<String>;
        "player.getGold" => get_gold() -> i32;
        "player.getHp" => get_hp() -> i32;
        "player.getLevel" => get_level() -> i32;
        "player.getMap" => get_map() -> Option<String>;
        "player.getMaxHp" => get_max_hp() -> i32;
        "player.getMaxMp" => get_max_mp() -> i32;
        "player.getMp" => get_mp() -> i32;
        "player.getPad" => get_pad() -> Option<String>;
        "player.getPosition" => get_position() -> Value;
        "player.getReadiness" => get_readiness() -> i32;
        "player.getUserId" => get_user_id() -> i32;
        "player.goToPlayer" => go_to_player(String) -> Option<String>;
        "player.hasActiveBoost" => has_active_boost(String) -> bool;
        "player.hasAura" => has_aura(String) -> bool;
        "player.hasAvatar" => has_avatar() -> bool;
        "player.isAfk" => is_afk() -> bool;
        "player.isAlive" => is_alive() -> bool;
        "player.isFullyRested" => is_fully_rested() -> Value;
        "player.isInGameAt" => is_in_game_at(Option<String>) -> bool;
        "player.isMember" => is_member() -> bool;
        "player.joinMap" => join_map(String, String, String) -> ();
        "player.jump" => jump(String, String) -> ();
        "player.jumpLocal" => jump_local(String, String) -> ();
        "player.rest" => rest() -> bool;
        "player.walkTo" => walk_to(i32, i32, f64) -> bool;
    }
    PlayersBackend {
        "players.get" => get(String) -> Value;
        "players.getAll" => get_all() -> Value;
    }
    QuestsBackend {
        "quests.abandon" => abandon(i32) -> bool;
        "quests.accept" => accept(i32) -> bool;
        "quests.canComplete" => can_complete(i32) -> bool;
        "quests.complete" => complete(i32, i32, i32) -> bool;
        "quests.completeMax" => complete_max(i32, i32) -> Option<String>;
        "quests.fakeComplete" => fake_complete(i32) -> bool;
        "quests.get" => get(i32) -> Value;
        "quests.getAccepted" => get_accepted() -> Value;
        "quests.getDropNames" => get_drop_names(Value, bool, bool) -> Value;
        "quests.getEligibility" => get_eligibility(Value) -> Value;
        "quests.getHistory" => get_history(i32) -> Value;
        "quests.getLoaded" => get_loaded() -> Value;
        "quests.getMaxTurnIns" => get_max_turn_ins(i32) -> i32;
        "quests.getPresence" => get_presence(Value) -> Value;
        "quests.isAvailable" => is_available(i32) -> bool;
        "quests.isInProgress" => is_in_progress(i32) -> bool;
        "quests.load" => load(String, bool) -> Option<String>;
    }
    SettingsBackend {
        "settings.enemyMagnet" => enemy_magnet() -> ();
        "settings.provokeCell" => provoke_cell() -> ();
        "settings.refresh" => refresh(bool, i32, bool, bool) -> ();
        "settings.resetCustomGuild" => reset_custom_guild() -> ();
        "settings.resetCustomName" => reset_custom_name() -> ();
        "settings.setAdsVisible" => set_ads_visible(bool) -> ();
        "settings.setAnimationsEnabled" => set_animations_enabled(bool) -> ();
        "settings.setAuraHudsActive" => set_aura_huds_active(bool) -> ();
        "settings.setCollisionsEnabled" => set_collisions_enabled(bool) -> ();
        "settings.setCustomGuild" => set_custom_guild(String) -> ();
        "settings.setCustomName" => set_custom_name(String) -> ();
        "settings.setFrameRate" => set_frame_rate(i32) -> ();
        "settings.setInfiniteRange" => set_infinite_range(bool) -> ();
        "settings.setOtherPlayersVisible" => set_other_players_visible(bool) -> ();
        "settings.setPresenting" => set_presenting(bool) -> ();
        "settings.setRedacted" => set_redacted(bool) -> ();
        "settings.setSkipCutscenes" => set_skip_cutscenes(bool) -> ();
        "settings.setStageFrameRate" => set_stage_frame_rate(i32) -> ();
        "settings.setWalkSpeed" => set_walk_speed(i32) -> ();
        "settings.setWorldVisible" => set_world_visible(bool) -> ();
    }
    ShopsBackend {
        "shops.buy" => buy(Value, i32) -> bool;
        "shops.canBuyItem" => can_buy_item(Value, i32) -> bool;
        "shops.canEnhance" => can_enhance(Value) -> bool;
        "shops.close" => close(i32) -> bool;
        "shops.enhance" => enhance(Value, i32) -> bool;
        "shops.getItem" => get_item(Value) -> Value;
        "shops.getMaxBuyQuantity" => get_max_buy_quantity(Value) -> i32;
        "shops.getShop" => get_shop() -> Value;
        "shops.isOpen" => is_open(i32) -> bool;
        "shops.load" => load(i32) -> ();
        "shops.loadHairShop" => load_hair_shop(i32) -> ();
        "shops.openArmorCustomizer" => open_armor_customizer() -> ();
        "shops.sell" => sell(Value, i32) -> bool;
    }
    SkuaBackend {
        "skua.activeQuests" => active_quests() -> Option<String>;
        "skua.attackPlayer" => attack_player(String) -> Option<String>;
        "skua.availableMonsters" => available_monsters() -> Option<String>;
        "skua.canUseSkill" => can_use_skill(i32, bool) -> Option<String>;
        "skua.cellPlayers" => cell_players() -> Option<String>;
        "skua.completedQuests" => completed_quests() -> Option<String>;
        "skua.currentClassCandidates" => current_class_candidates() -> Option<String>;
        "skua.currentMonsters" => current_monsters() -> Option<String>;
        "skua.disableDeathAd" => disable_death_ad(bool) -> ();
        "skua.dropReady" => drop_ready(Value, bool) -> bool;
        "skua.findAddedItem" => find_added_item(i32) -> Option<String>;
        "skua.findItemsById" => find_items_by_id(String, i32) -> Option<String>;
        "skua.findItemsByName" => find_items_by_name(String, String) -> Option<String>;
        "skua.freeSlots" => free_slots(String) -> i32;
        "skua.GetAuraRuleStacks" => get_aura_rule_stacks(String, String) -> Option<String>;
        "skua.GetAuraSnapshots" => get_aura_snapshots(String) -> Option<String>;
        "skua.getAuraStacks" => get_aura_stacks(String, String) -> i32;
        "skua.GetAurasValue" => get_auras_value(String, String) -> f64;
        "skua.GetMonsterAuraByID" => get_monster_aura_by_id(i32) -> Option<String>;
        "skua.GetMonsterAuraByName" => get_monster_aura_by_name(String) -> Option<String>;
        "skua.getMonsters" => get_monsters() -> Option<String>;
        "skua.GetPlayerAura" => get_player_aura(String) -> Option<String>;
        "skua.getTargetMonster" => get_target_monster() -> Option<String>;
        "skua.getUnmetPurchaseRequirements" => get_unmet_purchase_requirements(i32, i32, i32) -> Option<String>;
        "skua.globalCooldownRemaining" => global_cooldown_remaining() -> Option<String>;
        "skua.hasActiveAura" => has_active_aura(String, Value) -> bool;
        "skua.HasAnyActiveAura" => has_any_active_aura(String, String) -> Option<String>;
        "skua.hasInventoryCategories" => has_inventory_categories() -> Option<String>;
        "skua.hasItem" => has_item(String, i32, bool) -> bool;
        "skua.hasTarget" => has_target() -> bool;
        "skua.houseItemStacks" => house_item_stacks(String) -> Option<String>;
        "skua.inventoryBagUsedSlots" => inventory_bag_used_slots() -> i32;
        "skua.inventoryHasSpaceFor" => inventory_has_space_for(String, i32, bool, Option<String>) -> Option<String>;
        "skua.inventoryMiscSlots" => inventory_misc_slots() -> i32;
        "skua.inventoryMiscUsedSlots" => inventory_misc_used_slots() -> i32;
        "skua.inventoryPool" => inventory_pool(String) -> Option<String>;
        "skua.isFavoriteItem" => is_favorite_item(i32) -> Option<String>;
        "skua.isKicked" => is_kicked() -> Option<String>;
        "skua.isLoggedIn" => is_logged_in() -> Option<String>;
        "skua.isPlayerLoaded" => is_player_loaded() -> bool;
        "skua.jumpCorrectRoom" => jump_correct_room(String, String, bool, bool) -> ();
        "skua.mapLoaded" => map_loaded() -> bool;
        "skua.mapTitle" => map_title() -> Option<String>;
        "skua.monsterDeath" => monster_death() -> bool;
        "skua.monsterSpawnReady" => monster_spawn_ready(Value) -> Value;
        "skua.questRangeReady" => quest_range_ready(i32, i32, f64) -> Value;
        "skua.questReady" => quest_ready(i32, bool) -> bool;
        "skua.rejectExcept" => reject_except(String) -> Option<String>;
        "skua.restReady" => rest_ready() -> Value;
        "skua.selfAuras" => self_auras() -> Option<String>;
        "skua.sendClientPacket" => send_client_packet(String, String) -> ();
        "skua.skillTurn" => skill_turn(bool) -> Value;
        "skua.targetAuras" => target_auras() -> Option<String>;
        "skua.untargetSelf" => untarget_self() -> ();
        "skua.walkTo" => walk_to(i32, i32, i32) -> ();
    }
    TempInventoryBackend {
        "tempInventory.getItem" => get_item(Value) -> Value;
        "tempInventory.getItems" => get_items() -> Value;
        "tempInventory.getQuantity" => get_quantity(Value) -> i32;
    }
    WorldBackend {
        "world.findMonster" => find_monster(Value, bool) -> Value;
        "world.getAreaId" => get_area_id() -> f64;
        "world.getAreaName" => get_area_name() -> Option<String>;
        "world.getAvailableMonsterMapIds" => get_available_monster_map_ids(bool) -> Value;
        "world.getAvailableMonstersHere" => get_available_monsters_here(Option<Value>) -> Value;
        "world.getCellPads" => get_cell_pads() -> Value;
        "world.getCells" => get_cells() -> Value;
        "world.getJumpChoices" => get_jump_choices(bool) -> Value;
        "world.getLocation" => get_location() -> Value;
        "world.getMapItem" => get_map_item(i32) -> ();
        "world.getMonster" => get_monster(Value) -> Value;
        "world.getMonsters" => get_monsters(Option<String>, Option<Value>, Option<String>) -> Value;
        "world.getPendingMapLoad" => get_pending_map_load() -> Option<String>;
        "world.hasPad" => has_pad(String) -> bool;
        "world.isActionAvailable" => is_action_available(crate::bridge::GameAction) -> bool;
        "world.isCellReady" => is_cell_ready(String, Option<String>) -> bool;
        "world.isMonsterAvailable" => is_monster_available(f64) -> bool;
        "world.loadSwf" => load_swf(String) -> ();
        "world.reload" => reload() -> ();
        "world.requestMonsterDrops" => request_monster_drops(f64) -> bool;
        "world.restoreReturnInfo" => restore_return_info(Value) -> ();
        "world.retryMapLoad" => retry_map_load(String) -> ();
        "world.setSpawnPoint" => set_spawn_point(Option<String>, Option<String>) -> ();
        "world.takeReturnInfo" => take_return_info() -> Value;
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
