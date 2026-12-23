//! How much audio is transcribed without being asked to explicitly.

use std::time::Duration;

use crate::section::Window;
use crate::{Error, ErrorCode};

/// Fails if transcribing the selected part of a recording `duration` seconds
/// long needs `--transcribe`. It needs only the duration, so it comes before
/// any model or audio is downloaded or loaded.
pub fn check(
    duration: Option<f64>,
    selected: Window,
    max: Duration,
    forced: bool,
) -> Result<(), Error> {
    if forced {
        return Ok(());
    }
    let end = duration.map_or(selected.end, |duration| duration.min(selected.end));
    let message = if !end.is_finite() {
        "the duration is unknown, so it may exceed the automatic limit".to_owned()
    } else if end - selected.start > max.as_secs_f64() {
        format!(
            "the selected audio is longer than the automatic limit of {} minutes",
            max.as_secs() / 60
        )
    } else {
        return Ok(());
    };
    Err(Error::new(
        ErrorCode::DurationLimit,
        message,
        "Select a shorter part with --start and --end, or pass --transcribe.",
    ))
}
