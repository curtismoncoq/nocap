//! Credentials the user supplies for videos they are authorized to view.

use std::cell::Cell;
use std::ffi::OsString;
use std::fs::{self, OpenOptions, Permissions};
use std::io::{self, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::PathBuf;
use std::thread;

use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
use signal_hook::iterator::Signals;
use tempfile::TempDir;

use crate::{Error, ErrorCode};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Credentials {
    #[default]
    None,
    /// A Netscape format cookie file.
    CookieFile(PathBuf),
    /// A browser to read cookies from, as `yt-dlp --cookies-from-browser` takes it.
    Browser(String),
}

impl Credentials {
    /// Authenticated results can be private, so they must not be cached.
    pub fn is_authenticated(&self) -> bool {
        *self != Self::None
    }
}

/// Credentials made ready for the yt-dlp runs of one request.
pub(crate) struct Session {
    pub authenticated: bool,
    /// Set when a run succeeds but says it left captions out for lack of a PO
    /// token, so that their absence means nothing.
    pub captions_withheld: Cell<bool>,
    /// Options that must follow, and so override, the isolating `--no-cookies`.
    pub args: Vec<OsString>,
    /// Holds the cookie copy and removes it when dropped.
    _private: Option<TempDir>,
}

impl Session {
    pub fn open(credentials: &Credentials) -> Result<Self, Error> {
        let mut private = None;
        let args = match credentials {
            Credentials::None => Vec::new(),
            Credentials::Browser(name) => vec!["--cookies-from-browser".into(), name.into()],
            Credentials::CookieFile(file) => {
                // yt-dlp writes back to the file it is given, so it gets a copy.
                let cookies = fs::read(file).map_err(|error| {
                    Error::new(
                        ErrorCode::InvalidInput,
                        format!("cannot read the cookie file: {}", error.kind()),
                        "Give --cookies or auth.cookies the path of a Netscape format cookie file.",
                    )
                })?;
                let (dir, copy) = private_copy(&cookies).map_err(|error| {
                    Error::new(
                        ErrorCode::IoError,
                        error.to_string(),
                        "Check free disk space and permissions.",
                    )
                })?;
                private = Some(dir);
                vec!["--cookies".into(), copy.into()]
            }
        };
        Ok(Self {
            authenticated: credentials.is_authenticated(),
            captions_withheld: Cell::new(false),
            args,
            _private: private,
        })
    }
}

/// Write `cookies` where only this user can read them.
fn private_copy(cookies: &[u8]) -> io::Result<(TempDir, PathBuf)> {
    let dir = tempfile::Builder::new()
        .permissions(Permissions::from_mode(0o700))
        .tempdir()?;
    remove_if_cancelled(dir.path().to_owned())?;
    let path = dir.path().join("cookies.txt");
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)?
        .write_all(cookies)?;
    Ok((dir, path))
}

/// A signal ends the process without dropping anything, so remove `dir` first.
fn remove_if_cancelled(dir: PathBuf) -> io::Result<()> {
    let mut signals = Signals::new([SIGHUP, SIGINT, SIGTERM])?;
    thread::spawn(move || {
        if let Some(signal) = signals.forever().next() {
            let _ = fs::remove_dir_all(dir);
            let _ = signal_hook::low_level::emulate_default_handler(signal);
        }
    });
    Ok(())
}
