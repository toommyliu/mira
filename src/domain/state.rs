use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use tokio::sync::Notify;

use super::{server_clock::LoginResponse, world::WorldState};
use crate::bridge::{Event, Format};

#[derive(Clone, Debug)]
pub(crate) struct Player {
    pub(crate) name: String,
    pub(crate) id: i32,
}

#[derive(Default, Debug)]
pub(crate) struct Session {
    pub(crate) player: Option<Player>,
    pub(crate) ended: Cell<bool>,
    closed: Notify,
}

impl Session {
    pub(crate) async fn expired(session: Option<&Self>) {
        let Some(session) = session else {
            return std::future::pending().await;
        };
        if !session.ended.get() {
            session.closed.notified().await;
        }
    }
}

#[derive(Default)]
pub(crate) struct TabState {
    session: RefCell<Rc<Session>>,
    pub(crate) world: WorldState,
}

impl TabState {
    pub(crate) fn session(&self) -> Rc<Session> {
        self.session.borrow().clone()
    }

    fn replace_session(&self, player: Option<Player>) {
        let next = Rc::new(Session {
            player,
            ..Session::default()
        });
        let previous = self.session.replace(next);
        previous.ended.set(true);
        previous.closed.notify_waiters();
        self.world.reset();
    }

    pub(crate) fn reset(&self) {
        self.replace_session(None);
    }

    pub(crate) fn observe(&self, event: &Event) {
        match event {
            Event::Connection { .. } | Event::Loaded => {
                self.reset();
                return;
            }
            Event::ExtensionResponse { packet } => {
                if matches!(packet.command(), Some("loginResponse" | "loginIterator")) {
                    let player = (!packet.is_local())
                        .then(|| packet.read::<LoginResponse>())
                        .flatten()
                        .and_then(|login| login.player.clone());
                    self.replace_session(player);
                } else if packet.matches(Format::Str, "multiLoginWarning")
                    || packet.matches(Format::Str, "iterator")
                {
                    self.reset();
                }
                packet.stamp(&self.session.borrow());
            }
            _ => {}
        }
        self.world.observe(event);
    }

    pub(crate) fn before_call(&self, callback: &str) {
        match callback {
            "auth.logout" | "auth.login" | "auth.connectTo" | "skua.connectToServer" => {
                self.reset()
            }
            "flash.setGameObject" | "flash.setGameObjectKey" | "flash.setArrayObject" => {
                self.world.reset()
            }
            _ => {}
        }
    }
}
