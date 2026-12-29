use std::{
    rc::Rc,
    sync::{self, Arc, Mutex, TryLockError},
};

use ruffle_core::{
    Player,
    context::UpdateContext,
    external::{CallbackError, ExternalInterfaceProvider},
};

use crate::bridge::{Bridge, BridgeError, Loader, Moves, Value};

struct RuffleLoader {
    player: sync::Weak<Mutex<Player>>,
    moves: Moves,
}

pub(super) fn attach(bridge: &Bridge, player: &Arc<Mutex<Player>>) {
    bridge.attach(Rc::new(RuffleLoader {
        player: Arc::downgrade(player),
        moves: bridge.moves().clone(),
    }));
}

impl Loader for RuffleLoader {
    fn call(&self, callback: &'static str, args: Vec<Value>) -> Result<Value, BridgeError> {
        let player = self.player.upgrade().ok_or(BridgeError::Stopped)?;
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
    }

    fn moves(&self) -> &Moves {
        &self.moves
    }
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

    #[test]
    fn a_busy_player_rejects_calls_until_unlocked() {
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
        drop(player);
        assert_eq!(bridge.call("probe.echo", vec![]), Err(BridgeError::Stopped));
    }
}
