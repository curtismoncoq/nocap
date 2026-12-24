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
