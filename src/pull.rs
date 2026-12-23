//! Downloading weights into the Hugging Face Hub cache.
//!
//! The bytes go to a partial file only nocap uses, under the lock Hub clients
//! share, and are published by rename once their size and SHA-256 match the
//! catalog. A later run resumes an interrupted partial file.

use std::fs::{self, File};
use std::io::{self, Read, Seek, Write};
use std::os::unix::fs::{OpenOptionsExt, symlink};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use ureq::Agent;
use ureq::http::{Response, header};

use crate::models::{Model, size};
use crate::{Error, ErrorCode, hub, progress};

const HUB: &str = "https://huggingface.co";
const RETRIES: u32 = 2;
/// A server asking for a longer pause than this is left to the caller.
const LONGEST_WAIT: Duration = Duration::from_secs(60);

/// The path of `model`'s verified weights, downloading them if the Hub cache
/// does not have them.
pub fn pull(model: &Model) -> Result<PathBuf, Error> {
    if let Some(path) = model.installed_path()? {
        return Ok(path);
    }
    let remote = Remote::new(model);
    let etag = remote.retrying(|| remote.describe())?;

    let root = hub::cache_dir()?;
    fs::create_dir_all(&root).map_err(|error| hub::unwritable(&root, &error))?;
    let cache = fs::canonicalize(&root).map_err(|error| hub::unreadable(&root, &error))?;
    let repo = hub::repo_folder(&model.repository);
    let waiting = || progress::step("Waiting for another download of these weights");
    let _lock = hub::lock_blob(&cache, &repo, &etag, Some(waiting))?;
    // Whoever held the lock may have finished the job.
    if let Some(path) = model.installed_path()? {
        return Ok(path);
    }

    let blobs = hub::directory(&cache, &Path::new(&repo).join("blobs"))?;
    let blob = blobs.join(&etag);
    if !hub::verified(&cache, &blob, &model.weights)
        .map_err(|error| hub::unreadable(&blob, &error))?
    {
        progress::step(&format!(
            "Downloading {} ({})",
            model.id,
            size(model.weights.size)
        ));
        let partial = blobs.join(format!("{etag}.nocap.incomplete"));
        remote.retrying(|| remote.fetch(&partial))?;
        publish(model, &partial, &blob)?;
    }

    let snapshot = Path::new(&repo).join("snapshots").join(&model.revision);
    let name = &model.weights.filename;
    link(&hub::directory(&cache, &snapshot)?, name, &etag)?;
    Ok(root.join(snapshot).join(name))
}

/// Give the finished partial file the blob's name, if its bytes are right.
fn publish(model: &Model, partial: &Path, blob: &Path) -> Result<(), Error> {
    let fail = |error: io::Error| hub::unwritable(partial, &error);
    let digest = File::open(partial)
        .and_then(|mut file| hub::sha256(&mut file))
        .map_err(fail)?;
    if digest != model.weights.sha256 {
        fs::remove_file(partial).map_err(fail)?;
        return Err(corrupt("the downloaded bytes have the wrong SHA-256"));
    }
    // Replaces a corrupt blob, or the link standing for it, not its target.
    fs::rename(partial, blob).map_err(|error| hub::unwritable(blob, &error))
}

/// Point the snapshot's `name` at the blob, atomically.
fn link(snapshot: &Path, name: &str, etag: &str) -> Result<(), Error> {
    let path = snapshot.join(name);
    let temporary = snapshot.join(format!(".{name}.nocap.{}", std::process::id()));
    symlink(Path::new("../../blobs").join(etag), &temporary)
        .and_then(|()| fs::rename(&temporary, &path))
        .map_err(|error| {
            let _ = fs::remove_file(&temporary);
            hub::unwritable(&path, &error)
        })
}

/// Why one attempt failed, and whether another might not.
enum Failure {
    Transient(Error, Option<Duration>),
    Permanent(Error),
}

