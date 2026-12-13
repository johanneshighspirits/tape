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
//! - [`level`]: gain advice from a level check.
//! - [`mmc`]: MIDI Machine Control messages (remote transport).
//! - [`remote`]: what a remote (MIDI, phone) can ask the transport to do.
//! - [`tape`]: tape saturation on playback.

pub mod deck;
pub mod level;
pub mod mixer;
pub mod mmc;
pub mod protocol;
pub mod remote;
pub mod session;
pub mod tape;
pub mod time;

pub use deck::Deck;
pub use mixer::Mixer;
pub use protocol::*;
pub use session::{Piece, Segment, Session};
pub use tape::Tape;
