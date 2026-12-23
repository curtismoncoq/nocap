//! Deleting a model's weights from the Hugging Face Hub cache.
//!
//! The cache belongs to every app using the Hub, so only content verified to
//! be these weights goes, only from the model's own real directories, under
//! the lock downloaders hold. A blob in the cache's shared store goes only
//! once its reference list shows that nothing links to it.

use std::ffi::OsStr;
use std::fs::{self, File};
use std::io::{self, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};

use crate::models::{Model, size};
use crate::{Error, ErrorCode, hub};

const SHARED_MARKER: &str = ".huggingface-shared-blobs";

#[derive(Default)]
struct Removal {
    /// Whether anything at all was deleted.
    removed: bool,
    /// Bytes the file system got back.
    freed: u64,
    /// What stayed behind, and why.
    retained: Vec<String>,
}

impl Removal {
    /// Delete one file or link. Its directory must be reachable without
    /// following any link, so it cannot be anywhere but where it says.
    fn delete(&mut self, path: &Path) -> Result<(), Error> {
        let fail = |error: io::Error| hub::unwritable(path, &error);
        let parent = path.parent().unwrap_or(path);
        if fs::canonicalize(parent).map_err(fail)? != parent {
            return Err(Error::new(
                ErrorCode::CacheError,
                format!("{} is reached through a link", path.display()),
                "nocap does not delete through links in the Hugging Face Hub cache.",
            ));
        }
        let metadata = fs::symlink_metadata(path).map_err(fail)?;
        fs::remove_file(path).map_err(fail)?;
        self.removed = true;
        // Deleting a link, or one of several names of a file, frees nothing.
        if metadata.is_file() && metadata.nlink() == 1 {
            self.freed += metadata.len();
        }
        Ok(())
    }
}

/// The output of `models remove`.
pub fn remove(model: &Model) -> Result<String, Error> {
    let mut removal = Removal::default();
    delete_weights(model, &mut removal)?;

    if !removal.removed {
        return Ok(format!("{}: not installed; nothing removed\n", model.id));
    }
    let mut out = format!(
        "{}: removed, freeing {}\nWarning: other apps share the Hugging Face Hub cache \
         and may need to download these weights again.\n",
        model.id,
        size(removal.freed)
    );
    for reason in removal.retained {
        out.push_str(&format!("Retained: {reason}\n"));
    }
    Ok(out)
}

fn delete_weights(model: &Model, removal: &mut Removal) -> Result<(), Error> {
    let root = hub::cache_dir()?;
    let cache = match fs::canonicalize(&root) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        result => result.map_err(|error| hub::unreadable(&root, &error))?,
    };
    let folder = hub::repo_folder(&model.repository);
    let repo = cache.join(&folder);
    if !present(&repo)? {
        return Ok(());
    }
    let snapshots = repo.join("snapshots");
    let blobs = repo.join("blobs");
    for directory in [&repo, &snapshots, &blobs] {
        // Refuse outright rather than half-delete a relocated model.
        if present(directory)? && !hub::real_directory(directory) {
            return Err(Error::new(
                ErrorCode::CacheError,
                format!("{} is not a real directory", directory.display()),
                "nocap does not delete through links in the Hugging Face Hub cache.",
            ));
        }
    }

    // Downloads publish under this lock, so take it before looking around.
    let mut locks = vec![lock(&cache, &folder, &model.weights.sha256)?];

    let is_weights = |path: &Path| {
        hub::verified(&cache, path, &model.weights).map_err(|error| hub::unreadable(path, &error))
    };
    let mut links = Vec::new();
    for path in files(&snapshots)? {
        if is_weights(&path)? {
            links.push(path);
        }
    }
    // Blobs are named by hashes; anything else, such as another download's
    // `.incomplete` file, is not one, whatever it holds.
    let mut weights = Vec::new();
    for path in entries(&blobs)? {
        let name = path.file_name().and_then(OsStr::to_str).unwrap_or_default();
        if is_hash(name) && is_weights(&path)? {
            if name != model.weights.sha256 {
                locks.push(lock(&cache, &folder, name)?);
            }
            weights.push(path);
        }
    }

    // As the Hub does it: snapshot entries first, blobs last. Every entry that
    // refers to these blobs holds these weights, so none is left dangling.
    for path in &links {
        removal.delete(path)?;
        prune(&repo, &snapshots, path)?;
    }

    let mut targets = Vec::new();
    for path in &weights {
        if fs::symlink_metadata(path).is_ok_and(|m| m.is_symlink()) {
            targets.push(fs::canonicalize(path).map_err(|error| hub::unreadable(path, &error))?);
        }
    }
    for path in &weights {
        removal.delete(path)?;
    }
    targets.sort();
    targets.dedup();
    for target in targets {
        if is_store_entry(&cache, &target) {
            sweep(&cache, &target, removal)?;
        } else if target.exists() {
            removal.retained.push(format!(
                "{}: a blob only linked to it, and it is not in the shared store",
                target.display()
            ));
        }
    }

    let partial = blobs.join(format!("{}.nocap.incomplete", model.weights.sha256));
    if present(&partial)? {
        removal.delete(&partial)?;
    }
    Ok(())
}

fn lock(cache: &Path, folder: &str, etag: &str) -> Result<File, Error> {
    hub::lock_blob(cache, folder, etag, None)?.ok_or_else(|| {
        Error::new(
            ErrorCode::CacheError,
            "another process is downloading these weights; nothing was removed",
            "Try again when the download has finished.",
        )
    })
}

