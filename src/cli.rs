//! Argument parsing.

use clap::Parser;
use clap::error::ErrorKind;
use nocap::{Error, ErrorCode};

/// Readable, attributable transcripts of YouTube videos.
#[derive(Parser)]
#[command(version)]
pub struct Args {
    /// YouTube link (in quotes) or video ID; put `--` before an ID starting with `-`
    pub input: String,
    /// Print the original caption text, without cleanup
    #[arg(long)]
    pub raw: bool,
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
