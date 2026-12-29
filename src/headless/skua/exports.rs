use super::*;
use crate::bridge::SkuaBackend;

impl SkuaBackend for ProtocolBackend<'_> {
    fn active_quests(&self) -> Result<Option<String>> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn attack_player(&self, _: String) -> Result<Option<String>> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn available_monsters(&self) -> Result<Option<String>> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn can_use_skill(&self, _: i32, _: bool) -> Result<Option<String>> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn cell_players(&self) -> Result<Option<String>> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn completed_quests(&self) -> Result<Option<String>> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn current_class_candidates(&self) -> Result<Option<String>> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn current_monsters(&self) -> Result<Option<String>> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn disable_death_ad(&self, _: bool) -> Result<()> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn drop_ready(&self, _: Value, _: bool) -> Result<bool> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn find_added_item(&self, _: i32) -> Result<Option<String>> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn find_items_by_id(&self, _: String, _: i32) -> Result<Option<String>> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn find_items_by_name(&self, _: String, _: String) -> Result<Option<String>> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn free_slots(&self, _: String) -> Result<i32> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn get_aura_rule_stacks(&self, _: String, _: String) -> Result<Option<String>> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn get_aura_snapshots(&self, _: String) -> Result<Option<String>> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn get_aura_stacks(&self, _: String, _: String) -> Result<i32> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn get_auras_value(&self, _: String, _: String) -> Result<f64> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn get_monster_aura_by_id(&self, _: i32) -> Result<Option<String>> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn get_monster_aura_by_name(&self, _: String) -> Result<Option<String>> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn get_monsters(&self) -> Result<Option<String>> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn get_player_aura(&self, _: String) -> Result<Option<String>> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn get_target_monster(&self) -> Result<Option<String>> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn get_unmet_purchase_requirements(&self, _: i32, _: i32, _: i32) -> Result<Option<String>> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn global_cooldown_remaining(&self) -> Result<Option<String>> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn has_active_aura(&self, _: String, _: Value) -> Result<bool> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn has_any_active_aura(&self, _: String, _: String) -> Result<Option<String>> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn has_inventory_categories(&self) -> Result<Option<String>> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn has_item(&self, _: String, _: i32, _: bool) -> Result<bool> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn has_target(&self) -> Result<bool> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn house_item_stacks(&self, _: String) -> Result<Option<String>> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn inventory_bag_used_slots(&self) -> Result<i32> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn inventory_has_space_for(
        &self,
        _: String,
        _: i32,
        _: bool,
        _: Option<String>,
    ) -> Result<Option<String>> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn inventory_misc_slots(&self) -> Result<i32> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn inventory_misc_used_slots(&self) -> Result<i32> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn inventory_pool(&self, _: String) -> Result<Option<String>> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn is_favorite_item(&self, _: i32) -> Result<Option<String>> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn is_kicked(&self) -> Result<Option<String>> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn is_logged_in(&self) -> Result<Option<String>> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn is_player_loaded(&self) -> Result<bool> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn jump_correct_room(&self, _: String, _: String, _: bool, _: bool) -> Result<()> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn map_loaded(&self) -> Result<bool> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn map_title(&self) -> Result<Option<String>> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn monster_death(&self) -> Result<bool> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn monster_spawn_ready(&self, _: Value) -> Result<Value> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn quest_range_ready(&self, _: i32, _: i32, _: f64) -> Result<Value> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn quest_ready(&self, _: i32, _: bool) -> Result<bool> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn reject_except(&self, _: String) -> Result<Option<String>> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn rest_ready(&self) -> Result<Value> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn self_auras(&self) -> Result<Option<String>> {
        let now = self.session.now();
        self.read(|w| {
            self.json(
                w.me()
                    .into_iter()
                    .flat_map(|p| p.auras.active(now))
                    .map(rows::aura)
                    .collect::<Vec<_>>(),
            )
        })
    }

    fn send_client_packet(&self, _: String, _: String) -> Result<()> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn skill_turn(&self, _: bool) -> Result<Value> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn target_auras(&self) -> Result<Option<String>> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn untarget_self(&self) -> Result<()> {
        Err(BridgeError::Unsupported(self.callback))
    }

    fn walk_to(&self, _: i32, _: i32, _: i32) -> Result<()> {
        Err(BridgeError::Unsupported(self.callback))
    }
}
