mod bank;
pub(crate) use bank::BankRequest;
mod inventory;
#[cfg(test)]
mod loader_tests;
mod quests;
#[cfg(test)]
pub(crate) mod tests;
pub(crate) mod world;

use crate::bridge::{
    self, BridgeError, Event, Events, Loader, Moves, Subscription, UnboundedSubscription, Value,
    packets,
};
use mira_protocol::state::GameState;
use ruffle_core::{
    Player,
    context::UpdateContext,
    external::{CallbackError, ExternalInterfaceProvider},
};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    sync::{self, Arc, Mutex, TryLockError},
};

#[derive(Clone, Default)]
pub(crate) struct Session(Rc<Shared>);

#[derive(Default)]
struct Shared {
    game: RefCell<GameState>,
    player: RefCell<sync::Weak<Mutex<Player>>>,
    #[cfg(test)]
    loader: Option<Rc<dyn Loader>>,
    loaded: Cell<bool>,
    identity: RefCell<Rc<packets::SessionIdentity>>,
    dialog: tokio::sync::watch::Sender<bool>,
    events: Events,
    moves: Moves,
}

impl Shared {
    fn player(&self) -> Option<Arc<Mutex<Player>>> {
        self.player.borrow().upgrade()
    }

    fn reset(&self) {
        self.identity.take().retire();
        self.game.take();
        self.moves.land_all();
    }
}

impl Session {
    fn publish(&self, event: Event) {
        match &event {
            Event::Loaded => self.0.loaded.set(true),
            Event::Debug { message } => tracing::debug!(%message, "loader message"),
            Event::Connection { .. } => self.0.reset(),
            Event::ConsumableCleared => {
                let mut game = self.0.game.borrow_mut();
                game.inventory.set_consumable(None);
                game.world
                    .character
                    .set_consumable(None, tokio::time::Instant::now().into_std());
            }
            Event::ExtensionResponse { packet } => {
                packet.set_identity(self.0.identity.borrow().clone());
                if let Some(cmd) = packet.command()
                    && GameState::observes(cmd)
                    && let Some(body) = packet.body()
                {
                    let mut game = self.0.game.borrow_mut();
                    game.apply(cmd, body, tokio::time::Instant::now().into_std());
                    if cmd == "loginResponse"
                        && let Some(me) = game.world.me()
                        && let Ok(id) = i32::try_from(me.id.0)
                    {
                        self.0.identity.borrow().identify(id, &me.username);
                    }
                }
            }
            Event::SmartFoxDebug { .. } => {
                if let Some(packets::Raw {
                    from: packets::Sender::Client,
                    text,
                }) = packets::raw(&event)
                {
                    self.0
                        .game
                        .borrow_mut()
                        .sent(text, tokio::time::Instant::now().into_std());
                }
            }
            _ => {}
        }
        self.0.events.publish(&event);
    }

    #[cfg(test)]
    pub(crate) fn publish_for_test(&self, event: Event) {
        self.publish(event);
    }

    #[cfg(test)]
    pub(crate) fn with_loader(loader: Rc<dyn Loader>) -> Self {
        Self(Rc::new(Shared {
            loader: Some(loader),
            loaded: Cell::new(true),
            ..Shared::default()
        }))
    }

    pub(crate) fn attach(&self, player: &Arc<Mutex<Player>>) {
        self.0.player.replace(Arc::downgrade(player));
    }

    pub(crate) fn detach(&self) {
        self.0.player.take();
        self.0.reset();
    }

    pub(crate) fn loaded(&self) -> bool {
        self.0.loaded.get()
    }

    pub(crate) fn watch_connection_dialog(&self) -> tokio::sync::watch::Receiver<bool> {
        self.0.dialog.subscribe()
    }

    pub(crate) fn pending_map_load(&self) -> Result<Option<String>, BridgeError> {
        if !*self.0.dialog.borrow() {
            return Ok(None);
        }
        bridge::world::get_pending_map_load(self)
    }

    pub(crate) async fn ready(&self) {
        if self.loaded() {
            return;
        }
        let loads = self.subscribe(|event| *event == Event::Loaded);
        while !self.loaded() {
            let _ = loads.next().await;
        }
    }

    pub(crate) fn subscribe(&self, wants: impl Fn(&Event) -> bool + 'static) -> Subscription {
        self.0.events.subscribe(wants)
    }

    pub(crate) fn subscribe_unbounded(
        &self,
        wants: impl Fn(&Event) -> bool + 'static,
    ) -> UnboundedSubscription {
        self.0.events.subscribe_unbounded(wants)
    }
}

impl Session {
    fn flash(&self, callback: &'static str, args: Vec<Value>) -> Result<Value, BridgeError> {
        #[cfg(test)]
        if let Some(loader) = &self.0.loader {
            return loader.call(callback, args);
        }
        let player = self.0.player().ok_or(BridgeError::Stopped)?;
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
}

fn read(game: &GameState, callback: &str, args: &[Value], lite: bool) -> Option<Value> {
    // A player can dismiss a drop in the Flash UI without producing a packet.
    if callback == "bank.isLoaded"
        || (!lite && (callback.starts_with("drops.") || callback == "skua.dropReady"))
    {
        return None;
    }
    if matches!(callback, "skua.dropReady" | "skua.currentClassCandidates") && !game.world.playing()
    {
        return match callback {
            "skua.dropReady" => Some(Value::Bool(true)),
            _ if lite || game.world.character.initialized => Some(Value::Null),
            _ => None,
        };
    }
    inventory::read(&game.inventory, callback, args, lite)
        .or_else(|| world::read(&game.world, callback, args, lite))
        .or_else(|| {
            quests::read(
                &game.quests,
                callback,
                args,
                lite,
                &game.inventory,
                &game.world,
            )
        })
}

impl Loader for Session {
    fn call(&self, callback: &'static str, args: Vec<Value>) -> Result<Value, BridgeError> {
        if let Some(value) = read(&self.0.game.borrow(), callback, &args, false) {
            return Ok(value);
        }
        if matches!(
            callback,
            "drops.reject" | "skua.rejectExcept" | "inventory.equip" | "inventory.unequip"
        ) {
            let reply = self.flash(callback, args.clone())?;
            inventory::observe_local(
                &mut self.0.game.borrow_mut().inventory,
                callback,
                &args,
                &reply,
            );
            return Ok(reply);
        }
        self.flash(callback, args)
    }

    fn moves(&self) -> &Moves {
        &self.0.moves
    }
}

impl ExternalInterfaceProvider for Session {
    fn call_method(&self, _context: &mut UpdateContext<'_>, name: &str, args: &[Value]) -> Value {
        match Event::parse(name, args) {
            Ok(Some(Event::ConnectionDialog { mounted })) => {
                self.0.dialog.send_replace(mounted);
            }
            Ok(Some(event)) => self.publish(event),
            Ok(None) => tracing::debug!(callback = name, "unhandled loader call"),
            Err(_) if matches!(name, "onExtensionResponse" | "onSmartFoxDebug") => {
                tracing::debug!(target: "mira::packets", callback = name, "unreadable loader packet event");
            }
            Err(error) => tracing::warn!(%error, "couldn't read a loader event"),
        }
        Value::Undefined
    }

    fn on_callback_available(&self, name: &str) {
        tracing::trace!(callback = name, "loader callback registered");
    }

    fn get_id(&self) -> Option<String> {
        None
    }
}