fn is_hash(name: &str) -> bool {
    matches!(name.len(), 40 | 64) && name.bytes().all(|b| b.is_ascii_hexdigit())
}

fn present(path: &Path) -> Result<bool, Error> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        result => result
            .map(|_| true)
            .map_err(|error| hub::unreadable(path, &error)),
    }
}

/// The contents of a directory; none if it does not exist.
fn entries(directory: &Path) -> Result<Vec<PathBuf>, Error> {
    if !present(directory)? {
        return Ok(Vec::new());
    }
    fs::read_dir(directory)
        .and_then(|read| read.map(|entry| Ok(entry?.path())).collect())
        .map_err(|error| hub::unreadable(directory, &error))
}

/// Every file and link below `directory`, without following links.
fn files(directory: &Path) -> Result<Vec<PathBuf>, Error> {
    let mut found = Vec::new();
    for path in entries(directory)? {
        if hub::real_directory(&path) {
            found.extend(files(&path)?);
        } else {
            found.push(path);
        }
    }
    Ok(found)
}

/// Drop the snapshot directories `removed` leaves empty, and the refs to a
/// revision that is gone with them.
fn prune(repo: &Path, snapshots: &Path, removed: &Path) -> Result<(), Error> {
    let mut directory = removed.parent();
    while let Some(path) = directory.filter(|path| *path != snapshots) {
        // Fails, harmlessly, unless it is empty.
        if fs::remove_dir(path).is_err() {
            return Ok(());
        }
        if path.parent() == Some(snapshots) {
            let refs = repo.join("refs");
            if hub::real_directory(&refs) {
                for reference in files(&refs)? {
                    let names_it = fs::symlink_metadata(&reference).is_ok_and(|m| m.is_file())
                        && fs::read_to_string(&reference)
                            .is_ok_and(|text| path.file_name() == Some(OsStr::new(text.trim())));
                    if names_it {
                        let _ = fs::remove_file(reference);
                    }
                }
            }
        }
        directory = path.parent();
    }
    Ok(())
}

/// Whether `target`, already canonical, is `blobs/<2 hex>/<xet hash>` in a
/// shared store this layout version marks as its own.
fn is_store_entry(cache: &Path, target: &Path) -> bool {
    let store = cache.join("blobs");
    let name = target
        .file_name()
        .and_then(OsStr::to_str)
        .unwrap_or_default();
    let marker = store.join(SHARED_MARKER);
    name.len() == 64
        && is_hash(name)
        && target.parent() == Some(&store.join(&name[..2]))
        && hub::real_directory(&store)
        && fs::symlink_metadata(&marker).is_ok_and(|m| m.is_file())
        && fs::read_to_string(&marker).is_ok_and(|text| text == "1\n")
}

/// Delete a shared blob if nothing links to it any more.
fn sweep(cache: &Path, blob: &Path, removal: &mut Removal) -> Result<(), Error> {
    let manifest = blob.with_extension("refs");
    let lock = hub::lock_file(&blob.with_extension("lock")).and_then(|file| {
        file.lock()?;
        Ok(file)
    });
    let Ok(_lock) = lock else {
        removal.retained.push(format!(
            "{}: the shared blob could not be locked",
            blob.display()
        ));
        return Ok(());
    };
    let Some(references) = references(cache, blob, &manifest) else {
        removal.retained.push(format!(
            "{}: its list of references is missing or unreadable",
            blob.display()
        ));
        return Ok(());
    };
    if references.is_empty() {
        removal.delete(blob)?;
        return fs::remove_file(&manifest).map_err(|error| hub::unwritable(&manifest, &error));
    }
    // Dropping stale lines is housekeeping; failing to loses nothing.
    let _ = rewrite(&manifest, &references);
    removal.retained.push(format!(
        "{}: shared, still referenced by {}",
        blob.display(),
        references.join(", ")
    ));
    Ok(())
}

/// The manifest's entries that still lead to `blob`. `None` if it cannot be
/// trusted to be complete: then the blob must stay.
fn references(cache: &Path, blob: &Path, manifest: &Path) -> Option<Vec<String>> {
    if !fs::symlink_metadata(manifest).ok()?.is_file() {
        return None;
    }
    let mut references = Vec::new();
    for line in fs::read_to_string(manifest).ok()?.lines() {
        if line.is_empty() {
            continue;
        }
        // `models--org--name/blobs/<etag>`, relative to the cache.
        let parts: Vec<Component> = Path::new(line).components().collect();
        let [
            Component::Normal(_),
            Component::Normal(blobs),
            Component::Normal(_),
        ] = parts[..]
        else {
            return None;
        };
        if blobs != "blobs" {
            return None;
        }
        match fs::canonicalize(cache.join(line)) {
            Ok(target) if target == blob => references.push(line.to_owned()),
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(_) => return None,
        }
    }
    references.sort();
    references.dedup();
    Some(references)
}

/// Atomically, and writable by the other users of a shared cache.
fn rewrite(manifest: &Path, references: &[String]) -> io::Result<()> {
    let directory = manifest.parent().unwrap_or(manifest);
    let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
    for reference in references {
        writeln!(temporary, "{reference}")?;
    }
    temporary
        .as_file()
        .set_permissions(fs::Permissions::from_mode(0o666))?;
    temporary.persist(manifest)?;
    Ok(())
}
