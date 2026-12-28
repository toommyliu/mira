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
use crate::{lite::Client, net::Net};
use mira_protocol::{model::auth::Readiness, state::GameState};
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
    backend: Backend,
    #[cfg(test)]
    loader: Option<Rc<dyn Loader>>,
    loaded: Cell<bool>,
    identity: RefCell<Rc<packets::SessionIdentity>>,
    dialog: tokio::sync::watch::Sender<bool>,
    events: Events,
    moves: Moves,
    boost_uses: bridge::BoostUses,
}

enum Backend {
    Flash(RefCell<sync::Weak<Mutex<Player>>>),
    Lite(Box<RefCell<Client>>),
}

impl Default for Backend {
    fn default() -> Self {
        Self::Flash(RefCell::default())
    }
}

impl Shared {
    fn player(&self) -> Option<Arc<Mutex<Player>>> {
        match &self.backend {
            Backend::Flash(player) => player.borrow().upgrade(),
            Backend::Lite(_) => None,
        }
    }

    fn client(&self) -> Option<&RefCell<Client>> {
        match &self.backend {
            Backend::Flash(_) => None,
            Backend::Lite(client) => Some(client),
        }
    }

    fn reset(&self) {
        self.identity.take().retire();
        self.game.take();
        self.moves.land_all();
        self.boost_uses.clear();
    }
}

impl Session {
    pub(crate) fn lite(net: Net) -> Self {
        Self(Rc::new(Shared {
            backend: Backend::Lite(Box::new(RefCell::new(Client::new(net)))),
            ..Shared::default()
        }))
    }

    pub(crate) async fn drive(&self, before_dispatch: impl Fn()) {
        let client = self
            .0
            .client()
            .expect("only a Lite session owns a connection");
        self.publish(Event::Loaded);
        loop {
            let wait = client.borrow().wait();
            let input = wait.await;
            {
                let mut client = client.borrow_mut();
                if let Err(error) = client.receive(input, &mut self.0.game.borrow_mut()) {
                    client.fail(error);
                }
            }
            self.dispatch(client, &before_dispatch);
        }
    }

