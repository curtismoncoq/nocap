//! What a failed yt-dlp run means, and whether repeating it can help.

use std::time::{Duration, SystemTime};

use crate::{Error, ErrorCode};

pub const RETRIES: u32 = 2;

/// A server asking for longer than this is reported instead of waited for.
const LONGEST_WAIT: u64 = 60;

pub struct Failure {
    pub error: Error,
    /// How long to wait before the next attempt, if there should be one.
    pub retry_after: Option<Duration>,
}

/// `attempt` counts from 0. `stdout` carries the `--print-traffic` output.
/// Nothing yt-dlp printed is repeated: it can contain private URLs and cookies.
pub fn diagnose(stdout: &[u8], stderr: &[u8], authenticated: bool, attempt: u32) -> Failure {
    let stderr = String::from_utf8_lossy(stderr).to_lowercase();
    let lines = |prefix: &str| -> String {
        stderr
            .lines()
            .filter(|line| line.starts_with(prefix))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let errors = lines("error:");

    let (mut error, mut transient) =
        match permanent(&errors, &lines("yt-dlp: error:"), authenticated) {
            Some(error) => (error, false),
            None => transient(&errors)
                // Some causes are only reported as warnings before the final error.
                .or_else(|| transient(&lines("warning:")))
                .map_or_else(
                    || {
                        (
                            extraction_failed("yt-dlp could not extract this video"),
                            false,
                        )
                    },
                    |error| (error, true),
                ),
        };

    let asked = server_delay(stdout);
    if transient && asked > LONGEST_WAIT {
        transient = false;
        error.hint = format!("The server asked to wait {asked} seconds before trying again.");
    }
    let retry_after = (transient && attempt < RETRIES)
        .then(|| retry_unit() * u32::try_from(asked.max(1 << attempt)).unwrap_or(u32::MAX));
    Failure { error, retry_after }
}

/// The wait after failed attempt number `attempt`, counted from 0, when the
/// server asked for none.
pub fn backoff(attempt: u32) -> Duration {
    retry_unit() * (1 << attempt)
}

/// Whether the media itself was refused, rather than the video or captions.
pub fn is_audio_refused(stderr: &[u8]) -> bool {
    String::from_utf8_lossy(stderr)
        .lines()
        .any(|line| line.contains("unable to download video data: HTTP Error 403"))
}

/// What the backoff and server delays are counted in.
fn retry_unit() -> Duration {
    // Tests shrink it so that backoff does not really wait. Release builds
    // compile this out.
    #[cfg(debug_assertions)]
    if let Some(unit) =
        std::env::var_os("NOCAP_TEST_RETRY_UNIT_MS").and_then(|value| value.to_str()?.parse().ok())
    {
        return Duration::from_millis(unit);
    }
    Duration::from_secs(1)
}

pub fn extraction_failed(message: &str) -> Error {
    Error::new(
        ErrorCode::ExtractionFailed,
        message,
        "Check that the video plays in a browser, then update yt-dlp.",
    )
}

/// Failures that repeating the request cannot fix. `errors` is lowercase.
fn permanent(errors: &str, usage: &str, authenticated: bool) -> Option<Error> {
    let has = |texts: &[&str]| texts.iter().any(|text| errors.contains(text));
    let error = |code, message: &str, hint: &str| Some(Error::new(code, message, hint));

    if usage.contains("cookies") || has(&["netscape format cookies file"]) {
        return error(
            ErrorCode::InvalidInput,
            "yt-dlp rejected the cookie source",
            "Pass a Netscape format cookie file, or a browser name listed by `yt-dlp --help`.",
        );
    }
    if has(&[
        "cookies database",
        "cookie database",
        "failed to load cookies",
    ]) {
        return error(
            ErrorCode::AuthRequired,
            "cookies could not be read from the browser",
            "Check the browser and profile name, or export a file and pass --cookies.",
        );
    }
    if has(&["this live event will begin"]) {
        return error(
            ErrorCode::InvalidInput,
            "ongoing and upcoming streams are not supported",
            "Try again after the stream has ended.",
        );
    }
    // These blocks outlast any retry.
    if has(&[
        "rate-limited by youtube",
        "captcha challenge",
        "ip is likely being blocked",
    ]) {
        return error(
            ErrorCode::RateLimited,
            "YouTube is limiting requests from this session",
            "Wait an hour or more before trying again.",
        );
    }
    if has(&[
        "--cookies",
        "private video",
        "members-only",
        "join this channel",
        "channel's members",
        "sign in",
        "only available for registered users",
    ]) {
        return error(
            ErrorCode::AuthRequired,
            "YouTube requires a signed-in account for this request",
            if authenticated {
                "The supplied cookies were not accepted or lack access. Sign in again and retry."
            } else {
                "If you are authorized to view it, pass --cookies FILE or --cookies-from-browser NAME."
            },
        );
    }
    if has(&[
        "video unavailable",
        "video is unavailable",
        "video is not available",
        "video has been removed",
        "available in your country",
        "from your location",
        "geo restriction",
    ]) {
        return error(
            ErrorCode::VideoUnavailable,
            "this video is unavailable, removed or blocked in this region",
            "Check that the link plays in a browser.",
        );
    }
    None
}

fn transient(lines: &str) -> Option<Error> {
    let has = |texts: &[&str]| texts.iter().any(|text| lines.contains(text));

    if has(&["http error 429"]) {
        return Some(Error::new(
            ErrorCode::RateLimited,
            "YouTube is rate limiting requests",
            "Wait a few minutes before trying again.",
        ));
    }
    has(&[
        "http error 5",
        "caused by transporterror",
        "caused by incompleteread",
        "caused by sslerror",
        "caused by proxyerror",
        "failed to resolve",
        "failed to establish a new connection",
        "failed to connect",
        "unable to connect",
        "timed out",
        "connection reset",
        "connection refused",
        "connection aborted",
        "remote end closed",
    ])
    .then(|| {
        Error::new(
            ErrorCode::NetworkError,
            "could not reach YouTube",
            "Check the network connection and try again.",
        )
    })
}

/// The `Retry-After` header in the traffic log, in seconds from now. 0 when
/// there is none. The log also holds cookies, so nothing else is taken from it.
fn server_delay(stdout: &[u8]) -> u64 {
    String::from_utf8_lossy(stdout)
        .lines()
        .filter_map(|line| {
            let (name, value) = line.strip_prefix("header: ")?.split_once(':')?;
            if !name.eq_ignore_ascii_case("retry-after") {
                return None;
            }
            // Dates are case sensitive.
            let value = value.trim();
            value.parse().ok().or_else(|| {
                let date = httpdate::parse_http_date(value).ok()?;
                Some(date.duration_since(SystemTime::now()).ok()?.as_secs())
            })
        })
        .max()
        .unwrap_or(0)
}
