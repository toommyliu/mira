use std::cell::RefCell;

use super::{BoostUses, BridgeError, Event, Loader, Moves, Value};

type Handler = Box<dyn FnMut(&'static str, &[Value]) -> Result<Value, BridgeError>>;

pub(crate) struct FakeLoader {
    handler: RefCell<Handler>,
    calls: RefCell<Vec<&'static str>>,
    moves: Moves,
    boost_uses: BoostUses,
}

impl FakeLoader {
    pub(crate) fn new(
        handler: impl FnMut(&'static str, &[Value]) -> Result<Value, BridgeError> + 'static,
    ) -> Self {
        Self {
            handler: RefCell::new(Box::new(handler)),
            calls: RefCell::default(),
            moves: Moves::default(),
            boost_uses: BoostUses::default(),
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

impl<L: Loader> Loader for std::rc::Rc<L> {
    fn call(&self, callback: &'static str, args: Vec<Value>) -> Result<Value, BridgeError> {
        (**self).call(callback, args)
    }

    fn moves(&self) -> &Moves {
        (**self).moves()
    }

    fn boost_uses(&self) -> &BoostUses {
        (**self).boost_uses()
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

    fn boost_uses(&self) -> &BoostUses {
        &self.boost_uses
    }
}

pub(crate) fn packet(data: serde_json::Value) -> Event {
    let format = if data.is_array() { "str" } else { "json" };
    Event::ExtensionResponse {
        packet: serde_json::json!({ "type": format, "dataObj": data })
            .to_string()
            .into(),
    }
}