    fn dispatch(&self, client: &RefCell<Client>, before_dispatch: impl Fn()) {
        loop {
            let next = client
                .borrow_mut()
                .next_event(&mut self.0.game.borrow_mut());
            match next {
                Ok(Some(event)) => {
                    before_dispatch();
                    self.publish(event);
                }
                Ok(None) => break,
                Err(error) => client.borrow_mut().fail(error),
            }
        }
    }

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
                self.0.boost_uses.observe(packet);
                let client = self.0.client();
                if let Some(cmd) = packet.command()
                    && (client.is_some() || GameState::observes(cmd))
                    && let Some(body) = packet.body()
                {
                    let mut game = self.0.game.borrow_mut();
                    game.apply(cmd, body, tokio::time::Instant::now().into_std());
                    if matches!(cmd, "ct" | "cb" | "mtls")
                        && (client.is_some() || !game.world.monsters().is_empty())
                    {
                        packet.set_monster_deaths(game.world.monster_deaths());
                    }
                    if cmd == "loginResponse"
                        && let Some(me) = game.world.me()
                        && let Ok(id) = i32::try_from(me.id.0)
                    {
                        self.0.identity.borrow().identify(id, &me.username);
                    }
                    if let Some(client) = client {
                        let mut client = client.borrow_mut();
                        if let Err(error) = client.observe(&mut game, cmd, body) {
                            client.fail(error);
                        }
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
        let Backend::Flash(slot) = &self.0.backend else {
            unreachable!()
        };
        slot.replace(Arc::downgrade(player));
    }

    pub(crate) fn detach(&self) {
        match &self.0.backend {
            Backend::Flash(slot) => {
                slot.take();
            }
            Backend::Lite(client) => client.borrow_mut().stop(),
        }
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

fn action(
    client: &mut Client,
    game: &mut GameState,
    callback: &'static str,
    args: &[Value],
) -> Result<Value, BridgeError> {
    if let Some(result) = client.call(game, callback, args) {
        return result;
    }
    if let Some(area) = game.world.area() {
        if matches!(callback, "inventory.equip" | "inventory.unequip")
            && (game.world.pvp || game.world.me().and_then(|me| me.vitals.state) != Some(1))
        {
            return Ok(Value::Bool(false));
        }
        let gear_locked = match callback {
            "inventory.equip" => client
                .action_deadline(bridge::GameAction::EquipItem)
                .is_some(),
            "inventory.unequip" => client
                .action_deadline(bridge::GameAction::UnequipItem)
                .is_some(),
            _ => false,
        };
        if let Some(result) = inventory::action(
            &mut game.inventory,
            area,
            callback,
            args,
            gear_locked,
            |packet| client.send(packet),
        ) {
            if callback == "inventory.unequip"
                && result == Ok(Value::Bool(true))
                && !game.inventory.consumable_equipped()
            {
                game.world
                    .character
                    .set_consumable(None, tokio::time::Instant::now().into_std());
            }
            return result;
        }
        if let Some(result) = quests::action(
            &mut game.quests,
            area,
            callback,
            args,
            &game.inventory,
            &game.world,
            |packet| client.send(packet),
        ) {
            return result;
        }
    }
    let operation = match args.first() {
        Some(Value::String(path))
            if callback.starts_with("flash.")
                && path.len() <= 128
                && path
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_')) =>
        {
            format!("{callback}({path})")
        }
        _ => callback.to_owned(),
    };
    Err(BridgeError::Unsupported(operation))
}

impl Loader for Session {
    fn call(&self, callback: &'static str, args: Vec<Value>) -> Result<Value, BridgeError> {
        let client = self.0.client();
        let mut map_revision = None;
        if let Some(client) = client
            && matches!(
                callback,
                "player.isInGameAt" | "world.isCellReady" | "world.getLocation"
            )
        {
            let client = client.borrow();
            let readiness = client.readiness();
            if callback == "world.getLocation" {
                match readiness {
                    Readiness::Offline => return Ok(Value::Null),
                    Readiness::Connected if client.failed_map() => return Ok(Value::Null),
                    Readiness::Connected | Readiness::InWorld => {
                        return Ok(Value::Object(Default::default()));
                    }
                    Readiness::Ready => map_revision = client.map_revision(),
                }
            } else if readiness < Readiness::InWorld {
                return Ok(Value::Bool(false));
            }
        }
        if let Some(mut value) = read(&self.0.game.borrow(), callback, &args, client.is_some()) {
            if let Some(revision) = map_revision
                && let Value::Object(fields) = &mut value
            {
                fields.insert("mapRevision".into(), Value::Number(revision as f64));
            }
            return Ok(value);
        }
        if let Some(client) = client {
            let result = action(
                &mut client.borrow_mut(),
                &mut self.0.game.borrow_mut(),
                callback,
                &args,
            );
            self.dispatch(client, || {});
            return result;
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

    fn progress(&self) -> Option<tokio::sync::watch::Receiver<Result<(), BridgeError>>> {
        Some(self.0.client()?.borrow().progress())
    }

    fn failed_map(&self) -> bool {
        self.0
            .client()
            .is_some_and(|client| client.borrow().failed_map())
    }

    fn reloadable_room(&self) -> Option<(u64, mira_protocol::AreaId)> {
        self.0
            .client()?
            .borrow()
            .reloadable_room(&self.0.game.borrow())
    }

    fn bank_error(&self) -> Option<BridgeError> {
        self.0.client()?.borrow().bank_error()
    }

    fn purchase_receipt(&self) -> Option<mira_protocol::state::Receipt> {
        self.0.client()?;
        Some(self.0.game.borrow_mut().quests.watch_purchase())
    }

    fn pickup_receipt(&self, item: mira_protocol::ItemId) -> Option<mira_protocol::state::Receipt> {
        self.0.client()?;
        self.0.game.borrow().inventory.pickup_receipt(item)
    }

    fn servers(&self) -> Option<Vec<mira_protocol::model::auth::Server>> {
        Some(self.0.client()?.borrow().servers())
    }

    fn credentials(&self) -> Option<mira_protocol::model::auth::Credentials> {
        self.0.client()?.borrow().credentials()
    }

    fn action_deadline(&self, action: bridge::GameAction) -> Option<tokio::time::Instant> {
        self.0.client()?.borrow().action_deadline(action)
    }

    fn moves(&self) -> &Moves {
        &self.0.moves
    }

    fn boost_uses(&self) -> &bridge::BoostUses {
        &self.0.boost_uses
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
