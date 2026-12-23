//! The Hugging Face Hub cache: finding verified weights in it, and the rules
//! for changing it.
//!
//! A file counts only if its size and SHA-256 match, whatever it is called,
//! and only if following its links does not lead out of the cache.
//! Hashing gigabytes is slow, so each digest is remembered against the file's
//! identity (device, inode, size, modification and change times).

use std::env;
use std::fs::{self, File, Metadata, TryLockError};
use std::io::{self, Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::models::Weights;
use crate::{Error, ErrorCode};

/// The path of `weights` in any snapshot of `repository`, preferring `revision`.
pub fn find(repository: &str, revision: &str, weights: &Weights) -> Result<Option<PathBuf>, Error> {
    let cache = cache_dir()?;
    let snapshots = cache.join(repo_folder(repository)).join("snapshots");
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

/// The directory the Hub keeps a model repository in.
pub(crate) fn repo_folder(repository: &str) -> String {
    format!("models--{}", repository.replace('/', "--"))
}

/// `HF_HUB_CACHE`, else `HF_HOME/hub`, else the Hub's default.
pub(crate) fn cache_dir() -> Result<PathBuf, Error> {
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
pub(crate) fn entries(directory: &Path) -> Result<Vec<PathBuf>, Error> {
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

pub(crate) fn verified(cache: &Path, path: &Path, weights: &Weights) -> io::Result<bool> {
    match plausible(cache, path, weights)? {
        Some((target, _)) => Ok(digest(&target)? == weights.sha256),
        None => Ok(false),
    }
}

/// The file `path` stands for, if its place and size allow it to be `weights`.
fn plausible(
    cache: &Path,
    path: &Path,
    weights: &Weights,
) -> io::Result<Option<(PathBuf, Metadata)>> {
    // Follows the links, which may pass through the cache's shared blob store;
    // a dangling one is not an installed file.
    let target = match fs::canonicalize(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        result => result?,
    };
    if !target.starts_with(fs::canonicalize(cache)?) {
        return Ok(None);
    }
    let metadata = fs::metadata(&target)?;
    Ok((metadata.is_file() && metadata.len() == weights.size).then_some((target, metadata)))
}

/// What is known of `weights` in the cache without reading them, best last.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Presence {
    Absent,
    /// A file of the right size whose recorded SHA-256 is wrong.
    Damaged,
    /// A file of the right size that has not been hashed since it last changed.
    Unverified,
    Verified,
}

/// Like [`find`], but never hashes, so it is quick however large the weights.
pub(crate) fn presence(repository: &str, weights: &Weights) -> Result<Presence, Error> {
    let cache = cache_dir()?;
    let snapshots = cache.join(repo_folder(repository)).join("snapshots");
    let mut best = Presence::Absent;
    for directory in entries(&snapshots)? {
        for path in entries(&directory)? {
            let read = plausible(&cache, &path, weights);
            let Some((_, metadata)) = read.map_err(|error| unreadable(&path, &error))? else {
                continue;
            };
            best = best.max(match recorded(&metadata) {
                Some(digest) if digest == weights.sha256 => Presence::Verified,
                Some(_) => Presence::Damaged,
                None => Presence::Unverified,
            });
        }
    }
    Ok(best)
}

/// The SHA-256 of a file, hashing it only if it changed since last time.
fn digest(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let before = file.metadata()?;
    if let Some(digest) = recorded(&before) {
        return Ok(digest);
    }
    let identity = identity(&before);
    let digest = sha256(&mut file)?;

    // Remember it only if the file held still. Failing to remember costs
    // nothing but time, so errors are ignored.
    if self::identity(&file.metadata()?) == identity
        && let Some((records, record)) = record(&before)
    {
        let _ = remember(&records, &record, &format!("{identity}\n{digest}"));
    }
    Ok(digest)
}

/// Where the digest of a file is remembered: the directory and the record.
fn record(file: &Metadata) -> Option<(PathBuf, PathBuf)> {
    let records = user_cache()?.join("nocap/verified");
    let record = records.join(format!("{}-{}", file.dev(), file.ino()));
    Some((records, record))
}

/// The digest remembered for the file as it now is.
fn recorded(file: &Metadata) -> Option<String> {
    let text = fs::read_to_string(record(file)?.1).ok()?;
    let (recorded, digest) = text.split_once('\n')?;
    (recorded == identity(file)).then(|| digest.to_owned())
}

/// The SHA-256 of everything left to read, in lowercase hex.
pub(crate) fn sha256(file: &mut File) -> io::Result<String> {
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 1 << 20];
    loop {
        match file.read(&mut buffer)? {
            0 => break,
            read => hasher.update(&buffer[..read]),
        }
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

/// The directory `relative` below the canonical `cache`, created if need be.
/// Fails rather than pass through a link, which could lead out of the cache.
pub(crate) fn directory(cache: &Path, relative: &Path) -> Result<PathBuf, Error> {
    let mut path = cache.to_owned();
    for part in relative.components() {
        path.push(part);
        match fs::create_dir(&path) {
            Err(error) if error.kind() != io::ErrorKind::AlreadyExists => {
                return Err(unwritable(&path, &error));
            }
            _ => {}
        }
        if !real_directory(&path) {
            return Err(Error::new(
                ErrorCode::CacheError,
                format!("{} is not a real directory", path.display()),
                "nocap does not write or delete through links in the Hugging Face Hub cache.",
            ));
        }
    }
    Ok(path)
}

pub(crate) fn real_directory(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir())
}

/// Open a lock file the way Hub clients do, creating it if missing. It is
/// never deleted: everyone must lock the same file.
pub(crate) fn lock_file(path: &Path) -> io::Result<File> {
    File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
}

/// The lock Hub clients hold while they download the blob `etag`. `waiting`
/// is called before blocking on another holder; without it, a held lock gives
/// `None`.
pub(crate) fn lock_blob(
    cache: &Path,
    repo: &str,
    etag: &str,
    waiting: Option<fn()>,
) -> Result<Option<File>, Error> {
    let path = directory(cache, &Path::new(".locks").join(repo))?.join(format!("{etag}.lock"));
    let fail = |error: io::Error| unwritable(&path, &error);
    let file = lock_file(&path).map_err(fail)?;
    match file.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => {
            let Some(waiting) = waiting else {
                return Ok(None);
            };
            waiting();
            file.lock().map_err(fail)?;
        }
        Err(TryLockError::Error(error)) => return Err(fail(error)),
    }
    Ok(Some(file))
}

pub(crate) fn unwritable(path: &Path, error: &io::Error) -> Error {
    Error::new(
        ErrorCode::CacheError,
        format!("cannot write {}: {error}", path.display()),
        "Check free disk space and the permissions of the Hugging Face Hub cache.",
    )
}

pub(crate) fn identity(file: &Metadata) -> String {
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

pub(crate) fn unreadable(path: &Path, error: &io::Error) -> Error {
    Error::new(
        ErrorCode::CacheError,
        format!("cannot read {}: {error}", path.display()),
        "Check the permissions of the Hugging Face Hub cache.",
    )
}
