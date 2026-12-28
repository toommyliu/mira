use std::{
    sync::{Arc, Mutex, MutexGuard},
    time::Instant,
};

use tokio::sync::watch;

use super::{
    auto_attack, auto_relogin,
    boosts::{BoostConfig, BoostRegistryState},
    config::SettingsPatch,
    drops::{DropConfig, DropRegistryState},
    game_settings,
    quests::{QuestConfig, QuestRegistryState},
    scripts,
    spammer::{self, SpammerStatus},
};
use crate::ids::RunId;

#[derive(Default)]
struct RunOverrides {
    run: Option<RunId>,
    game: Option<GameOverrides>,
    relogin: Option<auto_relogin::Settings>,
    quests: Option<QuestRegistryState>,
    drops: Option<DropRegistryState>,
    boosts: Option<BoostRegistryState>,
}

#[derive(Default)]
struct GameOverrides {
    saved: game_settings::Settings,
    overrides: SettingsPatch,
    resume: Option<game_settings::RenderingMode>,
}

#[derive(Clone, Default)]
pub(crate) struct Automation {
    overrides: Arc<Mutex<RunOverrides>>,
    relogin: watch::Sender<auto_relogin::Settings>,
    attack: watch::Sender<auto_attack::Settings>,
    game: watch::Sender<game_settings::Settings>,
    anti_afk: watch::Sender<bool>,
    auto_zone: watch::Sender<bool>,
    frame_rate: watch::Sender<Option<u32>>,
    stage_frame_rate: watch::Sender<Option<u32>>,
    frame_rate_requests: watch::Sender<Option<u32>>,
    presentation: watch::Sender<game_settings::Presentation>,
    quests: watch::Sender<QuestRegistryState>,
    drops: watch::Sender<DropRegistryState>,
    quest_items: watch::Sender<Vec<String>>,
    boosts: watch::Sender<BoostRegistryState>,
    capture: watch::Sender<bool>,
    spammer: watch::Sender<spammer::Settings>,
    spammer_status: watch::Sender<SpammerStatus>,
    scripts: watch::Sender<scripts::Settings>,
    script_run: watch::Sender<Option<Instant>>,
}

macro_rules! watch_setting {
    ($field:ident: $ty:ty => $watch:ident $(, $get:ident)?) => {
        pub(crate) fn $watch(&self) -> watch::Receiver<$ty> {
            self.$field.subscribe()
        }

        $(
            pub(crate) fn $get(&self) -> $ty {
                self.$field.borrow().clone()
            }
        )?
    };
}

