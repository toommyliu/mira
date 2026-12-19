use std::{
    cell::{Cell, RefCell},
    pin::pin,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    task::{Context, Wake, Waker},
};

use tokio::sync::watch;
use tracing_subscriber::{Layer, layer::SubscriberExt as _, util::SubscriberInitExt as _};

use crate::bridge::{BridgeError, Event, Events, Loader, Moves, Subscription, Value};

#[derive(Default)]
pub(crate) struct PacketProbe {
    events: Events,
    deliveries: Rc<Cell<usize>>,
}

impl PacketProbe {
    pub(crate) fn subscribe(&self, wants: fn(&Event) -> bool) -> Subscription {
        let deliveries = self.deliveries.clone();
        self.events.subscribe(move |event| {
            if !wants(event) {
                return false;
            }
            deliveries.set(deliveries.get() + 1);
            true
        })
    }

    pub(crate) fn check_toggles<S>(
        &self,
        task: impl Future<Output = ()>,
        settings: watch::Sender<S>,
        toggle: impl Fn(&mut S, bool),
        packet: Event,
    ) {
        #[derive(Default)]
        struct Wakes(AtomicUsize);

        impl Wake for Wakes {
            fn wake(self: Arc<Self>) {
                self.0.fetch_add(1, Ordering::Relaxed);
            }
        }

        let wakes = Arc::new(Wakes::default());
        let waker = Waker::from(wakes.clone());
        let mut cx = Context::from_waker(&waker);
        let mut task = pin!(task);
        assert_eq!(self.events.subscribers(), 0);
        for enabled in [false, true, false, true] {
            settings.send_modify(|s| toggle(s, enabled));
            assert!(task.as_mut().poll(&mut cx).is_pending());
            let expected = usize::from(enabled);
            assert_eq!(self.events.subscribers(), expected);
            wakes.0.store(0, Ordering::Relaxed);
            self.events.publish(&packet);
            assert_eq!(self.deliveries.take(), expected);
            assert_eq!(wakes.0.load(Ordering::Relaxed), expected);
        }
        drop(settings);
        assert!(task.poll(&mut cx).is_ready());
        assert_eq!(self.events.subscribers(), 0);
    }
}

type Handler = Box<dyn FnMut(&'static str, &[Value]) -> Result<Value, BridgeError>>;

pub(crate) struct FakeLoader {
    handler: RefCell<Handler>,
    calls: RefCell<Vec<&'static str>>,
    moves: Moves,
}

impl FakeLoader {
    pub(crate) fn new(
        handler: impl FnMut(&'static str, &[Value]) -> Result<Value, BridgeError> + 'static,
    ) -> Self {
        Self {
            handler: RefCell::new(Box::new(handler)),
            calls: RefCell::default(),
            moves: Moves::default(),
        }
    }

    pub(crate) fn count(&self, callback: &str) -> usize {
        self.calls
            .borrow()
            .iter()
            .filter(|called| **called == callback)
            .count()
    }

    pub(crate) fn total_calls(&self) -> usize {
        self.calls.borrow().len()
    }

    pub(crate) fn calls(&self) -> Vec<&'static str> {
        self.calls.borrow().clone()
    }
}

pub(crate) use crate::bridge::from_json as value;

impl<L: Loader> Loader for std::rc::Rc<L> {
    fn call(&self, callback: &'static str, args: Vec<Value>) -> Result<Value, BridgeError> {
        (**self).call(callback, args)
    }

    fn moves(&self) -> &Moves {
        (**self).moves()
    }
}

impl Loader for FakeLoader {
    fn call(&self, callback: &'static str, args: Vec<Value>) -> Result<Value, BridgeError> {
        self.calls.borrow_mut().push(callback);
        (self.handler.borrow_mut())(callback, &args)
    }

    fn moves(&self) -> &Moves {
        &self.moves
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

pub(crate) fn readiness(logged_in: bool, world_loaded: bool, avatar_loaded: bool) -> Value {
    let facts = [logged_in, world_loaded, avatar_loaded];
    Value::Number(facts.iter().take_while(|fact| **fact).count() as f64)
}
