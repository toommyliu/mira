use std::{cell::Cell, rc::Rc};

use tokio::sync::watch;

use crate::bridge::{BridgeError, Event, Loader, Subscription, extras, settings};
use crate::settings::Extras;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Extra {
    CopyMenus,
    ChatRecall,
    BankSearch,
    Percentages,
    HideMusicButton,
    DamageText,
    AuraText,
    Timers,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ExtrasGroup {
    Interface,
    Combat,
}

impl ExtrasGroup {
    pub(crate) const ALL: [ExtrasGroup; 2] = [ExtrasGroup::Interface, ExtrasGroup::Combat];

    pub(crate) fn label(self) -> &'static str {
        match self {
            ExtrasGroup::Interface => "Interface",
            ExtrasGroup::Combat => "Combat",
        }
    }
}

impl Extra {
    pub(crate) const ALL: [Extra; 8] = [
        Extra::CopyMenus,
        Extra::ChatRecall,
        Extra::BankSearch,
        Extra::Percentages,
        Extra::HideMusicButton,
        Extra::DamageText,
        Extra::AuraText,
        Extra::Timers,
    ];

    fn keeps_state_while_hidden(self) -> bool {
        match self {
            Self::ChatRecall | Self::BankSearch => true,
            Self::CopyMenus
            | Self::Percentages
            | Self::HideMusicButton
            | Self::DamageText
            | Self::AuraText
            | Self::Timers => false,
        }
    }

    pub(crate) fn group(self) -> ExtrasGroup {
        match self {
            Extra::CopyMenus
            | Extra::ChatRecall
            | Extra::BankSearch
            | Extra::Percentages
            | Extra::HideMusicButton => ExtrasGroup::Interface,
            Extra::DamageText | Extra::AuraText | Extra::Timers => ExtrasGroup::Combat,
        }
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Extra::CopyMenus => "Right-click menus",
            Extra::ChatRecall => "Chat recall",
            Extra::BankSearch => "Bank search",
            Extra::Percentages => "HP and MP percentages",
            Extra::HideMusicButton => "Hide music button",
            Extra::DamageText => "Damage text",
            Extra::AuraText => "Aura text",
            Extra::Timers => "Timers",
        }
    }

    pub(crate) fn tooltip(self) -> &'static str {
        match self {
            Extra::CopyMenus => {
                "Adds contextual menus to monsters, items, shops, quests, and drops for more actions."
            }
            Extra::ChatRecall => {
                "Press Up and Down in the chat box to reuse what you've entered. Clears on disconnect."
            }
            Extra::BankSearch => {
                "Search the bank by enhancement or boost, like forge or dmg undead."
            }
            Extra::Percentages => "Shows percentages on your and your target's HP and MP bars.",
            Extra::HideMusicButton => "Hides the Music On/Off button at the top of some maps.",
            Extra::DamageText => "Redraws damage numbers as hits land, stacked above each target.",
            Extra::AuraText => {
                "Redraws aura popups beside you and your target, without the repeats from refreshes."
            }
            Extra::Timers => {
                "Redraws skill cooldowns and the aura HUD with a plain wipe instead of the clock sweep."
            }
        }
    }
}

impl Extras {
    pub(crate) fn enabled(self, extra: Extra) -> bool {
        match extra {
            Extra::CopyMenus => self.copy_menus,
            Extra::ChatRecall => self.chat_recall,
            Extra::BankSearch => self.bank_search,
            Extra::Percentages => self.percentages,
            Extra::HideMusicButton => self.hide_music_button,
            Extra::DamageText => self.damage_text,
            Extra::AuraText => self.aura_text,
            Extra::Timers => self.timers,
        }
    }

