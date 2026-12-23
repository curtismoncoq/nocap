//! Core of nocap. Nothing here depends on argument parsing.

pub mod error;
pub mod input;
pub mod json;
pub mod output;
pub mod progress;
pub mod transcript;
pub mod youtube;

pub use error::{Error, ErrorCode};

/// Metadata, chapters and tracks of one YouTube link or video ID.
pub fn inspect(input: &str) -> Result<youtube::Info, Error> {
    youtube::inspect(&input::parse(input)?)
}

/// The transcript of one YouTube link or video ID.
pub fn retrieve(input: &str) -> Result<transcript::Transcript, Error> {
    youtube::retrieve(&input::parse(input)?)
}
