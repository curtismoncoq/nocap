//! Argument parsing.

use clap::error::ErrorKind;
use clap::{Parser, Subcommand};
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
        /// Print one JSON document
        #[arg(long)]
        json: bool,
    },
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
