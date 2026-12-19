use std::{
    sync::{Arc, Mutex, MutexGuard},
    time::Instant,
};

use tokio::sync::watch;

use super::{
    auto_attack, auto_relogin, boosts, config::SettingsPatch, drops, game_settings, quests,
    scripts, spammer,
};
use crate::ids::RunId;

#[derive(Default)]
struct RunOverrides {
    run: Option<RunId>,
    game: Option<GameOverrides>,
    quests: Option<quests::State>,
    drops: Option<drops::State>,
    boosts: Option<boosts::State>,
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
    quests: watch::Sender<quests::State>,
    drops: watch::Sender<drops::State>,
    quest_items: watch::Sender<Vec<String>>,
    boosts: watch::Sender<boosts::State>,
    capture: watch::Sender<bool>,
    spammer: watch::Sender<spammer::Settings>,
    spammer_status: watch::Sender<spammer::Status>,
    scripts: watch::Sender<scripts::Settings>,
    script_run: watch::Sender<Option<Instant>>,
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
        restore(&self.quests, overrides.quests.take());
        restore(&self.drops, overrides.drops.take());
        restore(&self.boosts, overrides.boosts.take());
    }

    pub(crate) fn auto_relogin(&self) -> auto_relogin::Settings {
        self.relogin.borrow().clone()
    }

    pub(crate) fn watch_auto_relogin(&self) -> watch::Receiver<auto_relogin::Settings> {
        self.relogin.subscribe()
    }

    pub(crate) fn update_auto_relogin(
        &self,
        change: impl FnOnce(&mut auto_relogin::Settings),
    ) -> auto_relogin::Settings {
        update(&self.relogin, |settings| {
            change(settings);
            *settings = std::mem::take(settings).normalized();
        })
    }

    pub(crate) fn auto_attack(&self) -> auto_attack::Settings {
        self.attack.borrow().clone()
    }

    pub(crate) fn watch_auto_attack(&self) -> watch::Receiver<auto_attack::Settings> {
        self.attack.subscribe()
    }

    pub(crate) fn update_auto_attack(
        &self,
        change: impl FnOnce(&mut auto_attack::Settings),
    ) -> auto_attack::Settings {
        update(&self.attack, change)
    }

    pub(crate) fn game_settings(&self) -> game_settings::Settings {
        self.game.borrow().clone()
    }

    pub(crate) fn watch_game_settings(&self) -> watch::Receiver<game_settings::Settings> {
        self.game.subscribe()
    }

    pub(crate) fn watch_anti_afk(&self) -> watch::Receiver<bool> {
        self.anti_afk.subscribe()
    }

    pub(crate) fn watch_auto_zone(&self) -> watch::Receiver<bool> {
        self.auto_zone.subscribe()
    }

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
        if let Some(fps) = frame_rate {
            let fps = self.request_frame_rate(fps);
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

    pub(crate) fn quests(&self) -> quests::State {
        self.quests.borrow().clone()
    }

    pub(crate) fn watch_quests(&self) -> watch::Receiver<quests::State> {
        self.quests.subscribe()
    }

    pub(crate) fn update_quests(
        &self,
        change: impl FnOnce(&mut quests::State) + Clone,
    ) -> quests::State {
        self.edit_registry(None, &self.quests, |s| &mut s.quests, change, Clone::clone)
    }

    pub(crate) fn edit_quests(
        &self,
        run: Option<RunId>,
        change: impl FnOnce(&mut quests::State) + Clone,
    ) -> quests::Config {
        self.edit_registry(
            run,
            &self.quests,
            |s| &mut s.quests,
            change,
            |state| state.config,
        )
    }

    pub(crate) fn drops(&self) -> drops::State {
        self.drops.borrow().clone()
    }

    pub(crate) fn watch_drops(&self) -> watch::Receiver<drops::State> {
        self.drops.subscribe()
    }

    pub(crate) fn update_drops(
        &self,
        change: impl FnOnce(&mut drops::State) + Clone,
    ) -> drops::State {
        self.edit_registry(None, &self.drops, |s| &mut s.drops, change, Clone::clone)
    }

    pub(crate) fn edit_drops(
        &self,
        run: Option<RunId>,
        change: impl FnOnce(&mut drops::State) + Clone,
    ) -> drops::Config {
        self.edit_registry(
            run,
            &self.drops,
            |s| &mut s.drops,
            change,
            |state| state.config,
        )
    }

    pub(crate) fn quest_items(&self) -> Vec<String> {
        self.quest_items.borrow().clone()
    }

    pub(crate) fn watch_quest_items(&self) -> watch::Receiver<Vec<String>> {
        self.quest_items.subscribe()
    }

    pub(crate) fn report_quest_items(&self, names: Vec<String>) {
        self.quest_items.send_if_modified(|current| {
            let changed = *current != names;
            *current = names;
            changed
        });
    }

    pub(crate) fn boosts(&self) -> boosts::State {
        self.boosts.borrow().clone()
    }

    pub(crate) fn watch_boosts(&self) -> watch::Receiver<boosts::State> {
        self.boosts.subscribe()
    }

    pub(crate) fn update_boosts(
        &self,
        change: impl FnOnce(&mut boosts::State) + Clone,
    ) -> boosts::State {
        self.edit_registry(None, &self.boosts, |s| &mut s.boosts, change, Clone::clone)
    }

    pub(crate) fn edit_boosts(
        &self,
        run: Option<RunId>,
        change: impl FnOnce(&mut boosts::State) + Clone,
    ) -> boosts::Config {
        self.edit_registry(
            run,
            &self.boosts,
            |s| &mut s.boosts,
            change,
            |state| state.config,
        )
    }

    pub(crate) fn scripts(&self) -> scripts::Settings {
        *self.scripts.borrow()
    }

    pub(crate) fn watch_scripts(&self) -> watch::Receiver<scripts::Settings> {
        self.scripts.subscribe()
    }

    pub(crate) fn update_scripts(
        &self,
        change: impl FnOnce(&mut scripts::Settings),
    ) -> scripts::Settings {
        update(&self.scripts, |settings| {
            change(settings);
            *settings = settings.normalized();
        })
    }

    pub(crate) fn watch_script_run(&self) -> watch::Receiver<Option<Instant>> {
        self.script_run.subscribe()
    }

    pub(crate) fn set_script_run(&self, started: Option<Instant>) {
        self.script_run
            .send_if_modified(|current| std::mem::replace(current, started) != started);
    }

    pub(crate) fn capturing(&self) -> bool {
        *self.capture.borrow()
    }

    pub(crate) fn watch_capture(&self) -> watch::Receiver<bool> {
        self.capture.subscribe()
    }

    pub(crate) fn set_capture(&self, on: bool) {
        self.capture.send_if_modified(|capturing| {
            let changed = *capturing != on;
            *capturing = on;
            changed
        });
    }

    pub(crate) fn spammer(&self) -> spammer::Settings {
        self.spammer.borrow().clone()
    }

    pub(crate) fn watch_spammer(&self) -> watch::Receiver<spammer::Settings> {
        self.spammer.subscribe()
    }

    pub(crate) fn update_spammer(
        &self,
        change: impl FnOnce(&mut spammer::Settings),
    ) -> spammer::Settings {
        update(&self.spammer, change)
    }

    pub(crate) fn spammer_status(&self) -> spammer::Status {
        self.spammer_status.borrow().clone()
    }

    pub(crate) fn watch_spammer_status(&self) -> watch::Receiver<spammer::Status> {
        self.spammer_status.subscribe()
    }

    pub(crate) fn report_spammer(&self, status: spammer::Status) {
        self.spammer_status.send_if_modified(|current| {
            let changed = *current != status;
            *current = status;
            changed
        });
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
        self.update_quests(|state| {
            state.quests = quests.quests;
            state.config = quests::Config {
                enabled: state.config.enabled,
                ..quests.config
            };
        });
        self.update_drops(|state| {
            state.items = drops.items;
            state.sounds = drops.sounds;
            state.config = drops::Config {
                enabled: state.config.enabled,
                ..drops.config
            };
        });
        self.update_boosts(|state| state.items = boosts.items);
    }

    pub(crate) fn frame_rate(&self) -> Option<u32> {
        *self.frame_rate.borrow()
    }

    pub(crate) fn effective_frame_rate(&self, settings: &game_settings::Settings) -> Option<u32> {
        let fps = settings.run_frame_rate.or_else(|| self.frame_rate())?;
        let display = *self.presentation.borrow();
        let limit = display.frame_rate_limit(display.online && settings.rendering.minimal());
        Some(limit.map_or(fps, |limit| fps.min(limit)))
    }

    pub(crate) fn watch_frame_rate(&self) -> watch::Receiver<Option<u32>> {
        self.frame_rate.subscribe()
    }

    pub(crate) fn watch_stage_frame_rate(&self) -> watch::Receiver<Option<u32>> {
        self.stage_frame_rate.subscribe()
    }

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

    pub(crate) fn watch_frame_rate_requests(&self) -> watch::Receiver<Option<u32>> {
        self.frame_rate_requests.subscribe()
    }

    pub(crate) fn watch_presentation(&self) -> watch::Receiver<game_settings::Presentation> {
        self.presentation.subscribe()
    }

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
        if self
            .stage_frame_rate
            .send_if_modified(|current| std::mem::replace(current, fps) != fps)
        {
            self.frame_rate
                .send_if_modified(|current| std::mem::replace(current, fps) != fps);
        }
    }

    pub(crate) fn settle_frame_rate(&self, fps: u32) {
        let fps = Some(fps);
        self.stage_frame_rate
            .send_if_modified(|current| std::mem::replace(current, fps) != fps);
        self.frame_rate
            .send_if_modified(|current| std::mem::replace(current, fps) != fps);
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

fn publish<T: PartialEq>(live: &watch::Sender<T>, next: T) {
    live.send_if_modified(|current| {
        let changed = *current != next;
        *current = next;
        changed
    });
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
