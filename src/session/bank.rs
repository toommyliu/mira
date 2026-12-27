use std::rc::{Rc, Weak};

use mira_protocol::state::inventory::BankSnapshot;
use serde_json::Value;

use super::{Session, Shared, packets::SessionIdentity};

/// The URLLoader can finish after logout, or even after another character signs in.
pub(crate) struct BankRequest {
    session: Weak<Shared>,
    identity: Weak<SessionIdentity>,
    character: i64,
    snapshot: BankSnapshot,
}

impl Session {
    pub(crate) fn bank_request(&self, character: i64) -> Option<BankRequest> {
        let mut game = self.0.game.borrow_mut();
        (game.world.char_id() == Some(character)).then(|| BankRequest {
            snapshot: game.inventory.begin_bank_load(),
            session: Rc::downgrade(&self.0),
            identity: Rc::downgrade(&self.0.identity.borrow()),
            character,
        })
    }
}

impl BankRequest {
    pub(crate) fn receive(&self, bytes: &[u8]) {
        if bytes.len() > mira_protocol::wire::MAX_MESSAGE_BYTES {
            return;
        }
        let (Some(session), Some(identity)) = (self.session.upgrade(), self.identity.upgrade())
        else {
            return;
        };
        if !Rc::ptr_eq(&identity, &session.identity.borrow()) {
            return;
        }
        let mut game = session.game.borrow_mut();
        if game.world.char_id() != Some(self.character) {
            return;
        }
        match serde_json::from_slice::<Vec<Value>>(bytes) {
            Ok(rows) => game.inventory.finish_bank_load(self.snapshot, &rows),
            Err(error) => tracing::debug!(
                line = error.line(),
                column = error.column(),
                bytes = bytes.len(),
                "unreadable bank response"
            ),
        }
    }
}

// Ruffle may cancel a request without reading any of its response.
impl Drop for BankRequest {
    fn drop(&mut self) {
        if let (Some(session), Some(identity)) = (self.session.upgrade(), self.identity.upgrade())
            && Rc::ptr_eq(&identity, &session.identity.borrow())
            && let Ok(mut game) = session.game.try_borrow_mut()
        {
            game.inventory.cancel_bank_load(self.snapshot);
        }
    }
}
