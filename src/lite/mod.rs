mod auth;
mod dispatch;
mod http;
mod rows;
mod skua;
#[cfg(test)]
mod tests;

use std::{
    cell::RefCell,
    rc::Rc,
    sync::{Arc, mpsc},
    time::Instant,
};

use mira_lite::{Direction, Event as LiteEvent, Handle, HttpClient, Load, MapCache, Phase, World};

use self::auth::LiteAuth;
use self::http::{NetHttpClient, shared_map_cache};
use crate::{
    bridge::{Bridge, BridgeError, Event, Loader, Moves, Response, Value},
    net::Net,
};

enum PumpMessage {
    Flush,
    LoginCompleted,
    SessionEvent { generation: u64, event: LiteEvent },
}

pub(crate) struct LiteLoader {
    state: RefCell<LiteState>,
    moves: Moves,
}

struct LiteState {
    auth: LiteAuth,
    pump_tx: async_channel::Sender<PumpMessage>,
    io: tokio::runtime::Handle,
    server_packet_lines: bool,
    dialog_mounted: bool,
    bank_open: bool,
    shop_open: bool,
    last_quest_load: Option<Instant>,
    return_info: Option<serde_json::Value>,
    pending_events: Vec<Event>,
}

impl LiteState {
    pub(super) fn world(&self) -> Option<Arc<World>> {
        self.auth.handle().map(Handle::snapshot)
    }

    pub(super) fn start_login(&mut self, username: String, password: String) {
        let tx = self.pump_tx.clone();
        let had_session = self.auth.start_login(username, password, move || {
            let _ = tx.send_blocking(PumpMessage::LoginCompleted);
        });
        if had_session {
            self.shop_open = false;
            self.bank_open = false;
            self.pending_events.push(Event::Connection {
                status: "OnConnectionLost".into(),
            });
        }
    }

    pub(super) fn logout(&mut self) {
        let had_session = self.auth.logout();
        self.shop_open = false;
        self.bank_open = false;
        if had_session {
            self.pending_events.push(Event::Connection {
                status: "OnConnectionLost".into(),
            });
        }
    }

    pub(super) fn connect_to(&mut self, server_name: &str) -> Value {
        let auth::ConnectOutcome {
            result,
            started,
            had_session,
        } = self.auth.connect_to(server_name);
        if had_session {
            self.shop_open = false;
            self.bank_open = false;
            self.pending_events.push(Event::Connection {
                status: "OnConnectionLost".into(),
            });
        }
        if let Some((generation, events)) = started {
            self.spawn_forwarder(generation, events);
        }
        result
    }

    fn sync_dialog(&mut self) {
        let mounted = self.auth.conn_mc_text().is_some();
        if mounted != self.dialog_mounted {
            self.dialog_mounted = mounted;
            self.pending_events
                .push(Event::ConnectionDialog { mounted });
        }
    }

    fn spawn_forwarder(&self, generation: u64, events: mpsc::Receiver<LiteEvent>) {
        let tx = self.pump_tx.clone();
        self.io.spawn_blocking(move || {
            while let Ok(event) = events.recv() {
                if !matches!(
                    event,
                    LiteEvent::Phase(
                        Phase::Loading {
                            step: Load::Joining,
                        } | Phase::Ready
                            | Phase::Closed { .. }
                    ) | LiteEvent::Packet { .. }
                ) {
                    continue;
                }
                if tx
                    .send_blocking(PumpMessage::SessionEvent { generation, event })
                    .is_err()
                {
                    break;
                }
            }
        });
    }
}

pub(crate) struct LitePump {
    loader: Rc<LiteLoader>,
    rx: async_channel::Receiver<PumpMessage>,
}

impl LiteLoader {
    pub(crate) fn new(net: Arc<Net>, io: tokio::runtime::Handle) -> (Rc<Self>, LitePump) {
        let http = Arc::new(NetHttpClient::new(net, io.clone()));
        Self::with_http(
            http,
            mira_lite::api::DEFAULT_HOST.to_owned(),
            shared_map_cache(),
            io,
        )
    }