    pub(crate) fn toggled(mut self, extra: Extra) -> Self {
        let enabled = match extra {
            Extra::CopyMenus => &mut self.copy_menus,
            Extra::ChatRecall => &mut self.chat_recall,
            Extra::BankSearch => &mut self.bank_search,
            Extra::Percentages => &mut self.percentages,
            Extra::HideMusicButton => &mut self.hide_music_button,
            Extra::DamageText => &mut self.damage_text,
            Extra::AuraText => &mut self.aura_text,
            Extra::Timers => &mut self.timers,
        };
        *enabled = !*enabled;
        self
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Presentation {
    pub(crate) extras: Extras,
    pub(crate) redact: bool,
}

pub(crate) struct ExtrasStore {
    shown: watch::Sender<Presentation>,
}

impl ExtrasStore {
    pub(crate) fn new(shown: Presentation) -> Self {
        Self {
            shown: watch::Sender::new(shown),
        }
    }

    pub(crate) fn get(&self) -> Extras {
        self.shown.borrow().extras
    }

    pub(crate) fn watch(&self) -> watch::Receiver<Presentation> {
        self.shown.subscribe()
    }

    pub(crate) fn toggle(&self, extra: Extra) -> Extras {
        self.shown
            .send_modify(|shown| shown.extras = shown.extras.toggled(extra));
        self.get()
    }

    pub(crate) fn set_redact(&self, redact: bool) {
        self.shown.send_if_modified(|shown| {
            let changed = shown.redact != redact;
            shown.redact = redact;
            changed
        });
    }
}

pub(super) fn wants(event: &Event) -> bool {
    *event == Event::Loaded
}

#[derive(Clone, Copy)]
struct Active {
    shown: Presentation,
    visible: bool,
}

impl Active {
    fn enabled(self, extra: Extra) -> bool {
        self.shown.extras.enabled(extra) && (self.visible || extra.keeps_state_while_hidden())
    }

    fn apply(
        self,
        loader: &impl Loader,
        previous: Option<Self>,
        presenting: &Cell<bool>,
        redacted: &Cell<bool>,
    ) -> Result<(), BridgeError> {
        if previous.is_none_or(|old| old.visible != self.visible)
            || presenting.get() != self.visible
        {
            presenting.set(false);
            settings::set_presenting(loader, self.visible)?;
            presenting.set(self.visible);
        }
        if previous.is_none_or(|old| old.shown.redact != self.shown.redact)
            || redacted.get() != self.shown.redact
        {
            redacted.set(false);
            settings::set_redacted(loader, self.shown.redact)?;
            redacted.set(self.shown.redact);
        }
        for extra in Extra::ALL {
            let enabled = self.enabled(extra);
            if previous.is_some_and(|old| old.enabled(extra) == enabled) {
                continue;
            }
            match extra {
                Extra::CopyMenus => extras::set_copy_menus_enabled(loader, enabled),
                Extra::ChatRecall => extras::set_chat_recall_enabled(loader, enabled),
                Extra::BankSearch => extras::set_bank_search_enabled(loader, enabled),
                Extra::Percentages => extras::set_percentages_enabled(loader, enabled),
                Extra::HideMusicButton => extras::set_hide_music_button_enabled(loader, enabled),
                Extra::DamageText => extras::set_damage_text_enabled(loader, enabled),
                Extra::AuraText => extras::set_aura_text_enabled(loader, enabled),
                Extra::Timers => extras::set_timers_enabled(loader, enabled),
            }?;
        }
        Ok(())
    }
}

pub(super) struct Listeners<L> {
    loader: L,
    visible: Cell<bool>,
    saved: Cell<Option<Presentation>>,
    applied: Cell<Option<Active>>,
    presenting: Cell<bool>,
    redacted: Cell<bool>,
}

impl<L: Loader> Listeners<L> {
    pub(super) fn new(loader: L) -> Rc<Self> {
        Rc::new(Self {
            loader,
            visible: Cell::new(false),
            saved: Cell::new(None),
            applied: Cell::new(None),
            presenting: Cell::new(false),
            redacted: Cell::new(false),
        })
    }

    pub(super) fn set_visible(&self, visible: bool) {
        if self.visible.get() != visible {
            self.visible.set(visible);
            self.apply();
        } else if self.applied.get().is_none() && self.saved.get().is_some() {
            self.apply();
        }
    }

    pub(super) fn redacting(&self) -> bool {
        self.redacted.get() && self.presenting.get()
    }

    fn apply(&self) {
        let Some(saved) = self.saved.get() else {
            return;
        };
        let current = Active {
            shown: saved,
            visible: self.visible.get(),
        };
        match current.apply(
            &self.loader,
            self.applied.take(),
            &self.presenting,
            &self.redacted,
        ) {
            Ok(()) => self.applied.set(Some(current)),
            Err(error) => tracing::debug!(%error, "AS3 extras will apply once the loader is ready"),
        }
    }

    pub(super) async fn run(
        self: Rc<Self>,
        loads: Subscription,
        mut shown: watch::Receiver<Presentation>,
    ) {
        let _ = loads.next().await;
        loop {
            self.saved.set(Some(*shown.borrow_and_update()));
            self.apply();
            tokio::select! {
                biased;
                _ = loads.next() => {
                    self.applied.set(None);
                    self.presenting.set(false);
                    self.redacted.set(false);
                }
                changed = shown.changed() => if changed.is_err() {
                    return;
                },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use tokio::task::{LocalSet, yield_now};

    use super::*;
    use crate::bridge::{Events, Value};
    use crate::domain::testing::FakeLoader;

    fn store(extras: Extras) -> ExtrasStore {
        ExtrasStore::new(Presentation {
            extras,
            redact: false,
        })
    }

    #[test]
    fn extras_start_off_and_a_toggle_reaches_every_watcher() {
        let store = store(Extras::default());
        let mut running = store.watch();
        for extra in Extra::ALL {
            assert!(!store.get().enabled(extra));
        }
        let toggled = store.toggle(Extra::ChatRecall);
        assert!(toggled.enabled(Extra::ChatRecall));
        assert!(!toggled.enabled(Extra::CopyMenus));
        assert_eq!(running.borrow_and_update().extras, toggled);
        assert!(!store.toggle(Extra::ChatRecall).enabled(Extra::ChatRecall));
    }

    #[tokio::test]
    async fn the_loader_gets_the_saved_choices_once_loaded_and_every_change_after() {
        LocalSet::new()
            .run_until(async {
                let loaded = Rc::new(RefCell::new(false));
                let applied = Rc::new(RefCell::new(Vec::new()));
                let loader = FakeLoader::new({
                    let loaded = loaded.clone();
                    let applied = applied.clone();
                    move |callback, args| {
                        if !*loaded.borrow() {
                            return Err(BridgeError::Unavailable(callback));
                        }
                        let [Value::Bool(enabled)] = args else {
                            panic!("the setter takes a flag: {args:?}");
                        };
                        applied.borrow_mut().push((callback, *enabled));
                        Ok(Value::Undefined)
                    }
                });
                let events = Events::default();
                let store = store(Extras::default());
                let listeners = Listeners::new(loader);
                listeners.set_visible(true);
                tokio::task::spawn_local(listeners.run(events.subscribe(wants), store.watch()));
                yield_now().await;

                store.toggle(Extra::ChatRecall);
                yield_now().await;
                assert!(applied.borrow().is_empty());

                *loaded.borrow_mut() = true;
                events.publish(&Event::Loaded);
                yield_now().await;
                assert_eq!(
                    applied.borrow_mut().drain(..).collect::<Vec<_>>(),
                    [
                        ("settings.setPresenting", true),
                        ("settings.setRedacted", false),
                        ("extras.setCopyMenusEnabled", false),
                        ("extras.setChatRecallEnabled", true),
                        ("extras.setBankSearchEnabled", false),
                        ("extras.setPercentagesEnabled", false),
                        ("extras.setHideMusicButtonEnabled", false),
                        ("extras.setDamageTextEnabled", false),
                        ("extras.setAuraTextEnabled", false),
                        ("extras.setTimersEnabled", false)
                    ]
                );

                store.toggle(Extra::CopyMenus);
                yield_now().await;
                assert_eq!(*applied.borrow(), [("extras.setCopyMenusEnabled", true)]);
                applied.borrow_mut().clear();

                events.publish(&Event::Loaded);
                yield_now().await;
                assert_eq!(
                    *applied.borrow(),
                    [
                        ("settings.setPresenting", true),
                        ("settings.setRedacted", false),
                        ("extras.setCopyMenusEnabled", true),
                        ("extras.setChatRecallEnabled", true),
                        ("extras.setBankSearchEnabled", false),
                        ("extras.setPercentagesEnabled", false),
                        ("extras.setHideMusicButtonEnabled", false),
                        ("extras.setDamageTextEnabled", false),
                        ("extras.setAuraTextEnabled", false),
                        ("extras.setTimersEnabled", false)
                    ]
                );
            })
            .await;
    }

    #[tokio::test]
    async fn redact_reaches_the_loader_once_per_change_and_frames_follow_what_it_applied() {
        let events = Events::default();
        let store = store(Extras::default());
        let refuse = Rc::new(Cell::new(false));
        let loader = Rc::new(FakeLoader::new({
            let refuse = refuse.clone();
            move |callback, _| {
                if refuse.get() && callback == "settings.setRedacted" {
                    return Err(BridgeError::NotReady(callback));
                }
                Ok(Value::Undefined)
            }
        }));
        let listeners = Listeners::new(loader.clone());
        listeners.set_visible(true);
        let mut task = std::pin::pin!(
            listeners
                .clone()
                .run(events.subscribe(wants), store.watch())
        );
        store.set_redact(true);
        assert!(futures::poll!(&mut task).is_pending());
        assert_eq!(loader.total_calls(), 0);
        assert!(!listeners.redacting());

        events.publish(&Event::Loaded);
        assert!(futures::poll!(&mut task).is_pending());
        assert!(listeners.redacting());
        assert_eq!(loader.count("settings.setRedacted"), 1);
        let synced = loader.total_calls();
        for _ in 0..3 {
            listeners.set_visible(true);
            store.set_redact(true);
            assert!(futures::poll!(&mut task).is_pending());
        }
        assert_eq!(loader.total_calls(), synced);

        listeners.set_visible(false);
        assert_eq!(loader.total_calls(), synced + 1);
        assert_eq!(loader.count("settings.setRedacted"), 1);
        store.set_redact(false);
        assert!(futures::poll!(&mut task).is_pending());
        assert_eq!(loader.count("settings.setRedacted"), 2);
        assert!(!listeners.redacting());

        refuse.set(true);
        store.set_redact(true);
        assert!(futures::poll!(&mut task).is_pending());
        assert!(!listeners.redacting());
        refuse.set(false);
        listeners.set_visible(true);
        assert!(listeners.redacting());
        assert_eq!(loader.count("settings.setRedacted"), 4);
    }

    #[tokio::test]
    async fn hiding_preserves_chat_and_bank_state_and_reveals_the_latest_visual_choices() {
        let calls = Rc::new(RefCell::new(Vec::new()));
        let listeners = Listeners::new(FakeLoader::new({
            let calls = calls.clone();
            move |callback, args| {
                let [Value::Bool(enabled)] = args else {
                    panic!()
                };
                calls.borrow_mut().push((callback, *enabled));
                Ok(Value::Undefined)
            }
        }));
        let store = store(Extras {
            chat_recall: true,
            bank_search: true,
            damage_text: true,
            timers: true,
            ..Extras::default()
        });
        let events = Events::default();
        let mut task = std::pin::pin!(
            listeners
                .clone()
                .run(events.subscribe(wants), store.watch())
        );
        events.publish(&Event::Loaded);
        assert!(futures::poll!(&mut task).is_pending());
        assert_eq!(calls.borrow().len(), Extra::ALL.len() + 2);
        assert_eq!(calls.borrow()[0], ("settings.setPresenting", false));
        assert_eq!(
            calls
                .borrow_mut()
                .drain(..)
                .filter(|(_, on)| *on)
                .collect::<Vec<_>>(),
            [
                ("extras.setChatRecallEnabled", true),
                ("extras.setBankSearchEnabled", true),
            ]
        );

        listeners.set_visible(true);
        listeners.set_visible(true);
        assert_eq!(
            *calls.borrow(),
            [
                ("settings.setPresenting", true),
                ("extras.setDamageTextEnabled", true),
                ("extras.setTimersEnabled", true)
            ]
        );
        calls.borrow_mut().clear();
        listeners.set_visible(false);
        assert_eq!(
            *calls.borrow(),
            [
                ("settings.setPresenting", false),
                ("extras.setDamageTextEnabled", false),
                ("extras.setTimersEnabled", false)
            ]
        );
        calls.borrow_mut().clear();
        store.toggle(Extra::DamageText);
        store.toggle(Extra::AuraText);
        assert!(futures::poll!(&mut task).is_pending());
        listeners.set_visible(false);
        assert!(calls.borrow().is_empty());
        listeners.set_visible(true);
        assert_eq!(
            *calls.borrow(),
            [
                ("settings.setPresenting", true),
                ("extras.setAuraTextEnabled", true),
                ("extras.setTimersEnabled", true)
            ]
        );
    }

    #[tokio::test]
    async fn reloading_while_hidden_reapplies_only_nonvisual_choices_until_reveal() {
        let events = Events::default();
        let store = store(Extras {
            bank_search: true,
            percentages: true,
            ..Extras::default()
        });
        let enabled = Rc::new(RefCell::new(Vec::new()));
        let loader = Rc::new(FakeLoader::new({
            let enabled = enabled.clone();
            move |callback, args| {
                if args == [Value::Bool(true)] {
                    enabled.borrow_mut().push(callback);
                }
                Ok(Value::Undefined)
            }
        }));
        let listeners = Listeners::new(loader.clone());
        let mut task = std::pin::pin!(
            listeners
                .clone()
                .run(events.subscribe(wants), store.watch())
        );
        for load in 1..=2 {
            events.publish(&Event::Loaded);
            assert!(futures::poll!(&mut task).is_pending());
            assert_eq!(loader.total_calls(), load * (Extra::ALL.len() + 2));
            assert_eq!(enabled.take(), ["extras.setBankSearchEnabled"]);
        }
        listeners.set_visible(true);
        assert_eq!(
            enabled.take(),
            ["settings.setPresenting", "extras.setPercentagesEnabled"]
        );
    }

    #[tokio::test]
    async fn a_failed_hide_forces_a_full_sync_on_reveal() {
        let events = Events::default();
        let store = store(Extras {
            damage_text: true,
            timers: true,
            ..Extras::default()
        });
        let loader = Rc::new(FakeLoader::new(|callback, args| {
            if callback == "extras.setTimersEnabled" && args == [Value::Bool(false)] {
                return Err(BridgeError::NotReady(callback));
            }
            Ok(Value::Undefined)
        }));
        let listeners = Listeners::new(loader.clone());
        listeners.set_visible(true);
        let mut task = std::pin::pin!(
            listeners
                .clone()
                .run(events.subscribe(wants), store.watch())
        );
        events.publish(&Event::Loaded);
        assert!(futures::poll!(&mut task).is_pending());
        listeners.set_visible(false);
        let full_sync = Extra::ALL.len() + 2;
        assert_eq!(loader.total_calls(), full_sync + 3);
        listeners.set_visible(true);
        let calls = loader.calls();
        assert_eq!(&calls[full_sync + 3..], &calls[..full_sync]);
    }

    #[tokio::test]
    async fn a_partial_failure_forces_a_full_sync_on_the_next_change() {
        LocalSet::new()
            .run_until(async {
                let events = Events::default();
                let store = store(Extras::default());
                let loader = Rc::new(FakeLoader::new(|callback, args| {
                    if callback == "extras.setChatRecallEnabled" && args == [Value::Bool(true)] {
                        return Err(BridgeError::NotReady(callback));
                    }
                    Ok(Value::Undefined)
                }));
                let listeners = Listeners::new(loader.clone());
                listeners.set_visible(true);
                tokio::task::spawn_local(listeners.run(events.subscribe(wants), store.watch()));
                events.publish(&Event::Loaded);
                yield_now().await;
                assert_eq!(loader.total_calls(), 10);

                store.toggle(Extra::CopyMenus);
                store.toggle(Extra::ChatRecall);
                yield_now().await;
                assert_eq!(loader.total_calls(), 12);

                store.toggle(Extra::CopyMenus);
                store.toggle(Extra::ChatRecall);
                yield_now().await;
                assert_eq!(loader.total_calls(), 22);
                assert_eq!(loader.count("extras.setCopyMenusEnabled"), 3);
            })
            .await;
    }
}
