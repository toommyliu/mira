use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use tracing_subscriber::{Layer, layer::SubscriberExt as _, util::SubscriberInitExt as _};

use super::roster::{PlayerPlace, PlayerPresence};
use crate::bridge::Value;

pub(crate) use crate::bridge::{
    from_json as value,
    testing::{FakeLoader, packet},
};

pub(crate) fn selects(selector: &Value, id: f64, name: &str) -> bool {
    let Value::Object(selector) = selector else {
        panic!("expected an item selector, got {selector:?}");
    };
    match selector.get("itemId") {
        Some(Value::Number(wanted)) => id == *wanted,
        _ => {
            matches!(selector.get("name"), Some(Value::String(wanted)) if wanted.eq_ignore_ascii_case(name))
        }
    }
}

pub(crate) struct DebugLogs {
    _guard: tracing::subscriber::DefaultGuard,
    _other: tracing::Dispatch,
}

// With a single dispatcher registered, tracing-core caches a callsite's interest from the
// default subscriber of whichever thread reaches it first, so a parallel test without
// this subscriber can turn this test's debug callsites off. A second registered
// dispatcher makes tracing-core ask every registered dispatcher instead.
pub(crate) fn debug_logs() -> DebugLogs {
    DebugLogs {
        _other: tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default()),
        _guard: tracing_subscriber::fmt()
            .with_max_level(tracing::Level::DEBUG)
            .with_test_writer()
            .set_default(),
    }
}

pub(crate) struct Warnings {
    count: Arc<AtomicUsize>,
    _guard: tracing::subscriber::DefaultGuard,
    _other: tracing::Dispatch,
}

impl Warnings {
    pub(crate) fn count(&self) -> usize {
        self.count.load(Ordering::SeqCst)
    }
}

struct WarningCounter {
    target: &'static str,
    count: Arc<AtomicUsize>,
}

impl<S: tracing::Subscriber> Layer<S> for WarningCounter {
    fn on_event(&self, event: &tracing::Event<'_>, _: tracing_subscriber::layer::Context<'_, S>) {
        let metadata = event.metadata();
        if *metadata.level() == tracing::Level::WARN && metadata.target() == self.target {
            self.count.fetch_add(1, Ordering::SeqCst);
        }
    }
}

pub(crate) fn warnings_from(target: &'static str) -> Warnings {
    let count = Arc::new(AtomicUsize::new(0));
    Warnings {
        _other: tracing::Dispatch::new(tracing::subscriber::NoSubscriber::default()),
        _guard: tracing_subscriber::registry()
            .with(WarningCounter {
                target,
                count: count.clone(),
            })
            .set_default(),
        count,
    }
}

pub(crate) fn status(username: &str, cell: &str) -> PlayerPresence {
    PlayerPresence {
        username: username.into(),
        place: Some(PlayerPlace {
            server: "Twilly".into(),
            map: "battleon".into(),
            room: Some(1234),
            house: None,
            cell: cell.into(),
            pad: "Spawn".into(),
        }),
        script: None,
    }
}

pub(crate) fn text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => panic!("expected text, got {other:?}"),
    }
}

pub(crate) fn readiness(logged_in: bool, world_loaded: bool, avatar_loaded: bool) -> Value {
    let facts = [logged_in, world_loaded, avatar_loaded];
    Value::Number(facts.iter().take_while(|fact| **fact).count() as f64)
}

pub(crate) fn located(map: &str) -> crate::domain::world::Location {
    crate::domain::world::Location {
        map: map.into(),
        room: None,
        house: None,
        cell: "Enter".into(),
        pad: "Spawn".into(),
    }
}
