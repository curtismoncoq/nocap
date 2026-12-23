//! Argument parsing.

use clap::Parser;
use clap::error::ErrorKind;
use std::path::PathBuf;

use nocap::{Credentials, Error, ErrorCode};

/// Readable, attributable transcripts of YouTube videos.
#[derive(Parser)]
#[command(version)]
pub struct Args {
    /// YouTube link (in quotes) or video ID; put `--` before an ID starting with `-`
    pub input: String,

    /// Netscape cookie file, for videos you are authorized to view; it is not modified
    #[arg(long, value_name = "FILE", conflicts_with = "cookies_from_browser")]
    cookies: Option<PathBuf>,

    /// Browser to read cookies from: NAME[+KEYRING][:PROFILE][::CONTAINER]
    #[arg(long, value_name = "NAME")]
    cookies_from_browser: Option<String>,
}

impl Args {
    pub fn credentials(&self) -> Credentials {
        match (&self.cookies, &self.cookies_from_browser) {
            (Some(file), _) => Credentials::CookieFile(file.clone()),
            (None, Some(browser)) => Credentials::Browser(browser.clone()),
            (None, None) => Credentials::None,
        }
    }
}

/// `Ok(None)` when help or version was requested and has been printed.
pub fn parse() -> Result<Option<Args>, Error> {
    match Args::try_parse() {
        Ok(args) => Ok(Some(args)),
        Err(error)
            if matches!(
                error.kind(),
                ErrorKind::DisplayHelp | ErrorKind::DisplayVersion
            ) =>
        {
            let _ = error.print();
            Ok(None)
        }
        Err(error) => {
            let message = error.render().to_string();
            Err(Error::new(
                ErrorCode::InvalidInput,
                message.trim_start_matches("error: ").trim_end(),
                "Run `nocap --help`.",
            ))
        }
    }
}
