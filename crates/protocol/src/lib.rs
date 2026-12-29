pub mod auth;
pub mod clock;
pub mod encode;
pub mod flex;
mod framer;
mod ids;
pub mod map_cache;
pub mod session;
pub mod swf_scan;
#[cfg(feature = "testing")]
pub mod testing;
pub mod wire;
pub mod world;

pub use clock::{Clock, ManualClock, SystemClock};
pub use framer::{FrameTooLong, Framer};
pub use ids::*;
pub use wire::{DecodeError, Message, parse, unpack};
pub use world::{World, WorldEvent};

pub const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;
