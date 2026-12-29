use std::sync::{Arc, Mutex, TryLockError};

use ruffle_core::{
    Player,
    context::UpdateContext,
    external::{CallbackError, ExternalInterfaceProvider},
};

use crate::bridge::{Bridge, BridgeError, Value};

pub(super) fn attach(bridge: &Bridge, player: &Arc<Mutex<Player>>) {
    let player = Arc::downgrade(player);
    bridge.attach(move |callback, args| {
        let player = player.upgrade().ok_or(BridgeError::Stopped)?;
        let mut player = player.try_lock().map_err(|error| match error {
            TryLockError::WouldBlock => BridgeError::Reentrant(callback),
            TryLockError::Poisoned(_) => BridgeError::Stopped,
        })?;
        player.mutate_with_update_context(|context| {
            let function = context
                .external_interface
                .get_callback(callback)
                .ok_or(BridgeError::Unavailable(callback))?;
            function
                .call_result(context, callback, args)
                .map_err(|error| match error {
                    CallbackError::NotReady => BridgeError::NotReady(callback),
                    CallbackError::Thrown(message) | CallbackError::ReplyConversion(message) => {
                        BridgeError::Threw { callback, message }
                    }
                })
        })
    });
}

pub(super) struct PlayerEvents<F> {
    pub(super) bridge: Bridge,
    pub(super) before_dispatch: F,
}

impl<F: Fn()> ExternalInterfaceProvider for PlayerEvents<F> {
    fn call_method(&self, _context: &mut UpdateContext<'_>, name: &str, args: &[Value]) -> Value {
        (self.before_dispatch)();
        self.bridge.deliver_external(name, args);
        Value::Undefined
    }

    fn on_callback_available(&self, name: &str) {
        tracing::trace!(callback = name, "loader callback registered");
    }

    fn get_id(&self) -> Option<String> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge::Loader;

    #[test]
    fn loader_calls_report_callback_and_player_errors() {
        let (player, bridge) = crate::bridge::tests::fixture();
        attach(&bridge, &player);
        let locked = player.lock().unwrap();
        assert_eq!(
            bridge.call("probe.echo", vec![]),
            Err(BridgeError::Reentrant("probe.echo"))
        );
        drop(locked);
        assert_eq!(
            bridge.call("probe.echo", vec!["ready".into()]),
            Ok("ready".into())
        );
        assert_eq!(
            bridge.call("probe.throw", vec![]),
            Err(BridgeError::Threw {
                callback: "probe.throw",
                message: "boom".into()
            })
        );
        assert_eq!(
            bridge.call("probe.missing", vec![]),
            Err(BridgeError::Unavailable("probe.missing"))
        );
        drop(player);
        assert_eq!(bridge.call("probe.echo", vec![]), Err(BridgeError::Stopped));
    }
}
