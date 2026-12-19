pub(crate) mod anti_afk;
pub(crate) mod anti_counter;
pub(crate) mod auto_attack;
pub(crate) mod auto_relogin;
pub(crate) mod auto_zone;
pub(crate) mod boosts;
pub(crate) mod config;
pub(crate) mod drops;
pub(crate) mod game_settings;
#[cfg(test)]
pub(crate) mod packet_bench;
pub(crate) mod packets;
pub(crate) mod quests;
pub(crate) mod scripts;
pub(crate) mod settings;
pub(crate) mod sign_in;
pub(crate) mod spammer;
pub(crate) mod watchdog;

use std::{
    cell::RefCell,
    convert::Infallible,
    future::poll_fn,
    pin::pin,
    rc::{Rc, Weak},
    task::Poll,
};

use tokio::sync::watch;

use crate::domain::inventory::ItemQuery;

struct Active<T>(Weak<T>);

impl<T> Active<T> {
    // Bridge queues retain the waker. A pending read must let dispatch drop the mailbox.
    async fn next<E>(&self, read: impl AsyncFn(&T) -> E) -> E {
        poll_fn(|cx| {
            let Some(events) = self.0.upgrade() else {
                return Poll::Pending;
            };
            pin!(read(&events)).poll(cx)
        })
        .await
    }
}

struct Listener<T, F> {
    enabled: RefCell<watch::Receiver<bool>>,
    subscribe: F,
    events: RefCell<Option<Rc<T>>>,
}

impl<T, F: Fn() -> T> Listener<T, F> {
    fn refresh(&self) {
        let mut enabled = self.enabled.borrow_mut();
        match enabled.has_changed() {
            Ok(false) => {}
            Ok(true) => {
                let on = *enabled.borrow_and_update();
                self.events.replace(on.then(|| Rc::new((self.subscribe)())));
            }
            Err(_) => {
                self.events.take();
            }
        }
    }
}

fn subscribe_while<T>(
    mut enabled: watch::Receiver<bool>,
    subscribe: impl Fn() -> T,
    listen: impl AsyncFn(Active<T>) -> Infallible,
) -> (impl Future<Output = ()>, impl Fn()) {
    let mut applied = enabled.clone();
    applied.mark_changed();
    let listener = Rc::new(Listener {
        enabled: RefCell::new(applied),
        subscribe,
        events: RefCell::default(),
    });
    let pending = Rc::downgrade(&listener);
    let before_dispatch = move || {
        if let Some(listener) = pending.upgrade() {
            listener.refresh();
        }
    };
    let run = async move {
        loop {
            enabled.mark_unchanged();
            listener.refresh();
            let active = listener.events.borrow().as_ref().map(Rc::downgrade);
            let changed = if let Some(events) = active {
                tokio::select! {
                    biased;
                    changed = enabled.changed() => changed,
                    never = listen(Active(events)) => match never {},
                }
            } else {
                enabled.changed().await
            };
            if changed.is_err() {
                return;
            }
        }
    };
    (run, before_dispatch)
}

pub(crate) fn register_items(registered: &mut Vec<ItemQuery>, items: Vec<ItemQuery>) {
    for item in items.into_iter().filter_map(ItemQuery::normalized) {
        if !registered.iter().any(|known| known.same(&item)) {
            registered.push(item);
        }
    }
}

pub(crate) fn unregister_items(registered: &mut Vec<ItemQuery>, items: &[ItemQuery]) {
    registered.retain(|known| !items.iter().any(|item| item.same(known)));
}

#[cfg(test)]
mod tests {
    use std::{
        cell::Cell,
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
        task::{Context, Wake, Waker},
    };

    use super::*;
    use crate::bridge::{Bridge, Event, Events};
    use settings::Automation;

    #[derive(Default)]
    struct Wakes(AtomicUsize);

    impl Wake for Wakes {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::Relaxed);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn only_enabled_features_subscribe_receive_packets_and_wake() {
        let events = Events::default();
        let deliveries = Rc::new(Cell::new(0));
        let subscribe = |wants: fn(&Event) -> bool| {
            let deliveries = deliveries.clone();
            events.subscribe(move |event| {
                let deliver = wants(event);
                deliveries.set(deliveries.get() + usize::from(deliver));
                deliver
            })
        };
        let settings = Automation::default();
        let (afk, refresh_afk) =
            anti_afk::run(Bridge::default(), subscribe, settings.watch_anti_afk());
        let (zones, refresh_zones) = auto_zone::run(
            Bridge::default(),
            subscribe,
            settings.watch_auto_zone(),
            auto_zone::random_point,
        );
        let mut tasks = pin!(async { tokio::join!(afk, zones) });
        let wakes = Arc::new(Wakes::default());
        let waker = Waker::from(wakes.clone());
        let mut cx = Context::from_waker(&waker);
        let afk = Event::ExtensionResponse {
            packet: r#"{"type":"str","dataObj":["uotls","-1","player1","afk:true"]}"#.into(),
        };
        let zone = Event::ExtensionResponse {
            packet: r#"{"type":"json","dataObj":{"cmd":"event","args":{"zoneSet":"A"}}}"#.into(),
        };
        assert!(tasks.as_mut().poll(&mut cx).is_pending());
        assert_eq!(events.mailbox_capacity(), 0);
        for (anti_afk, auto_zone) in [
            (false, false),
            (true, false),
            (false, true),
            (false, false),
            (true, true),
            (false, true),
        ] {
            settings.update_game_settings(|s| {
                s.anti_afk = anti_afk;
                s.auto_zone = auto_zone;
            });
            refresh_afk();
            refresh_zones();
            assert_eq!(
                events.subscribers(),
                usize::from(anti_afk) + usize::from(auto_zone)
            );
            assert!(tasks.as_mut().poll(&mut cx).is_pending());
            for (packet, enabled) in [(&afk, anti_afk), (&zone, auto_zone)] {
                wakes.0.store(0, Ordering::Relaxed);
                refresh_afk();
                refresh_zones();
                events.publish(packet);
                assert_eq!(deliveries.take(), usize::from(enabled));
                assert_eq!(wakes.0.load(Ordering::Relaxed), usize::from(enabled));
            }
        }
        drop(settings);
        assert!(tasks.poll(&mut cx).is_ready());
        assert_eq!(events.subscribers(), 0);
    }
}
