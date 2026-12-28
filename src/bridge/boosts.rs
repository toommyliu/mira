use std::{cell::RefCell, collections::BTreeMap};

use mira_protocol::{
    model::inventory::Boost,
    packet::inventory::{REPLY_TIMEOUT, TurnInPacket},
};
use tokio::time::Instant;

use super::{BridgeError, Response};

#[derive(Default)]
pub(crate) struct BoostUses(RefCell<BTreeMap<Boost, Pending>>);

struct Pending {
    waiting_for: Option<i32>,
    until: Instant,
}

impl BoostUses {
    pub(crate) fn pending(&self, kind: Boost) -> bool {
        self.0
            .borrow()
            .get(&kind)
            .is_some_and(|entry| entry.until > Instant::now())
    }

    pub(crate) fn send(
        &self,
        kind: Boost,
        item_id: i32,
        send: impl FnOnce() -> Result<bool, BridgeError>,
    ) -> Result<bool, BridgeError> {
        if self.pending(kind) {
            return Ok(false);
        }
        self.0.borrow_mut().insert(
            kind,
            Pending {
                waiting_for: Some(item_id),
                until: Instant::now() + REPLY_TIMEOUT,
            },
        );
        let sent = send();
        if !matches!(sent, Ok(true)) {
            self.0.borrow_mut().remove(&kind);
        }
        sent
    }

    pub(crate) fn observe(&self, packet: &Response) {
        if !packet.is::<TurnInPacket>() {
            return;
        }
        let mut uses = self.0.borrow_mut();
        if uses.is_empty() {
            return;
        }
        let now = Instant::now();
        // Keep the last item per kind until another use replaces it. A late
        // turnIn can still arrive between the caller's timeout and activation.
        for entry in uses.values_mut() {
            if let Some(id) = entry.waiting_for
                && packet
                    .read::<TurnInPacket>()
                    .is_some_and(|reply| reply.took(id))
            {
                // turnIn confirms consumption. Activation can arrive in a later packet.
                entry.waiting_for = None;
                entry.until = now + REPLY_TIMEOUT;
            }
        }
    }

    pub(crate) fn clear(&self) {
        self.0.borrow_mut().clear();
    }
}
