//! Core of nocap. Nothing here depends on argument parsing.

pub mod error;
pub mod hub;
pub mod input;
pub mod json;
pub mod models;
pub mod output;
pub mod progress;
pub mod pull;
pub mod remove;
pub mod transcript;
pub mod youtube;

pub use error::{Error, ErrorCode};

/// The transcript of one YouTube link or video ID.
pub fn retrieve(input: &str) -> Result<transcript::Transcript, Error> {
    youtube::retrieve(&input::parse(input)?)
}
