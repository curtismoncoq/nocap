//! Argument parsing.

use clap::error::ErrorKind;
use std::path::PathBuf;

use clap::{Parser, Subcommand};
use nocap::section::{Selection, parse_time};
use nocap::{Credentials, Error, ErrorCode};

/// Readable, attributable transcripts of YouTube videos.
#[derive(Parser)]
#[command(
    version,
    args_conflicts_with_subcommands = true,
    subcommand_negates_reqs = true
)]
pub struct Args {
    /// YouTube link (in quotes) or video ID; put `--` before an ID starting with `-`
    #[arg(required = true)]
    pub input: Option<String>,

    /// Show metadata, chapters and tracks without downloading media
    #[arg(long, conflicts_with_all = ["chapters", "timestamps", "raw", "Navigation"])]
    pub info: bool,

    /// List the video's chapters
    #[arg(long, conflicts_with_all = ["timestamps", "raw", "Navigation"])]
    pub chapters: bool,

    /// Print one JSON document; failures become JSON on stderr
    #[arg(long)]
    pub json: bool,

    /// Show paragraph times in Markdown
    #[arg(long)]
    pub timestamps: bool,

    /// Print the original caption text, without cleanup
    #[arg(long)]
    pub raw: bool,

    #[command(flatten)]
    pub navigation: Navigation,

    /// Suppress progress; errors are still reported
    #[arg(long)]
    pub quiet: bool,

    /// Netscape cookie file, for videos you are authorized to view; it is not modified
    #[arg(long, value_name = "FILE", conflicts_with = "cookies_from_browser")]
    cookies: Option<PathBuf>,

    /// Browser to read cookies from: NAME[+KEYRING][:PROFILE][::CONTAINER]
    #[arg(long, value_name = "NAME")]
    cookies_from_browser: Option<String>,

    #[command(subcommand)]
    pub command: Option<Command>,
}

/// Which part of the transcript to print.
#[derive(clap::Args)]
pub struct Navigation {
    /// Start here: seconds, MM:SS or HH:MM:SS of the original video
    #[arg(long, value_name = "T", value_parser = parse_time)]
    start: Option<f64>,

    /// Stop before this time
    #[arg(long, value_name = "T", value_parser = parse_time)]
    end: Option<f64>,

    /// Print one chapter, numbered from 1; to continue it, use the printed --start and --end
    #[arg(long, value_name = "N", conflicts_with_all = ["start", "end", "from_url_time"])]
    chapter: Option<usize>,

    /// Start at the time in the link
    #[arg(long, conflicts_with = "start")]
    from_url_time: bool,

    /// Limit the transcript text to N characters and say where to continue
    #[arg(long, value_name = "N", value_parser = clap::builder::RangedU64ValueParser::<usize>::new().range(1..))]
    max_chars: Option<usize>,
}

impl Navigation {
    pub fn selection(&self) -> Selection {
        Selection {
            start: self.start,
            end: self.end,
            chapter: self.chapter,
            from_url_time: self.from_url_time,
            max_chars: self.max_chars,
        }
    }
}

#[derive(Subcommand)]
pub enum Command {
    /// Speech models for local transcription
    #[command(subcommand)]
    Models(Models),
}

#[derive(Subcommand)]
pub enum Models {
    /// List supported models and which are installed in the Hugging Face Hub cache
    List {
        /// Print one JSON document; failures become JSON on stderr
        #[arg(long)]
        json: bool,
    },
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
