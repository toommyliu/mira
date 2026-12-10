use std::time::Instant;

use tokio::sync::watch;

use super::{auto_attack, auto_relogin, boosts, drops, game_settings, quests, scripts, spammer};

#[derive(Clone, Default)]
pub(crate) struct Automation {
    relogin: watch::Sender<auto_relogin::Settings>,
    attack: watch::Sender<auto_attack::Settings>,
    game: watch::Sender<game_settings::Settings>,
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

    pub(crate) fn update_game_settings(
        &self,
        change: impl FnOnce(&mut game_settings::Settings),
    ) -> game_settings::Settings {
        update(&self.game, |settings| {
            change(settings);
            *settings = std::mem::take(settings).normalized();
        })
    }

    pub(crate) fn quests(&self) -> quests::State {
        self.quests.borrow().clone()
    }

    pub(crate) fn watch_quests(&self) -> watch::Receiver<quests::State> {
        self.quests.subscribe()
    }

    pub(crate) fn update_quests(&self, change: impl FnOnce(&mut quests::State)) -> quests::State {
        update(&self.quests, change)
    }

    pub(crate) fn drops(&self) -> drops::State {
        self.drops.borrow().clone()
    }

    pub(crate) fn watch_drops(&self) -> watch::Receiver<drops::State> {
        self.drops.subscribe()
    }

    pub(crate) fn update_drops(&self, change: impl FnOnce(&mut drops::State)) -> drops::State {
        update(&self.drops, change)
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

    pub(crate) fn update_boosts(&self, change: impl FnOnce(&mut boosts::State)) -> boosts::State {
        update(&self.boosts, change)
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
        let quests = source.quests();
        self.update_quests(|state| {
            state.quests = quests.quests;
            state.config = quests::Config {
                enabled: state.config.enabled,
                ..quests.config
            };
        });
        let drops = source.drops();
        self.update_drops(|state| {
            state.items = drops.items;
            state.sounds = drops.sounds;
            state.config = drops::Config {
                enabled: state.config.enabled,
                ..drops.config
            };
        });
        let boosts = source.boosts();
        self.update_boosts(|state| state.items = boosts.items);
    }

    pub(crate) fn frame_rate(&self) -> Option<u32> {
        *self.frame_rate.borrow()
    }

    pub(crate) fn watch_frame_rate(&self) -> watch::Receiver<Option<u32>> {
        self.frame_rate.subscribe()
    }

    pub(crate) fn watch_stage_frame_rate(&self) -> watch::Receiver<Option<u32>> {
        self.stage_frame_rate.subscribe()
    }

    pub(crate) fn set_frame_rate(&self, fps: u32) -> Option<u32> {
        if self.minimal_rendering() {
            return self.frame_rate();
        }
        Some(self.request_frame_rate(fps))
    }

    pub(crate) fn minimal_rendering(&self) -> bool {
        self.game.borrow().rendering.minimal()
    }

    pub(crate) fn request_frame_rate(&self, fps: u32) -> u32 {
        let (min, max) = game_settings::FrameRate::RANGE;
        let fps = fps.clamp(min, max);
        self.frame_rate_requests.send_replace(Some(fps));
        self.frame_rate.send_replace(Some(fps));
        fps
    }

    pub(crate) fn watch_frame_rate_requests(&self) -> watch::Receiver<Option<u32>> {
        self.frame_rate_requests.subscribe()
    }

    pub(crate) fn watch_presentation(&self) -> watch::Receiver<game_settings::Presentation> {
        self.presentation.subscribe()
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

fn update<T: Clone + PartialEq>(sender: &watch::Sender<T>, change: impl FnOnce(&mut T)) -> T {
    let mut stored = None;
    sender.send_if_modified(|current| {
        let before = current.clone();
        change(current);
        stored = Some(current.clone());
        *current != before
    });
    stored.expect("send_if_modified always runs its closure")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{automation::quests::Registered, domain::inventory::ItemQuery};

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