    pub(crate) fn with_http(
        http: Arc<dyn HttpClient>,
        host: String,
        map_cache: MapCache,
        io: tokio::runtime::Handle,
    ) -> (Rc<Self>, LitePump) {
        let (pump_tx, rx) = async_channel::unbounded();
        let loader = Rc::new(Self {
            state: RefCell::new(LiteState {
                auth: LiteAuth::new(http, host, map_cache),
                pump_tx,
                io,
                server_packet_lines: false,
                dialog_mounted: false,
                bank_open: false,
                shop_open: false,
                last_quest_load: None,
                return_info: None,
                pending_events: Vec::new(),
            }),
            moves: Moves::default(),
        });
        let pump = LitePump {
            loader: Rc::clone(&loader),
            rx,
        };
        (loader, pump)
    }

    pub(crate) fn shutdown(&self) {
        self.state.borrow_mut().auth.shutdown();
    }

    fn drain_pending_events(&self, bridge: &Bridge, before_dispatch: &impl Fn()) {
        let events: Vec<Event> = {
            let mut state = self.state.borrow_mut();
            state.sync_dialog();
            std::mem::take(&mut state.pending_events)
        };
        for event in events {
            before_dispatch();
            bridge.publish(event);
        }
    }
}

impl Loader for LiteLoader {
    fn call(&self, callback: &'static str, args: Vec<Value>) -> Result<Value, BridgeError> {
        let mut state = self.state.borrow_mut();
        let result = dispatch::call(&mut state, callback, args);
        state.sync_dialog();
        if !state.pending_events.is_empty() {
            let _ = state.pump_tx.try_send(PumpMessage::Flush);
        }
        result
    }

    fn moves(&self) -> &Moves {
        &self.moves
    }
}

impl LitePump {
    pub(crate) async fn run(self, bridge: Bridge, before_dispatch: impl Fn()) {
        before_dispatch();
        bridge.publish(Event::Loaded);
        while let Ok(message) = self.rx.recv().await {
            self.loader.drain_pending_events(&bridge, &before_dispatch);
            match message {
                PumpMessage::Flush => {}
                PumpMessage::LoginCompleted => {
                    self.loader.state.borrow_mut().auth.poll_login();
                }
                PumpMessage::SessionEvent { generation, event } => {
                    self.apply_event(&bridge, &before_dispatch, generation, event);
                }
            }
            self.loader.drain_pending_events(&bridge, &before_dispatch);
        }
    }

    fn apply_event(
        &self,
        bridge: &Bridge,
        before_dispatch: &impl Fn(),
        generation: u64,
        event: LiteEvent,
    ) {
        let mut to_publish = Vec::new();
        {
            let mut state = self.loader.state.borrow_mut();
            if state.auth.active_generation() != Some(generation) {
                return;
            }
            match event {
                LiteEvent::Phase(Phase::Loading {
                    step: Load::Joining,
                })
                | LiteEvent::Phase(Phase::Ready) => {
                    if state.auth.mark_connected_emitted(generation) {
                        state.auth.hide_conn_mc();
                        to_publish.push(Event::Connection {
                            status: "OnConnection".into(),
                        });
                    }
                }
                LiteEvent::Phase(Phase::Closed { reason }) => {
                    if state.auth.on_closed(generation, &reason) {
                        state.shop_open = false;
                        state.bank_open = false;
                        to_publish.push(Event::Connection {
                            status: "OnConnectionLost".into(),
                        });
                    }
                }
                LiteEvent::Packet {
                    direction: Direction::In,
                    text,
                } => {
                    if let Some(packet) = Response::from_wire(&text) {
                        to_publish.push(Event::ExtensionResponse { packet });
                    }
                    if state.server_packet_lines {
                        to_publish.push(Event::SmartFoxDebug {
                            line: format!("[ RECEIVED ]: {text}"),
                        });
                    }
                }
                LiteEvent::Packet {
                    direction: Direction::Out,
                    text,
                } => {
                    let prefix = if text.starts_with('%') {
                        "[Sending - STR]: "
                    } else if text.starts_with('{') {
                        "[Sending - JSON]: "
                    } else {
                        "[Sending]: "
                    };
                    to_publish.push(Event::SmartFoxDebug {
                        line: format!("{prefix}{text}"),
                    });
                }
                _ => {}
            }
        }
        for event in to_publish {
            before_dispatch();
            bridge.publish(event);
        }
    }
}
