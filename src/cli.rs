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

    /// Show metadata, chapters and tracks without downloading media
    #[arg(long, conflicts_with = "chapters")]
    pub info: bool,

    /// List the video's chapters
    #[arg(long)]
    pub chapters: bool,

    /// Print one JSON document; failures become JSON on stderr
    #[arg(long)]
    pub json: bool,

    /// Show paragraph times in Markdown
    #[arg(long)]
    pub timestamps: bool,

    /// Suppress progress; errors are still reported
    #[arg(long)]
    pub quiet: bool,
}

/// Whether `--json` was passed, known even when the arguments do not parse.
pub fn wants_json() -> bool {
    std::env::args_os()
        .skip(1)
        .take_while(|arg| arg != "--")
        .any(|arg| arg == "--json" || arg.as_encoded_bytes().starts_with(b"--json="))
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
