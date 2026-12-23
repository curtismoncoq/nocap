//! Core of nocap. Nothing here depends on argument parsing.

pub mod access;
pub mod audio;
pub mod cache;
pub mod choose;
pub mod cleanup;
pub mod config;
pub mod doctor;
pub mod error;
mod failure;
pub mod hub;
pub mod inference;
pub mod input;
pub mod json;
pub mod language;
pub mod limit;
pub mod local;
pub mod models;
pub mod output;
pub mod progress;
pub mod pull;
pub mod recommend;
pub mod remove;
pub mod section;
pub mod setup;
mod slot;
pub mod storage;
mod tag;
pub mod temp;
pub mod transcript;
mod transcriptions;
pub mod youtube;

pub use access::Credentials;
pub use error::{Error, ErrorCode};

/// Metadata, chapters and tracks of one YouTube link or video ID.
pub fn inspect(input: &str, credentials: &Credentials) -> Result<youtube::Info, Error> {
    youtube::inspect(&input::parse(input)?, credentials)
}

/// The transcript of one YouTube link or video ID.
pub fn retrieve(
    input: &str,
    credentials: &Credentials,
    languages: &youtube::Languages,
    reuse: cache::Reuse,
    options: &youtube::Options,
) -> Result<transcript::Transcript, Error> {
    youtube::retrieve(
        &input::parse(input)?,
        credentials,
        languages,
        reuse,
        options,
    )
}
