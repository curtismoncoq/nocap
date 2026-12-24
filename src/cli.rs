//! Argument parsing.

use clap::error::ErrorKind;
use std::path::PathBuf;

use clap::{Parser, Subcommand};
use nocap::cache::Reuse;
use nocap::config::Config;
use nocap::recommend::Preference;
use nocap::section::{Selection, parse_time};
use nocap::youtube::Languages;
use nocap::{Credentials, Error, ErrorCode};

/// Readable, attributable transcripts of YouTube videos and local recordings.
#[derive(Parser)]
#[command(
    version,
    args_conflicts_with_subcommands = true,
    subcommand_negates_reqs = true
)]
pub struct Args {
    /// YouTube link (in quotes), video ID or audio or video file; put `--` before an ID starting with `-`
    #[arg(required = true)]
    pub input: Option<String>,

    /// Show metadata, chapters and tracks without downloading media
    #[arg(long, conflicts_with_all = ["chapters", "timestamps", "raw", "Navigation"])]
    pub info: bool,

    /// List the video's chapters
    #[arg(long, conflicts_with_all = ["timestamps", "raw", "Navigation"])]
    pub chapters: bool,

    /// Speech model ID or alias for transcription; does not by itself skip captions [default: chosen for you]
    #[arg(long, value_name = "ID", conflicts_with_all = ["info", "chapters"])]
    pub model: Option<String>,

    /// Transcribe even if there are captions, and however long the audio is
    #[arg(long, conflicts_with_all = ["info", "chapters"])]
    pub transcribe: bool,

    /// Read captions only; never download audio or transcribe
    #[arg(long, conflicts_with_all = ["transcribe", "info", "chapters"])]
    pub captions_only: bool,

    /// Print one JSON document; failures become JSON on stderr
    #[arg(long, overrides_with = "no_json")]
    pub json: bool,

    /// Print Markdown even if the configuration says JSON
    #[arg(long, overrides_with = "json")]
    no_json: bool,

    /// Show paragraph times in Markdown
    #[arg(long, overrides_with = "no_timestamps")]
    pub timestamps: bool,

    /// Leave out paragraph times even if the configuration asks for them
    #[arg(long, overrides_with = "timestamps")]
    no_timestamps: bool,

    /// Print the original caption text, without cleanup
    #[arg(long)]
    pub raw: bool,

    /// Read captions in this language, or say it is what is spoken; never translates
    #[arg(long, value_name = "CODE", conflicts_with_all = ["info", "chapters"])]
    lang: Option<String>,

    /// Use this audio track; a dub has only the captions recognised from it
    #[arg(long, value_name = "CODE", conflicts_with_all = ["info", "chapters"])]
    audio_lang: Option<String>,

    /// Extract again and replace the cached transcript if that succeeds
    #[arg(long, conflicts_with_all = ["no_cache", "info", "chapters"])]
    refresh: bool,

    /// Neither read nor write the transcript cache
    #[arg(long, conflicts_with_all = ["info", "chapters"])]
    no_cache: bool,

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

    /// Use no cookies, even if the configuration names some
    #[arg(long, conflicts_with_all = ["cookies", "cookies_from_browser"])]
    no_cookies: bool,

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
    /// Save your languages and preference by answering questions (optional)
    Setup,
    /// Speech models for local transcription
    #[command(subcommand)]
    Models(Models),
    /// Transcripts kept on this computer
    #[command(subcommand)]
    Cache(Cache),
    /// Check tools, configuration and caches; offline unless --network
    Doctor {
        /// Print one JSON document; failures become JSON on stderr
        #[arg(long)]
        json: bool,
        /// Also check that YouTube and the Hugging Face Hub can be reached
        #[arg(long)]
        network: bool,
    },
}

#[derive(Subcommand)]
pub enum Cache {
    /// List cached transcripts and their size
    List {
        /// Print one JSON document; failures become JSON on stderr
        #[arg(long)]
        json: bool,
    },
    /// Delete cached transcripts; models and configuration stay
    Clear,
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

        /// fast, balanced or accurate [default: fast]
        #[arg(long)]
        preference: Option<Preference>,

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

    /// Whether cookies were asked for on the command line.
    pub fn has_cookie_flags(&self) -> bool {
        self.cookies.is_some() || self.cookies_from_browser.is_some()
    }

    pub fn reuse(&self) -> Reuse {
        if self.no_cache {
            Reuse::Bypass
        } else if self.refresh {
            Reuse::Refresh
        } else {
            Reuse::Cached
        }
    }

    /// Let the flags given override `config`.
    pub fn apply(&self, config: &mut Config) {
        if self.json || self.no_json {
            config.output.json = self.json;
        }
        if self.timestamps || self.no_timestamps {
            config.output.timestamps = self.timestamps;
        }
        if let Some(file) = &self.cookies {
            config.auth = Credentials::CookieFile(file.clone());
        } else if let Some(browser) = &self.cookies_from_browser {
            config.auth = Credentials::Browser(browser.clone());
        } else if self.no_cookies {
            config.auth = Credentials::None;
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