impl Automation {
    fn overrides_for(&self, run: Option<RunId>) -> MutexGuard<'_, RunOverrides> {
        let mut overrides = self.overrides.lock().unwrap();
        if let Some(run) = run {
            if overrides.run.is_some_and(|active| active != run) {
                self.restore(&mut overrides);
            }
            overrides.run = Some(run);
        }
        overrides
    }

    pub(crate) fn update_game_settings_for_run(&self, run: RunId, patch: SettingsPatch) {
        let mut overrides = self.overrides_for(Some(run));
        let game = overrides.game.get_or_insert_with(|| GameOverrides {
            saved: self.game_settings(),
            ..GameOverrides::default()
        });
        game.configure(patch);
        self.publish_game_settings(game.effective());
    }

    pub(crate) fn end_run(&self, run: RunId) {
        let mut overrides = self.overrides.lock().unwrap();
        if overrides.run == Some(run) {
            self.restore(&mut overrides);
        }
    }

    fn restore(&self, overrides: &mut RunOverrides) {
        overrides.run = None;
        if let Some(game) = overrides.game.take() {
            self.publish_game_settings(game.saved);
        }
        restore(&self.relogin, overrides.relogin.take());
        restore(&self.quests, overrides.quests.take());
        restore(&self.drops, overrides.drops.take());
        restore(&self.boosts, overrides.boosts.take());
    }

    watch_setting!(relogin: auto_relogin::Settings => watch_auto_relogin, auto_relogin);

    pub(crate) fn update_auto_relogin(
        &self,
        change: impl FnOnce(&mut auto_relogin::Settings) + Clone,
    ) -> auto_relogin::Settings {
        self.edit_auto_relogin(None, change)
    }

    pub(crate) fn edit_auto_relogin(
        &self,
        run: Option<RunId>,
        change: impl FnOnce(&mut auto_relogin::Settings) + Clone,
    ) -> auto_relogin::Settings {
        self.edit_registry(
            run,
            &self.relogin,
            |s| &mut s.relogin,
            |settings| {
                change(settings);
                *settings = std::mem::take(settings).normalized();
            },
            Clone::clone,
        )
    }

    watch_setting!(attack: auto_attack::Settings => watch_auto_attack, auto_attack);

    pub(crate) fn update_auto_attack(
        &self,
        change: impl FnOnce(&mut auto_attack::Settings),
    ) -> auto_attack::Settings {
        update(&self.attack, change)
    }

    watch_setting!(game: game_settings::Settings => watch_game_settings, game_settings);
    watch_setting!(anti_afk: bool => watch_anti_afk);
    watch_setting!(auto_zone: bool => watch_auto_zone);

    fn publish_game_settings(&self, next: game_settings::Settings) {
        self.game.send_if_modified(|current| {
            if *current == next {
                return false;
            }
            if current.anti_afk != next.anti_afk {
                self.anti_afk.send_replace(next.anti_afk);
            }
            if current.auto_zone != next.auto_zone {
                self.auto_zone.send_replace(next.auto_zone);
            }
            *current = next;
            true
        });
    }

    pub(crate) fn load_game_settings(
        &self,
        settings: game_settings::Settings,
        frame_rate: Option<u32>,
    ) {
        let mut overrides = self.overrides.lock().unwrap();
        let mut settings = settings.normalized();
        if let Some(game) = &mut overrides.game {
            game.saved = settings;
            settings = game.effective();
        }
        let rate_overridden = settings.run_frame_rate.is_some();
        self.publish_game_settings(settings);
        if frame_rate.is_some() || self.frame_rate_requests.borrow().is_some() {
            let fps =
                self.request_frame_rate(frame_rate.unwrap_or(game_settings::FrameRate::DEFAULT));
            if !rate_overridden {
                self.frame_rate.send_replace(Some(fps));
            }
        }
    }

    pub(crate) fn update_game_settings(
        &self,
        change: impl FnOnce(&mut game_settings::Settings) + Clone,
    ) -> game_settings::Settings {
        let mut overrides = self.overrides.lock().unwrap();
        let edit = |settings: &mut game_settings::Settings| {
            change(settings);
            *settings = std::mem::take(settings).normalized();
        };
        let Some(game) = &mut overrides.game else {
            let mut live = self.game_settings();
            edit(&mut live);
            self.publish_game_settings(live.clone());
            return live;
        };
        let before = game.saved.clone();
        edit.clone()(&mut game.saved);
        game.overrides.clear_changed(&before, &game.saved);
        let mut live = self.game_settings();
        edit(&mut live);
        game.overrides.clear_changed(&self.game.borrow(), &live);
        if game.overrides.rendering.is_none() {
            game.resume = None;
        }
        self.publish_game_settings(live);
        game.saved.clone()
    }

    fn edit_registry<T: Clone + PartialEq, R>(
        &self,
        run: Option<RunId>,
        live: &watch::Sender<T>,
        registry: impl FnOnce(&mut RunOverrides) -> &mut Option<T>,
        change: impl FnOnce(&mut T) + Clone,
        read: impl FnOnce(&T) -> R,
    ) -> R {
        let mut overrides = self.overrides_for(run);
        let saved = registry(&mut overrides);
        if run.is_some() {
            return modify(live, Some(saved), change, read);
        }
        if let Some(saved) = saved {
            change.clone()(saved);
        }
        modify(live, None, change, read)
    }

    watch_setting!(quests: QuestRegistryState => watch_quests, quests);

    pub(crate) fn update_quests(
        &self,
        change: impl FnOnce(&mut QuestRegistryState) + Clone,
    ) -> QuestRegistryState {
        let mut overrides = self.overrides_for(None);
        let Some(saved) = &mut overrides.quests else {
            return update(&self.quests, change);
        };
        let live = self.quests.borrow();
        let mut next = live.clone();
        change.clone()(&mut next);
        if *live == next {
            // An explicit add or clear can still change the saved list. A stale
            // edit must never replace a row that's only in the saved list.
            let mut replay = saved.clone();
            change(&mut replay);
            if replay.quests.is_empty()
                || saved.quests.iter().all(|row| {
                    replay.quests.contains(row)
                        || live.quests.iter().any(|q| q.quest_id == row.quest_id)
                })
            {
                *saved = replay;
            }
            return next;
        }
        // Give the edit its original row in front of the next saved quest.
        // Unchanged run registrations must stay temporary.
        if !next.quests.is_empty() && !next.quests.starts_with(&live.quests) {
            let mut at = saved.quests.len();
            for row in live.quests.iter().rev() {
                if let Some(index) = saved.quests.iter().position(|q| q.quest_id == row.quest_id) {
                    at = index;
                } else if !next.quests.contains(row) {
                    saved.quests.insert(at, *row);
                }
            }
        }
        drop(live);
        change(saved);
        publish(&self.quests, next.clone());
        next
    }

    pub(crate) fn edit_quests(
        &self,
        run: Option<RunId>,
        change: impl FnOnce(&mut QuestRegistryState) + Clone,
    ) -> QuestConfig {
        self.edit_registry(run, &self.quests, |s| &mut s.quests, change, |s| s.config)
    }

    watch_setting!(drops: DropRegistryState => watch_drops, drops);

    pub(crate) fn update_drops(
        &self,
        change: impl FnOnce(&mut DropRegistryState) + Clone,
    ) -> DropRegistryState {
        self.edit_registry(None, &self.drops, |s| &mut s.drops, change, Clone::clone)
    }

    pub(crate) fn edit_drops(
        &self,
        run: Option<RunId>,
        change: impl FnOnce(&mut DropRegistryState) + Clone,
    ) -> DropConfig {
        self.edit_registry(run, &self.drops, |s| &mut s.drops, change, |s| s.config)
    }

    watch_setting!(quest_items: Vec<String> => watch_quest_items, quest_items);

    pub(crate) fn report_quest_items(&self, names: Vec<String>) {
        publish(&self.quest_items, names);
    }

    watch_setting!(boosts: BoostRegistryState => watch_boosts, boosts);

    pub(crate) fn update_boosts(
        &self,
        change: impl FnOnce(&mut BoostRegistryState) + Clone,
    ) -> BoostRegistryState {
        self.edit_registry(None, &self.boosts, |s| &mut s.boosts, change, Clone::clone)
    }

    pub(crate) fn edit_boosts(
        &self,
        run: Option<RunId>,
        change: impl FnOnce(&mut BoostRegistryState) + Clone,
    ) -> BoostConfig {
        self.edit_registry(run, &self.boosts, |s| &mut s.boosts, change, |s| s.config)
    }

    watch_setting!(scripts: scripts::Settings => watch_scripts, scripts);

    pub(crate) fn update_scripts(
        &self,
        change: impl FnOnce(&mut scripts::Settings),
    ) -> scripts::Settings {
        update(&self.scripts, |settings| {
            change(settings);
            *settings = settings.normalized();
        })
    }

    watch_setting!(script_run: Option<Instant> => watch_script_run);

    pub(crate) fn set_script_run(&self, started: Option<Instant>) {
        publish(&self.script_run, started);
    }

    watch_setting!(capture: bool => watch_capture, capturing);

    pub(crate) fn set_capture(&self, on: bool) {
        publish(&self.capture, on);
    }

    watch_setting!(spammer: spammer::Settings => watch_spammer, spammer);

    pub(crate) fn update_spammer(
        &self,
        change: impl FnOnce(&mut spammer::Settings),
    ) -> spammer::Settings {
        update(&self.spammer, change)
    }

    watch_setting!(spammer_status: SpammerStatus => watch_spammer_status, spammer_status);

    pub(crate) fn report_spammer(&self, status: SpammerStatus) {
        publish(&self.spammer_status, status);
    }

    pub(crate) fn copy_environment_from(&self, source: &Automation) {
        let (quests, drops, boosts) = {
            let overrides = source.overrides.lock().unwrap();
            (
                overrides.quests.clone().unwrap_or_else(|| source.quests()),
                overrides.drops.clone().unwrap_or_else(|| source.drops()),
                overrides.boosts.clone().unwrap_or_else(|| source.boosts()),
            )
        };
        self.edit_quests(None, |state| {
            state.quests = quests.quests;
            state.config = QuestConfig {
                enabled: state.config.enabled,
                ..quests.config
            };
        });
        self.update_drops(|state| {
            state.items = drops.items;
            state.sounds = drops.sounds;
            state.config = DropConfig {
                enabled: state.config.enabled,
                ..drops.config
            };
        });
        self.update_boosts(|state| state.items = boosts.items);
    }

    watch_setting!(frame_rate: Option<u32> => watch_frame_rate, frame_rate);

    pub(crate) fn effective_frame_rate(&self, settings: &game_settings::Settings) -> Option<u32> {
        let fps = settings.run_frame_rate.or_else(|| self.frame_rate())?;
        let display = *self.presentation.borrow();
        let limit = display.frame_rate_limit(display.online && settings.rendering.minimal());
        Some(limit.map_or(fps, |limit| fps.min(limit)))
    }

    watch_setting!(stage_frame_rate: Option<u32> => watch_stage_frame_rate);

    pub(crate) fn set_frame_rate(&self, fps: u32) -> Option<u32> {
        let mut overrides = self.overrides.lock().unwrap();
        if self.minimal_rendering() {
            return self.frame_rate();
        }
        let fps = self.request_frame_rate(fps);
        self.frame_rate.send_replace(Some(fps));
        if let Some(game) = &mut overrides.game {
            game.overrides.frame_rate = None;
            self.game
                .send_if_modified(|game| game.run_frame_rate.take().is_some());
        }
        Some(fps)
    }

    pub(crate) fn rendering(&self) -> game_settings::Rendering {
        self.game.borrow().rendering
    }

    pub(crate) fn minimal_rendering(&self) -> bool {
        self.rendering().minimal()
    }

    fn request_frame_rate(&self, fps: u32) -> u32 {
        let (min, max) = game_settings::FrameRate::RANGE;
        let fps = fps.clamp(min, max);
        self.frame_rate_requests.send_replace(Some(fps));
        fps
    }

    watch_setting!(frame_rate_requests: Option<u32> => watch_frame_rate_requests);
    watch_setting!(presentation: game_settings::Presentation => watch_presentation);

    pub(crate) fn online(&self) -> bool {
        self.presentation.borrow().online
    }

    pub(crate) fn set_online(&self, online: bool) {
        update(&self.presentation, |state| state.online = online);
    }

    pub(crate) fn set_unfocused(&self, unfocused: bool) {
        update(&self.presentation, |state| state.unfocused_tab = unfocused);
    }

    pub(crate) fn set_occluded(&self, occluded: bool) {
        update(&self.presentation, |state| state.occluded_window = occluded);
    }

    pub(crate) fn observe_frame_rate(&self, fps: f64) {
        let fps = Some(fps.round() as u32);
        if publish(&self.stage_frame_rate, fps) {
            publish(&self.frame_rate, fps);
        }
    }

    pub(crate) fn settle_frame_rate(&self, fps: u32) {
        let fps = Some(fps);
        publish(&self.stage_frame_rate, fps);
        publish(&self.frame_rate, fps);
    }
}

