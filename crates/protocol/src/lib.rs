pub mod encode;
pub mod flex;
mod framer;
mod ids;
pub mod swf_scan;
pub mod wire;

pub use framer::{FrameTooLong, Framer};
pub use ids::*;
pub use wire::{DecodeError, Message, parse, unpack};

pub const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;