impl From<Error> for Failure {
    fn from(error: Error) -> Self {
        Self::Permanent(error)
    }
}

/// One file on the Hub.
struct Remote<'a> {
    model: &'a Model,
    agent: Agent,
    url: String,
    /// The pause before the first retry; it doubles each time.
    backoff: Duration,
}

impl<'a> Remote<'a> {
    fn new(model: &'a Model) -> Self {
        // Tests stand a local server in for the Hub. Release builds compile
        // this out, so no environment can change where weights come from.
        #[cfg(debug_assertions)]
        let test_hub = std::env::var("NOCAP_TEST_HUB").ok();
        #[cfg(not(debug_assertions))]
        let test_hub: Option<String> = None;
        let backoff = match test_hub {
            Some(_) => Duration::from_millis(1),
            None => Duration::from_secs(1),
        };
        let endpoint = test_hub.unwrap_or_else(|| HUB.to_owned());

        // No limit on the whole transfer, only on silence.
        let agent = Agent::config_builder()
            .http_status_as_error(false)
            .https_only(endpoint == HUB)
            .user_agent(concat!("nocap/", env!("CARGO_PKG_VERSION")))
            .timeout_connect(Some(Duration::from_secs(30)))
            .timeout_recv_response(Some(Duration::from_secs(60)))
            .timeout_per_read(Some(Duration::from_secs(60)))
            .build()
            .new_agent();
        let url = format!(
            "{endpoint}/{}/resolve/{}/{}",
            model.repository, model.revision, model.weights.filename
        );
        Self {
            model,
            agent,
            url,
            backoff,
        }
    }

    fn retrying<T>(&self, mut attempt: impl FnMut() -> Result<T, Failure>) -> Result<T, Error> {
        let mut retries = 0;
        loop {
            match attempt() {
                Ok(value) => return Ok(value),
                Err(Failure::Transient(error, wait)) => {
                    let wait = wait.unwrap_or(self.backoff * (1 << retries));
                    if retries == RETRIES || wait > LONGEST_WAIT {
                        return Err(error);
                    }
                    retries += 1;
                    thread::sleep(wait);
                }
                Err(Failure::Permanent(error)) => return Err(error),
            }
        }
    }

    /// The blob name the Hub gives the file, from its own first response
    /// rather than the CDN it redirects to. Refuses a file that the catalog
    /// already shows to be different.
    fn describe(&self) -> Result<String, Failure> {
        let response = self
            .agent
            .head(&self.url)
            .header(header::ACCEPT_ENCODING, "identity")
            .config()
            .max_redirects(0)
            .max_redirects_will_error(false)
            .build()
            .call()
            .map_err(transport)?;
        check_status(&response)?;

        let value = |name: &str| response.headers().get(name)?.to_str().ok();
        let etag = value("x-linked-etag")
            .or_else(|| value("etag"))
            .map(|etag| etag.trim_start_matches("W/").trim_matches('"'))
            // It becomes a file name, so nothing but a hash will do.
            .filter(|etag| matches!(etag.len(), 40 | 64))
            .filter(|etag| etag.bytes().all(|b| b.is_ascii_hexdigit()));
        let length = value("x-linked-size")
            .or_else(|| value("content-length"))
            .and_then(|length| length.parse::<u64>().ok());
        match etag {
            Some(etag)
                if length == Some(self.model.weights.size)
                    && (etag.len() == 40 || etag == self.model.weights.sha256) =>
            {
                Ok(etag.to_owned())
            }
            _ => Err(corrupt("the Hub describes a file that is not the one in the catalog").into()),
        }
    }

