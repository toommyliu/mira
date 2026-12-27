use std::{
    collections::{HashMap, VecDeque},
    time::Duration,
};

use async_channel::{Receiver, Sender};
use mira_protocol::{
    diagnostic,
    wire::{self, Framer, Message},
};
use tokio::time::Instant;

use crate::bridge::{BridgeError, Event, GameAction};

pub(super) enum Incoming {
    Event(Event),
    Message(Message),
}

/// Only the transport writes to the game socket. Credentials never enter the packet log.
#[derive(Default)]
pub(super) struct Transport {
    output: Option<Sender<Vec<u8>>>,
    framer: Framer,
    incoming: VecDeque<Incoming>,
    pub events: VecDeque<Event>,
    pub capture: bool,
    locks: HashMap<GameAction, Instant>,
}

impl Transport {
    pub fn open(&mut self) -> Receiver<Vec<u8>> {
        let (output, rx) = async_channel::bounded(128);
        self.output = Some(output);
        rx
    }

    pub fn reset(&mut self) {
        *self = Self {
            capture: self.capture,
            ..Self::default()
        };
    }

    pub fn write(&self, text: &str) -> Result<(), BridgeError> {
        let bytes =
            wire::frame(text).map_err(|_| BridgeError::Native("Invalid game packet.".into()))?;
        self.output
            .as_ref()
            .ok_or(BridgeError::Stopped)?
            .try_send(bytes)
            .map_err(|error| {
                if error.is_full() {
                    BridgeError::Native("The game connection is busy.".into())
                } else {
                    BridgeError::Stopped
                }
            })
    }

    pub fn send(&mut self, text: String) -> Result<(), BridgeError> {
        self.write(&text)?;
        if let Some(action) = action(&text) {
            self.locks.insert(action, Instant::now() + cooldown(action));
        }
        self.events.push_back(Event::SmartFoxDebug {
            line: format!("[Sending - STR]: {text}"),
        });
        Ok(())
    }

    pub fn deadline(&self, action: GameAction) -> Option<Instant> {
        self.locks
            .get(&action)
            .copied()
            .filter(|at| *at > Instant::now())
    }

    pub fn read(&mut self, bytes: &[u8]) -> Result<(), BridgeError> {
        self.framer
            .push(bytes, |frame| {
                let text = match wire::unpack(frame) {
                    Ok(text) => text,
                    Err(error) => {
                        tracing::debug!(%error, bytes = frame.len(), "unreadable game frame");
                        return;
                    }
                };
                if self.capture {
                    self.incoming
                        .push_back(Incoming::Event(Event::SmartFoxDebug {
                            line: format!("[ RECEIVED ]: {text}"),
                        }));
                }
                match wire::parse(&text) {
                    Ok(message) => self.incoming.push_back(Incoming::Message(message)),
                    Err(wire::DecodeError::Xml(_)) => diagnostic::text("malformed XML", &text),
                    Err(error) => diagnostic::text(error, &text),
                }
            })
            .map_err(|error| {
                tracing::debug!(%error, "unreadable game frame");
                BridgeError::Native(error.to_string())
            })
    }

    pub fn next(&mut self) -> Option<Incoming> {
        // Publishing a packet can send a reply. Drain that reply before
        // exposing the following packet, even if both arrived in one read.
        self.events
            .pop_front()
            .map(Incoming::Event)
            .or_else(|| self.incoming.pop_front())
    }
}

fn action(text: &str) -> Option<GameAction> {
    let mut fields = text.strip_prefix("%xt%zm%")?.split('%');
    match fields.next()? {
        "cmd" => match fields.nth(1)? {
            "tfer" | "goto" => Some(GameAction::Tfer),
            "who" => Some(GameAction::Who),
            _ => None,
        },
        "restRequest" => Some(GameAction::Rest),
        command => GameAction::named(command),
    }
}

pub(super) fn cooldown(action: GameAction) -> Duration {
    use GameAction::*;
    Duration::from_millis(match action {
        Tfer | LoadShop | LoadEnhShop | LoadHairShop | EquipLoadout | WearLoadout | Who => 3_000,
        Rest => 1_900,
        GetQuests | EquipItem | UnequipItem | WearItem => 1_500,
        TryQuestComplete => 1_250,
        BuyItem | SellItem | GetMapItem | AcceptQuest | DoIa => 1_000,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_and_responses_follow_the_wire_order_in_one_read() {
        let mut io = Transport {
            capture: true,
            ..Default::default()
        };
        let _output = io.open();
        io.read(b"%xt%first%-1%\0{\"bad\":\0Z!!!\0%xt%second%-1%\0")
            .unwrap();
        assert!(
            matches!(io.next(), Some(Incoming::Event(Event::SmartFoxDebug {line})) if line.contains("first"))
        );
        assert!(
            matches!(io.next(), Some(Incoming::Message(Message::Xt(xt))) if xt.cmd() == "first")
        );
        io.send("response".into()).unwrap();
        assert!(
            matches!(io.next(), Some(Incoming::Event(Event::SmartFoxDebug {line})) if line.contains("response"))
        );
        assert!(
            matches!(io.next(), Some(Incoming::Event(Event::SmartFoxDebug {line})) if line.contains("bad"))
        );
        assert!(
            matches!(io.next(), Some(Incoming::Event(Event::SmartFoxDebug {line})) if line.contains("second"))
        );
        assert!(
            matches!(io.next(), Some(Incoming::Message(Message::Xt(xt))) if xt.cmd() == "second")
        );
        assert!(io.next().is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn only_written_actions_start_a_lock() {
        let mut io = Transport::default();
        let transfer = wire::encode::transfer_to(
            mira_protocol::AreaId(42),
            "Hero",
            "battleon",
            "Enter",
            "Spawn",
        );
        assert!(io.send(transfer.clone()).is_err());
        assert_eq!(io.deadline(GameAction::Tfer), None);
        let output = io.open();
        io.send(transfer.clone()).unwrap();
        assert_eq!(
            output.recv().await.unwrap(),
            format!("{transfer}\0").as_bytes()
        );
        assert_eq!(
            io.deadline(GameAction::Tfer),
            Some(Instant::now() + Duration::from_secs(3))
        );
        assert_eq!(io.deadline(GameAction::EquipItem), None);
        tokio::time::advance(Duration::from_secs(3)).await;
        assert_eq!(io.deadline(GameAction::Tfer), None);
        assert!(io.send("one\0two".into()).is_err());
        assert!(output.is_empty());
    }
}
