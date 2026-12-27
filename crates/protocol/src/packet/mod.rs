//! Typed game replies shared by Ruffle and Lite. A packet is identified by
//! both its command and its format. Some commands use both JSON and XT.

pub mod combat;
pub mod inventory;
pub mod shops;
pub mod world;

use serde::de::DeserializeOwned;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Json,
    Str,
}

impl Format {
    pub fn read(format: &str) -> Option<Self> {
        match format {
            "json" => Some(Self::Json),
            "str" => Some(Self::Str),
            _ => None,
        }
    }
}

pub trait Packet: DeserializeOwned + 'static {
    const FORMAT: Format;
    const CMD: &'static str;
}
