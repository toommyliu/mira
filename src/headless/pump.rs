use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use mira_protocol::{
    Message, WorldEvent, parse,
    session::{DisconnectReason, Phase, SessionEvent, SessionEvents, SessionHandle},
};

use super::{ProtocolBackend, Result, Session, auth::Login, client::ClientState};
use crate::{
    bridge::{Event, Format, GameAction, PacketsBackend, Response},
    domain::{Readiness, world},
};

pub(super) struct Connection {
    pub client: ClientState,
    pub handle: SessionHandle,
    pub server: String,
    pub readiness: Cell<Readiness>,
    ready: Cell<bool>,
    map_loaded: Cell<bool>,
    departures: RefCell<Vec<Rc<str>>>,
}

impl Connection {
    pub fn new(handle: SessionHandle, server: String) -> Self {
        Self {
            client: ClientState::default(),
            handle,
            server,
            readiness: Cell::new(Readiness::Offline),
            ready: Cell::default(),
            map_loaded: Cell::default(),
            departures: RefCell::default(),
        }
    }

    fn loaded(&self) {
        if self.ready.get() && self.map_loaded.get() {
            self.readiness.set(Readiness::Ready);
        }
    }

    fn area_changed(&self) {
        self.client.reset();
        self.map_loaded
            .set(self.handle.with_world(|w| w.room.filename.is_empty()));
        self.readiness.set(Readiness::InWorld);
        self.loaded();
    }

    fn suppress(&self, text: &str) -> bool {
        let mut departures = self.departures.borrow_mut();
        let Some(i) = departures.iter().position(|s| &**s == text) else {
            return false;
        };
        departures.remove(i);
        true
    }
}

impl Session {
    pub(super) fn status(&self, status: &str) {
        self.deliver(Event::Connection {
            status: status.into(),
        });
    }

    pub(super) fn readiness(&self) -> Readiness {
        self.connection
            .borrow()
            .as_ref()
            .map_or(Readiness::Offline, |link| link.readiness.get())
    }

    fn on_phase(&self, link: &Connection, phase: Phase) {
        match phase {
            Phase::Handshaking => {
                if link.readiness.replace(Readiness::Connected) == Readiness::Offline {
                    self.status("OnConnection");
                }
            }
            Phase::Connecting | Phase::LoggingIn | Phase::Loading => {}
            Phase::Ready => {
                link.ready.set(true);
                link.loaded();
            }
            Phase::Closed(reason) => {
                self.login.replace(match reason {
                    DisconnectReason::Kicked { secs } => Login::Kicked {
                        until: self.now().saturating_add(i64::from(secs) * 1000),
                    },
                    _ => Login::Offline,
                });
            }
        }
    }

    pub(super) async fn pump(self: &Rc<Self>, link: Rc<Connection>, mut events: SessionEvents) {
        let mut processed = 0;
        while let Some(event) = events.recv().await {
            match event {
                SessionEvent::Phase(phase) => {
                    let closed = matches!(phase, Phase::Closed(_));
                    self.on_phase(&link, phase);
                    if closed {
                        break;
                    }
                }
                SessionEvent::Inbound(text) => {
                    if self.server_lines.get() {
                        self.deliver(Event::SmartFoxDebug {
                            line: format!("[ RECEIVED ]: {text}"),
                        });
                    }
                    self.response(&link, &text);
                }
                SessionEvent::Injected(text) => self.response(&link, &text),
                SessionEvent::Outbound(text) => {
                    if !link.suppress(&text) {
                        self.deliver(sent(&text));
                    }
                }
                SessionEvent::World(event) => match event {
                    WorldEvent::AreaChanged => link.area_changed(),
                    WorldEvent::BoostChanged(boost) => self.boost_changed(&link, boost),
                    WorldEvent::MonsterRespawned(id) => self.respawn_monster(&link, id),
                    _ => {}
                },
                SessionEvent::MapLoaded | SessionEvent::MapFailed => {
                    link.map_loaded.set(true);
                    link.loaded();
                }
            }
            processed += 1;
            if processed == 64 {
                processed = 0;
                if !events.is_empty() {
                    tokio::task::yield_now().await;
                }
            }
        }
        link.client.reset();
        self.connection.take();
        self.status(if link.readiness.get() == Readiness::Offline {
            "OnConnectionFailed"
        } else {
            "OnConnectionLost"
        });
    }

    fn response(self: &Rc<Self>, link: &Rc<Connection>, text: &str) {
        if text.starts_with('<') {
            return;
        }
        let (format, command, text) = match parse(text) {
            Ok(Message::Json { cmd, data }) => (
                Format::Json,
                cmd.into_owned(),
                format!(r#"{{"type":"json","dataObj":{}}}"#, data.get()),
            ),
            Ok(Message::Xt(xt)) => {
                let room = xt.room.to_string();
                let fields: Vec<_> = [xt.cmd, &room].into_iter().chain(xt.args()).collect();
                (
                    Format::Str,
                    xt.cmd.into(),
                    format!(
                        r#"{{"type":"str","dataObj":{}}}"#,
                        serde_json::to_string(&fields).unwrap()
                    ),
                )
            }
            _ => return,
        };
        self.observe(link, &command);
        self.deliver(Event::ExtensionResponse {
            packet: Response::from_parts(Some(format), Some(command), text),
        });
    }
}

fn sent(packet: &str) -> Event {
    Event::SmartFoxDebug {
        line: format!("[Sending - STR]: {packet}"),
    }
}

impl ProtocolBackend<'_> {
    pub(super) fn packet(&self, packet: String) -> Result<()> {
        let text = packet.strip_suffix('\0').unwrap_or(&packet);
        let event = sent(text);
        if world::departure::<&str>(&event).is_none() {
            return self.send(async move |h| h.send_raw(&packet).await);
        }
        let link = self.connection()?;
        let text: Rc<str> = text.into();
        link.departures.borrow_mut().push(text.clone());
        self.session
            .submit(async move {
                let result = link.handle.send_raw(&text).await;
                if result.is_err() {
                    link.departures
                        .borrow_mut()
                        .retain(|s| !Rc::ptr_eq(s, &text));
                }
                result
            })
            .map_err(|e| self.error(e))?;
        self.connection()?.client.disengage();
        self.session.deliver(event);
        Ok(())
    }
}

impl PacketsBackend for ProtocolBackend<'_> {
    fn send_to_client(&self, packet: String, kind: String) -> Result<()> {
        if !matches!(
            (kind.as_str(), packet.as_bytes().first()),
            ("json", Some(b'{')) | ("str", Some(b'%')) | ("xml", Some(b'<'))
        ) {
            return Err(self.error("invalid client packet type"));
        }
        self.send(async move |h| h.inject_client_packet(&packet).await)
    }

    fn send_to_server(&self, packet: String) -> Result<()> {
        let action = match parse(packet.trim_end_matches('\0')) {
            Ok(Message::Xt(xt)) => match xt.cmd {
                "cmd" => xt.arg(0).and_then(GameAction::named),
                "ia" | "castr" => Some(GameAction::DoIA),
                "restRequest" => Some(GameAction::Rest),
                "enhanceItemShop" => Some(GameAction::BuyItem),
                name => GameAction::named(name),
            },
            _ => None,
        };
        if let Some(action) = action {
            if !self.action(action, || self.packet(packet))? {
                return Err(self.error("action is cooling down"));
            }
            Ok(())
        } else {
            self.packet(packet)
        }
    }

    fn set_server_lines(&self, enabled: bool) -> Result<()> {
        self.session.server_lines.set(enabled);
        Ok(())
    }
}
