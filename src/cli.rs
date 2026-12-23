//! Argument parsing.

use clap::error::ErrorKind;
use std::path::PathBuf;

use clap::{Parser, Subcommand};
use nocap::recommend::Preference;
use nocap::youtube::Languages;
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
    #[arg(long, conflicts_with_all = ["chapters", "timestamps", "raw"])]
    pub info: bool,

    /// List the video's chapters
    #[arg(long, conflicts_with_all = ["timestamps", "raw"])]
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

    /// Read captions in this language; an existing translation only by its exact code
    #[arg(long, value_name = "CODE", conflicts_with_all = ["info", "chapters"])]
    lang: Option<String>,

    /// Use this audio track; a dub has only the captions recognised from it
    #[arg(long, value_name = "CODE", conflicts_with_all = ["info", "chapters"])]
    audio_lang: Option<String>,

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
    /// Download a model's weights into the Hugging Face Hub cache
    Pull {
        /// Model ID or alias, as shown by `nocap models list`
        model: String,
        /// Suppress progress; errors are still reported
        #[arg(long)]
        quiet: bool,
    },
    /// Delete a model's weights from the Hugging Face Hub cache
    Remove {
        /// Model ID or alias, as shown by `nocap models list`
        model: String,
    },
}

impl Args {
    pub fn languages(&self) -> Languages {
        Languages {
            captions: self.lang.clone(),
            audio: self.audio_lang.clone(),
        }
    }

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