impl GameOverrides {
    fn configure(&mut self, patch: SettingsPatch) {
        if let Some(mode) = patch.rendering
            && mode != game_settings::RenderingMode::Minimal
        {
            self.resume = Some(mode);
        }
        self.overrides.merge(patch);
    }

    fn effective(&self) -> game_settings::Settings {
        let mut settings = self.saved.clone();
        if let Some(mode) = self.resume {
            settings.rendering.set(mode);
        }
        settings.run_frame_rate = self.overrides.frame_rate;
        self.overrides.clone().apply(&mut settings);
        settings.normalized()
    }
}

fn restore<T: PartialEq>(live: &watch::Sender<T>, saved: Option<T>) {
    if let Some(saved) = saved {
        publish(live, saved);
    }
}

fn publish<T: PartialEq>(live: &watch::Sender<T>, next: T) -> bool {
    live.send_if_modified(|current| {
        let changed = *current != next;
        *current = next;
        changed
    })
}

fn update<T: Clone + PartialEq>(sender: &watch::Sender<T>, change: impl FnOnce(&mut T)) -> T {
    modify(sender, None, change, Clone::clone)
}

fn modify<T: Clone + PartialEq, R>(
    sender: &watch::Sender<T>,
    snapshot: Option<&mut Option<T>>,
    change: impl FnOnce(&mut T),
    read: impl FnOnce(&T) -> R,
) -> R {
    let mut result = None;
    sender.send_if_modified(|current| {
        let before = current.clone();
        change(current);
        result = Some(read(current));
        if *current == before {
            return false;
        }
        if let Some(snapshot) = snapshot {
            snapshot.get_or_insert(before);
        }
        true
    });
    result.expect("send_if_modified always runs its closure")
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::{
        automation::{quests::Registered, register_items},
        domain::inventory::ItemQuery,
    };

    #[test]
    fn feature_watches_follow_only_effective_changes_across_loads_and_overrides() {
        let tab = Automation::default();
        let mut afk = tab.watch_anti_afk();
        let mut zones = tab.watch_auto_zone();
        tab.load_game_settings(
            game_settings::Settings {
                auto_zone: true,
                ..Default::default()
            },
            None,
        );
        assert!(*zones.borrow_and_update());
        assert!(!afk.has_changed().unwrap());
        tab.update_game_settings_for_run(
            RunId(1),
            SettingsPatch {
                anti_afk: Some(true),
                auto_zone: Some(false),
                ..Default::default()
            },
        );
        assert!(*afk.borrow_and_update());
        assert!(!*zones.borrow_and_update());
        tab.update_game_settings(|s| s.hide_players = true);
        assert!(!afk.has_changed().unwrap());
        assert!(!zones.has_changed().unwrap());
        tab.end_run(RunId(1));
        assert!(!*afk.borrow_and_update());
        assert!(*zones.borrow_and_update());
    }

    #[test]
    fn temporary_changes_accumulate_and_keep_user_edits_separate() {
        let tab = Automation::default();
        let run = RunId(1);
        let configure =
            |value| tab.update_game_settings_for_run(run, serde_json::from_value(value).unwrap());
        tab.update_game_settings(|game| {
            game.custom_name = Some("Original".into());
            game.rendering
                .set(game_settings::RenderingMode::InterfaceOnly);
        });
        let quest = |reward| Registered {
            quest_id: 7,
            reward_item_id: Some(reward),
        };
        let drops = |run, items| {
            tab.edit_drops(run, |state| {
                register_items(&mut state.items, serde_json::from_value(items).unwrap());
            })
        };
        tab.update_quests(|state| state.register([quest(5)]));
        drops(None, json!(["Gem"]));
        configure(json!({
            "rendering": "minimal", "customName": null, "walkSpeed": 15.8, "frameRate": 30
        }));
        drops(Some(run), json!(["gem", "Cape"]));
        tab.edit_drops(Some(run), |state| state.config.reject_others = true);
        tab.edit_quests(Some(run), |state| {
            state.register([quest(6)]);
            state.config.accept_rewards = true;
        });
        tab.edit_boosts(Some(run), |state| {
            register_items(&mut state.items, vec![ItemQuery::Name("XP Boost".into())]);
        });
        configure(json!({ "hidePlayers": true }));
        drops(Some(run), json!([" cape ", { "itemId": 9 }]));
        tab.edit_quests(Some(run), |state| state.register([quest(8)]));
        tab.edit_boosts(Some(run), |state| state.config.enabled = false);
        let changes = tab.watch_drops();
        drops(Some(run), json!(["gem"]));
        tab.edit_drops(Some(run), |state| state.config.reject_others = true);
        assert!(!changes.has_changed().unwrap());
        assert!(tab.minimal_rendering());
        assert_eq!(tab.game_settings().walk_speed, 16);
        assert_eq!(tab.game_settings().custom_name, None);
        assert_eq!(
            json!(tab.drops().items),
            json!(["Gem", "Cape", {"itemId": 9}])
        );
        assert_eq!(
            json!(tab.quests().quests),
            json!([{"questId": 7, "rewardItemId": 8}])
        );
        assert!(tab.quests().config.accept_rewards);
        assert!(!tab.boosts().config.enabled);

        let saved = tab.update_game_settings(|game| game.anti_afk = true);
        assert!(saved.anti_afk && !saved.hide_players);
        assert_eq!(saved.run_frame_rate, None);
        assert_eq!(saved.custom_name.as_deref(), Some("Original"));
        assert_eq!(
            saved.rendering.mode(),
            game_settings::RenderingMode::InterfaceOnly
        );
        assert!(tab.game_settings().hide_players);
        tab.update_game_settings(|game| game.rendering.resume());
        assert_eq!(
            tab.game_settings().rendering.mode(),
            game_settings::RenderingMode::InterfaceOnly
        );
        tab.set_frame_rate(45);
        assert_eq!(tab.game_settings().run_frame_rate, None);
        drops(None, json!(["Ore"]));

        let target = Automation::default();
        target.copy_environment_from(&tab);
        assert_eq!(json!(target.drops().items), json!(["Gem", "Ore"]));
        assert!(!target.drops().config.reject_others);
        assert_eq!(target.quests().quests[0].reward_item_id, Some(5));
        assert!(!target.quests().config.accept_rewards);
        assert!(target.boosts().items.is_empty());

        tab.end_run(run);
        assert_eq!(tab.game_settings(), saved);
        assert_eq!(tab.drops(), target.drops());
        assert_eq!(tab.quests(), target.quests());
        assert_eq!(tab.boosts(), target.boosts());
    }

    #[test]
    fn editing_a_run_quest_keeps_the_replacement_and_ignores_stale_edits() {
        let tab = Automation::default();
        let run = RunId(1);
        let quest = |quest_id, reward_item_id| Registered {
            quest_id,
            reward_item_id,
        };
        tab.update_quests(|s| s.register([quest(7, None)]));
        tab.edit_quests(Some(run), |s| {
            s.unregister(&[7]);
            s.register([quest(8, None), quest(10, None), quest(12, None)]);
            s.config.accept_rewards = true;
        });
        tab.update_quests(|s| s.register([quest(12, None)]));
        let edit = |id, replacement| {
            tab.update_quests(|s| {
                if let Some(row) = s.quests.iter_mut().find(|q| q.quest_id == id) {
                    *row = replacement;
                }
            })
        };
        edit(7, quest(11, None));
        let edited = edit(8, quest(9, Some(50)));
        assert_eq!(
            edited.quests,
            [quest(9, Some(50)), quest(10, None), quest(12, None)]
        );
        tab.update_quests(|s| s.config.accept_requirements = true);
        tab.end_run(run);
        let restored = tab.quests();
        assert_eq!(
            restored.quests,
            [quest(7, None), quest(9, Some(50)), quest(12, None)]
        );
        assert!(restored.config.accept_requirements);
        assert!(!restored.config.accept_rewards);
    }

    #[test]
    fn an_old_run_ending_cannot_clear_the_next_runs_config() {
        let tab = Automation::default();
        tab.update_game_settings_for_run(
            RunId(1),
            serde_json::from_value(json!({"hidePlayers": true})).unwrap(),
        );
        tab.update_game_settings_for_run(
            RunId(2),
            serde_json::from_value(json!({"walkSpeed": 20})).unwrap(),
        );
        tab.end_run(RunId(1));
        assert!(!tab.game_settings().hide_players);
        assert_eq!(tab.game_settings().walk_speed, 20);
        tab.end_run(RunId(2));
        assert_eq!(tab.game_settings(), Default::default());
    }

    #[test]
    fn copying_an_environment_replaces_lists_and_rules_but_keeps_each_switch() {
        let source = Automation::default();
        source.update_quests(|state| {
            state.register([Registered {
                quest_id: 7,
                reward_item_id: Some(50),
            }]);
            state.config.accept_rewards = true;
        });
        source.update_drops(|state| {
            state.items = vec![ItemQuery::Name("Gem".into())];
            state.set_sound(&ItemQuery::Name("Gem".into()), true);
            state.config.reject_others = true;
        });
        source.update_boosts(|state| {
            state.items = vec![ItemQuery::Name("XP Boost".into())];
            state.config.enabled = false;
        });

        let target = Automation::default();
        target.update_drops(|state| {
            state.items = vec![ItemQuery::Name("Cape".into())];
            state.config.enabled = false;
        });
        target.copy_environment_from(&source);

        assert_eq!(target.quests(), source.quests());
        let drops = target.drops();
        assert_eq!(
            (drops.items, drops.sounds),
            (source.drops().items, source.drops().sounds)
        );
        assert!(drops.config.reject_others);
        assert!(!drops.config.enabled, "the target's pause stays");
        assert_eq!(target.boosts().items, source.boosts().items);
        assert!(target.boosts().config.enabled);
    }
}