    /// Complete `partial`, continuing from whatever it already holds.
    fn fetch(&self, partial: &Path) -> Result<(), Failure> {
        let size = self.model.weights.size;
        let fail = |error: io::Error| Failure::from(hub::unwritable(partial, &error));
        // Only a plain file of a plausible length is worth continuing.
        match fs::symlink_metadata(partial) {
            Ok(metadata) if !metadata.is_file() || metadata.len() > size => {
                fs::remove_file(partial).map_err(fail)?;
            }
            _ => {}
        }
        let mut file = File::options()
            .append(true)
            .create(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(partial)
            .map_err(fail)?;
        let mut have = file.seek(io::SeekFrom::End(0)).map_err(fail)?;
        if have == size {
            return Ok(());
        }

        // Asking the Hub again, not the last redirect: signed addresses expire.
        let mut request = self
            .agent
            .get(&self.url)
            .header(header::ACCEPT_ENCODING, "identity");
        if have > 0 {
            request = request.header(header::RANGE, format!("bytes={have}-"));
        }
        let response = request.call().map_err(transport)?;
        check_status(&response)?;
        if response.status() == 416 {
            file.set_len(0).map_err(fail)?;
            return Err(Failure::Transient(network("the range was refused"), None));
        }
        let resumed = response.status() == 206
            && response
                .headers()
                .get(header::CONTENT_RANGE)
                .and_then(|range| range.to_str().ok())
                .is_some_and(|range| range.starts_with(&format!("bytes {have}-")));
        if !resumed {
            file.set_len(0).map_err(fail)?;
            if response.status() != 200 {
                return Err(Failure::Transient(network("an unexpected range"), None));
            }
            have = 0;
        }

        // One byte more than expected is enough to know it is too long.
        let mut body = response.into_body().into_reader().take(size - have + 1);
        let mut buffer = vec![0; 1 << 16];
        loop {
            let read = body
                .read(&mut buffer)
                .map_err(|error| Failure::Transient(network(&error.to_string()), None))?;
            if read == 0 {
                break;
            }
            file.write_all(&buffer[..read]).map_err(fail)?;
            have += read as u64;
        }
        if have > size {
            fs::remove_file(partial).map_err(fail)?;
            return Err(corrupt("the download is longer than the catalog says").into());
        }
        if have < size {
            return Err(Failure::Transient(
                network("the response ended early"),
                None,
            ));
        }
        Ok(())
    }
}

fn check_status<B>(response: &Response<B>) -> Result<(), Failure> {
    let status = response.status().as_u16();
    let refused = format!("the Hugging Face Hub answered with status {status}");
    match status {
        200..=399 => Ok(()),
        401 | 403 | 404 => Err(Error::new(
            ErrorCode::ModelUnavailable,
            refused,
            "The model may have moved on the Hub; update nocap.",
        )
        .into()),
        408 | 429 | 500.. => {
            let wait = response
                .headers()
                .get(header::RETRY_AFTER)
                .and_then(|wait| wait.to_str().ok()?.parse().ok())
                .map(Duration::from_secs);
            let code = if status == 429 {
                ErrorCode::RateLimited
            } else {
                ErrorCode::NetworkError
            };
            Err(Failure::Transient(
                Error::new(code, refused, "Try again later."),
                wait,
            ))
        }
        // A range past the end of the file, which the caller restarts.
        416 => Ok(()),
        _ => Err(Error::new(ErrorCode::NetworkError, refused, "Try again later.").into()),
    }
}

/// Only I/O and timeout details are repeated: others can quote signed addresses.
fn transport(error: ureq::Error) -> Failure {
    let detail = match &error {
        ureq::Error::Io(error) => error.to_string(),
        ureq::Error::Timeout(_) => "it timed out".to_owned(),
        ureq::Error::HostNotFound => "the host was not found".to_owned(),
        _ => "the connection failed".to_owned(),
    };
    Failure::Transient(network(&detail), None)
}

fn network(detail: &str) -> Error {
    Error::new(
        ErrorCode::NetworkError,
        format!("could not download from the Hugging Face Hub: {detail}"),
        "Check the network connection and run the command again; the download resumes.",
    )
}

fn corrupt(message: &str) -> Error {
    Error::new(
        ErrorCode::ModelIntegrityFailed,
        message,
        "Run the command again; if it keeps failing, update nocap.",
    )
}
