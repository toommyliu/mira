// Only scalar calls have the same signature on both backends. Selectors and
// records stay typed in the domain functions that own them.
macro_rules! route {
    ($module:ident, $session:ident, $($name:ident($($arg:ident:$ty:ty),*) -> $result:ty => $lite:expr;)*) => {
        pub(crate) mod $module {
            pub(crate) use crate::bridge::generated::$module::*;
            use crate::bridge::{BridgeError, Loader, generated};

            $(
                pub(crate) fn $name(loader: &impl Loader, $($arg: $ty),*) -> Result<$result, BridgeError> {
                    if let Some($session) = loader.session() {
                        Ok($lite)
                    } else {
                        generated::$module::$name(loader, $($arg),*)
                    }
                }
            )*
        }
    };
}

route!(auth, session,
    is_logged_in() -> bool => session.connected();
    logout() -> () => session.logout();
);

route!(player, session,
    get_hp() -> i32 => session.read(|w| w.me.hp as i32);
    get_mp() -> i32 => session.read(|w| w.me.mp as i32);
    get_max_hp() -> i32 => session.read(|w| w.me.max_hp as i32);
    get_max_mp() -> i32 => session.read(|w| w.me.max_mp as i32);
    get_gold() -> i32 => session.read(|w| w.gold);
    get_acs() -> i32 => session.read(|w| w.coins);
    get_level() -> i32 => session.read(|w| w.me.level as i32);
    get_user_id() -> i32 => session.read(|w| w.me.user_id);
    get_char_id() -> i32 => session.read(|w| w.char_id);
    get_map() -> Option<String> => session.read(|w| Some(w.room.map_name().into()));
    get_cell() -> Option<String> => session.read(|w| Some(w.me.cell.clone()));
    get_pad() -> Option<String> => session.read(|w| Some(w.me.pad.clone()));
    get_class_name() -> Option<String> => session.read(|w| Some(w.class_name.clone()));
    get_readiness() -> i32 => session.read(|w| if w.ready { 3 } else if w.room.name.is_empty() { 1 } else { 2 });
    has_avatar() -> bool => session.read(|w| w.ready);
    is_alive() -> bool => session.read(|w| w.me.hp > 0. && w.me.state != Some(mira_protocol::State::Dead));
    is_in_game_at(cell: Option<&str>) -> bool =>
        session.read(|w| w.ready && cell.is_none_or(|c| mira_protocol::same_name(&w.me.cell, c)));
    is_afk() -> bool => session.read(|w| w.me.afk);
    is_member() -> bool => session.read(|w| w.member);
    has_aura(name: &str) -> bool => session.read(|w| w.me.auras.iter().any(|a| a.is_named(name)));
    rest() -> bool => session.act(|c| c.rest());
    walk_to(x: i32, y: i32, speed: Option<f64>) -> bool =>
        session.act(|c| c.walk(x, y, speed.unwrap_or(8.) as i32));
);

route!(world, session,
    get_area_id() -> f64 => session.read(|w| w.room.id.into());
    get_area_name() -> Option<String> => session.read(|w| Some(w.room.name.clone()));
    is_cell_ready(cell: &str, pad: Option<&str>) -> bool => {
        session.read(|w| {
            mira_protocol::same_name(cell, &w.me.cell)
                && pad.is_none_or(|p| p.is_empty() || mira_protocol::same_name(p, &w.me.pad))
        })
    };
    is_monster_available(id: f64) -> bool => {
        session.read(|w| {
            mira_protocol::MonMapId::from_number(id)
                .and_then(|id| w.room.monster(id))
                .is_some_and(|m| m.available && m.cell == w.me.cell)
        })
    };
);

route!(combat, session,
    has_target() -> bool => session.read(|w| w.room.target.is_some());
    cancel_target() -> () => if let Some(c) = session.client() { c.borrow_mut().untarget(); };
    cancel_auto_attack() -> () => if let Some(c) = session.client() { c.borrow_mut().cancel_auto(); };
    can_use_skill(index: i32) -> bool => {
        session.client().is_some_and(|c| {
            c.borrow()
                .ready(index as usize, tokio::time::Instant::now().into_std())
        })
    };
    get_skill_cooldown_remaining(index: i32) -> i32 => {
        session.client().map_or(0, |c| {
            let time = c
                .borrow()
                .remaining(index as usize, tokio::time::Instant::now().into_std());
            time.as_millis().min(i32::MAX as u128) as i32
        })
    };
);

route!(inventory, session,
    get_slots() -> i32 => session.read(|w| w.inventory.capacity);
);

route!(house, session,
    get_slots() -> i32 => session.read(|w| w.inventory.house_capacity);
    get_used_slots() -> i32 => session.read(|w| w.inventory.house.len() as i32);
    get_available_slots() -> i32 => session.read(|w| (w.inventory.house_capacity - w.inventory.house.len() as i32).max(0));
);

route!(bank, session,
    get_slots() -> i32 => session.read(|w| w.inventory.bank_capacity);
    get_used_slots() -> i32 => session.read(|w| w.inventory.bank_count);
    get_available_slots() -> i32 => session.read(|w| (w.inventory.bank_capacity - w.inventory.bank_count).max(0));
    is_loaded() -> bool => session.read(|w| w.inventory.bank_loaded);
    is_open() -> bool => session.read(|w| w.inventory.bank_loaded);
);

route!(quests, s,
    is_in_progress(id: i32) -> bool => s.read(|w| w.accepted.contains(&id));
    is_available(id: i32) -> bool => {
        s.read(|w| {
            w.quests
                .iter()
                .any(|q| q.id == id && w.quest_status(q) == mira_protocol::QuestStatus::Available)
        })
    };
    get_max_turn_ins(id: i32) -> i32 => {
        s.read(|w| {
            w.quests
                .iter()
                .find(|q| q.id == id)
                .map_or(0, |q| w.turn_ins(q))
        })
    };
    can_complete(id: i32) -> bool => {
        s.read(|w| {
            w.accepted.contains(&id) && w.quests.iter().any(|q| q.id == id && w.turn_ins(q) > 0)
        })
    };
    abandon(id: i32) -> bool => s.abandon(id);
    accept(id: i32) -> bool => s.act(|c| c.room("acceptQuest", &[&id.to_string()]));
    complete(id: i32, count: i32, reward: i32) -> bool =>
        count > 0 && s.act(|c| c.complete(id, reward, false, count));
    fake_complete(id: i32) -> bool => {
        if let Some((slot, value)) = s.read(|w| {
            let q = w.quests.iter().find(|q| q.id == id)?;
            q.slot.zip(q.value).filter(|(_, value)| *value <= 35)
        }) {
            if s.read(|w| w.progress.value(slot).unwrap_or_default() < value) {
                s.inject(
                    &serde_json::json!({"cmd":"updateQuest","iIndex":slot,"iValue":value})
                        .to_string(),
                )?;
            }
            true
        } else {
            false
        }
    };
);

route!(shops, s,
    is_open(id: Option<i32>) -> bool => {
        s.read(|w| {
            w.shop
                .as_ref()
                .is_some_and(|shop| id.is_none_or(|id| shop.id == id))
        })
    };
    close(id: Option<i32>) -> bool => {
        s.client().is_some_and(|c| {
            c.borrow_mut()
                .world
                .shop
                .take_if(|shop| id.is_none_or(|id| shop.id == id))
                .is_some()
        })
    };
    load_hair_shop(id: i32) -> () => {
        s.client()
            .ok_or(BridgeError::Stopped)?
            .borrow()
            .room("loadHairShop", &[&id.to_string()])?
    };
);
