//! Argument parsing.

use clap::error::ErrorKind;
use clap::{Parser, Subcommand};
use nocap::recommend::Preference;
use nocap::{Error, ErrorCode};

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

    /// Print one JSON document; failures become JSON on stderr
    #[arg(long)]
    pub json: bool,

    /// Show paragraph times in Markdown
    #[arg(long)]
    pub timestamps: bool,

    /// Suppress progress; errors are still reported
    #[arg(long)]
    pub quiet: bool,

    #[command(subcommand)]
    pub command: Option<Command>,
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
    /// Suggest a model for your languages, with installed alternatives
    Recommend {
        /// Usual spoken languages, such as `en,fr`, most important first
        #[arg(long, value_delimiter = ',')]
        languages: Vec<String>,

        /// fast, balanced or accurate
        #[arg(long, default_value = "fast")]
        preference: Preference,

        /// Print one JSON document; failures become JSON on stderr
        #[arg(long)]
        json: bool,
    },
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
