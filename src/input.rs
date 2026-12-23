//! Turning what the user typed into one YouTube video.

use std::path::Path;

use url::Url;

use crate::{Error, ErrorCode};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Video {
    pub id: String,
    /// Seconds into the video that the link pointed at.
    pub linked_time: Option<u64>,
}

impl Video {
    pub fn canonical_url(&self) -> String {
        format!("https://www.youtube.com/watch?v={}", self.id)
    }
}

/// The input, if it names something that exists on this machine.
pub fn local_path(input: &str) -> Option<&Path> {
    Some(Path::new(input)).filter(|path| path.exists())
}

/// Accepts a video ID, or a watch, mobile, embed, short, Shorts or live link.
pub fn parse(input: &str) -> Result<Video, Error> {
    // Existing paths win over bare IDs; transcripts of them are made elsewhere.
    if local_path(input).is_some() {
        return Err(invalid("local files cannot be inspected"));
    }
    if is_video_id(input) {
        return Ok(Video {
            id: input.to_owned(),
            linked_time: None,
        });
    }

    let url = if input.contains("://") {
        Url::parse(input)
    } else {
        Url::parse(&format!("https://{input}"))
    }
    .map_err(|_| invalid("the input is not a video ID or a YouTube link"))?;

    if !matches!(url.scheme(), "http" | "https") {
        return Err(invalid("only http and https links are supported"));
    }

    let query = |name: &str| {
        url.query_pairs()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.into_owned())
    };
    let segments: Vec<&str> = url
        .path_segments()
        .map(|segments| segments.filter(|s| !s.is_empty()).collect())
        .unwrap_or_default();

    let id = match url.host_str().unwrap_or_default() {
        "youtu.be" => match segments[..] {
            [id] => Some(id.to_owned()),
            _ => None,
        },
        "youtube.com"
        | "www.youtube.com"
        | "m.youtube.com"
        | "youtube-nocookie.com"
        | "www.youtube-nocookie.com" => match segments[..] {
            ["watch"] => query("v"),
            // These two embed paths name a playlist or a channel, not a video.
            ["embed", "videoseries" | "live_stream"] => None,
            ["embed" | "shorts" | "live", id] => Some(id.to_owned()),
            _ => None,
        },
        _ => return Err(invalid("only YouTube links are supported")),
    };
    let id = id
        .filter(|id| is_video_id(id))
        .ok_or_else(|| invalid("the link does not name a YouTube video"))?;

    let linked_time = query("t")
        .or_else(|| query("start"))
        .or_else(|| url.fragment()?.strip_prefix("t=").map(str::to_owned))
        .and_then(|time| parse_linked_time(&time));

    Ok(Video { id, linked_time })
}

fn is_video_id(candidate: &str) -> bool {
    candidate.len() == 11
        && candidate
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// YouTube's link times: `90`, `90s` or `1h2m3s`.
fn parse_linked_time(time: &str) -> Option<u64> {
    if let Ok(seconds) = time.parse() {
        return Some(seconds);
    }
    let mut total: u64 = 0;
    let mut rest = time;
    for (unit, seconds) in [('h', 3600), ('m', 60), ('s', 1)] {
        if let Some((number, tail)) = rest.split_once(unit) {
            total = total.checked_add(number.parse::<u64>().ok()?.checked_mul(seconds)?)?;
            rest = tail;
        }
    }
    (rest.is_empty() && !time.is_empty()).then_some(total)
}

fn invalid(message: &str) -> Error {
    Error::new(
        ErrorCode::InvalidInput,
        message,
        "Pass one YouTube video link or 11-character video ID, with URLs in quotes.",
    )
}
