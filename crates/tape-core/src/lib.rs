//! tape-core: the platform-independent heart of Tape.
//!
//! Nothing in this crate touches files, threads or an audio API, so it can run in a
//! native host (tape-engine on Core Audio), offline (mixdown), or in WebAssembly.
//!
//! - [`protocol`]: the commands front ends send and the state they get back.
//! - [`deck`]: the transport state machine plus mixer settings (the "machine").
//! - [`mixer`]: the summing DSP.
//! - [`session`]: the song model (tracks made of recorded segments).
//! - [`time`]: tape counter formatting.

pub mod deck;
pub mod mixer;
pub mod protocol;
pub mod session;
pub mod time;

pub use deck::Deck;
pub use mixer::Mixer;
pub use protocol::*;
pub use session::{Piece, Segment, Session};
