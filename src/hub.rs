//! Finding verified weights in the Hugging Face Hub cache.
//!
//! A file counts only if its size and SHA-256 match, whatever it is called,
//! and only if following its links does not lead out of the cache.
//! Hashing gigabytes is slow, so each digest is remembered against the file's
//! identity (device, inode, size, modification and change times).

use std::env;
use std::fs::{self, File, Metadata};
use std::io::{self, Read, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::models::Weights;
use crate::{Error, ErrorCode};

/// The path of `weights` in any snapshot of `repository`, preferring `revision`.
pub fn find(repository: &str, revision: &str, weights: &Weights) -> Result<Option<PathBuf>, Error> {
    let cache = cache_dir()?;
    let snapshots = cache
        .join(format!("models--{}", repository.replace('/', "--")))
        .join("snapshots");
    let mut revisions = entries(&snapshots)?;
    revisions.sort_by_key(|path| (!path.ends_with(revision), path.clone()));

    for directory in revisions {
        let mut files = entries(&directory)?;
        files.sort();
        for path in files {
            if verified(&cache, &path, weights).map_err(|error| unreadable(&path, &error))? {
                return Ok(Some(path));
            }
        }
    }
    Ok(None)
}

/// `HF_HUB_CACHE`, else `HF_HOME/hub`, else the Hub's default.
fn cache_dir() -> Result<PathBuf, Error> {
    if let Some(hub) = variable("HF_HUB_CACHE") {
        return Ok(hub);
    }
    variable("HF_HOME")
        .or_else(|| Some(user_cache()?.join("huggingface")))
        .map(|home| home.join("hub"))
        .ok_or_else(|| {
            Error::new(
                ErrorCode::CacheError,
                "cannot locate the Hugging Face Hub cache",
                "Set HOME or HF_HUB_CACHE.",
            )
        })
}

fn user_cache() -> Option<PathBuf> {
    variable("XDG_CACHE_HOME").or_else(|| Some(variable("HOME")?.join(".cache")))
}

fn variable(name: &str) -> Option<PathBuf> {
    env::var_os(name)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

/// The contents of a directory; none if it does not exist.
fn entries(directory: &Path) -> Result<Vec<PathBuf>, Error> {
    let read = || -> io::Result<Vec<PathBuf>> {
        fs::read_dir(directory)?
            .map(|entry| Ok(entry?.path()))
            .collect()
    };
    match read() {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        result => result.map_err(|error| unreadable(directory, &error)),
    }
}

fn verified(cache: &Path, path: &Path, weights: &Weights) -> io::Result<bool> {
    // Follows the links, which may pass through the cache's shared blob store;
    // a dangling one is not an installed file.
    let target = match fs::canonicalize(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        result => result?,
    };
    if !target.starts_with(fs::canonicalize(cache)?) {
        return Ok(false);
    }
    let metadata = fs::metadata(&target)?;
    if !metadata.is_file() || metadata.len() != weights.size {
        return Ok(false);
    }
    Ok(digest(&target)? == weights.sha256)
}

/// The SHA-256 of a file, hashing it only if it changed since last time.
fn digest(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let before = file.metadata()?;
    let identity = identity(&before);
    let records = user_cache().map(|cache| cache.join("nocap/verified"));
    let record = records
        .as_ref()
        .map(|dir| dir.join(format!("{}-{}", before.dev(), before.ino())));

    if let Some(text) = record.as_ref().and_then(|r| fs::read_to_string(r).ok())
        && let Some((recorded, digest)) = text.split_once('\n')
        && recorded == identity
    {
        return Ok(digest.to_owned());
    }

    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 1 << 20];
    loop {
        match file.read(&mut buffer)? {
            0 => break,
            read => hasher.update(&buffer[..read]),
        }
    }
    let digest: String = hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();

    // Remember it only if the file held still. Failing to remember costs
    // nothing but time, so errors are ignored.
    if self::identity(&file.metadata()?) == identity
        && let (Some(records), Some(record)) = (records, record)
    {
        let _ = remember(&records, &record, &format!("{identity}\n{digest}"));
    }
    Ok(digest)
}

fn identity(file: &Metadata) -> String {
    format!(
        "{} {} {} {}.{} {}.{}",
        file.dev(),
        file.ino(),
        file.len(),
        file.mtime(),
        file.mtime_nsec(),
        file.ctime(),
        file.ctime_nsec(),
    )
}

/// Atomic, so that concurrent processes never read half a record.
fn remember(directory: &Path, record: &Path, contents: &str) -> io::Result<()> {
    fs::create_dir_all(directory)?;
    let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
    temporary.write_all(contents.as_bytes())?;
    temporary.persist(record)?;
    Ok(())
}

fn unreadable(path: &Path, error: &io::Error) -> Error {
    Error::new(
        ErrorCode::CacheError,
        format!("cannot read {}: {error}", path.display()),
        "Check the permissions of the Hugging Face Hub cache.",
    )
}
