mod cli;

use std::io::{self, Write};
use std::process::ExitCode;

use nocap::cache::Reuse;
use nocap::section::{self, Section, Selection};
use nocap::transcript::Source;
use nocap::youtube::{self, Inference, Languages};
use nocap::{
    Error, ErrorCode, config, doctor, input, json, language, local, models, output, progress, pull,
    recommend, remove, setup, storage,
};

fn main() -> ExitCode {
    let mut as_json = cli::wants_json();
    match run(&mut as_json) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            // Nothing useful can be done if stderr itself is gone.
            let report = if as_json {
                json::error(&error)
            } else {
                output::error(&error)
            };
            let _ = io::stderr().write_all(report.as_bytes());
            ExitCode::from(error.code.exit_status())
        }
    }
}

fn run(as_json: &mut bool) -> Result<(), Error> {
    let Some(args) = cli::parse()? else {
        return Ok(());
    };
    match args.command {
        Some(cli::Command::Models(command)) => return print(&run_models(command)?),
        Some(cli::Command::Setup) => return print(&setup::run()?),
        Some(cli::Command::Cache(cli::Cache::List { json })) => {
            return print(&storage::list(json)?);
        }
        Some(cli::Command::Cache(cli::Cache::Clear)) => return print(&storage::clear()?),
        Some(cli::Command::Doctor { json, network }) => {
            let report = doctor::run(network);
            print(&report.render(json))?;
            return report.failure().map_or(Ok(()), Err);
        }
        None => {}
    }
    let mut config = config::load()?;
    args.apply(&mut config);
    *as_json = config.output.json;
    if !args.quiet && !*as_json {
        progress::enable();
    }
    let result = if args.info || args.chapters {
        input::parse(args.input.as_deref().unwrap_or_default())
            .and_then(|video| youtube::inspect(&video, &config.auth))
            .map(|info| match (args.info, *as_json) {
                (true, true) => json::info(&info),
                (true, false) => output::info(&info),
                (false, true) => json::chapters(&info),
                (false, false) => output::chapters(&info),
            })
    } else {
        transcript(&args, &config, *as_json)
    };
    progress::finish();
    print(&result?)
}

fn run_models(command: cli::Models) -> Result<String, Error> {
    match command {
        cli::Models::List { json } => models::list(json),
        cli::Models::Recommend {
            languages,
            preference,
            json,
        } => {
            let config = config::load()?;
            let languages = if languages.is_empty() {
                config.languages
            } else {
                // Unknown codes stay, to be reported as uncovered.
                languages
                    .into_iter()
                    .map(|given| language::code(&given).unwrap_or(given))
                    .collect()
            };
            recommend::report(&languages, preference.unwrap_or(config.preference), json)
        }
        cli::Models::Pull { model, quiet } => {
            let model = models::resolve(&model)?;
            if !quiet {
                progress::enable();
            }
            let path = pull::pull(&model);
            progress::finish();
            Ok(format!("{}: installed at {}\n", model.id, path?.display()))
        }
        cli::Models::Remove { model } => remove::remove(&models::resolve(&model)?),
    }
}

fn transcript(args: &cli::Args, config: &config::Config, as_json: bool) -> Result<String, Error> {
    // Clap requires an input when there is no subcommand.
    let input = args.input.as_deref().unwrap_or_default();
    let selection = args.navigation.selection();
    let languages = args.languages();
    // A file uses no cookies, so none that are configured are looked at.
    let transcript = match input::local_path(input) {
        Some(path) => {
            check_local(args, config, &selection, &languages)?;
            let request = local::Request {
                model: args.model.as_deref(),
                language: languages.captions.as_deref(),
                window: selection.window(&[], None)?,
                forced: args.transcribe,
                reuse: args.reuse(),
            };
            local::transcribe(path, &request, config)?
        }
        None => {
            let video = input::parse(input)?;
            // Captions may make the model unused, but never a wrong one right.
            if let Some(name) = &args.model {
                models::resolve(name)?;
            }
            selection.check(video.linked_time)?;
            let options = youtube::Options {
                inference: if args.transcribe {
                    Inference::Forced
                } else if args.captions_only {
                    Inference::Forbidden
                } else {
                    Inference::Auto
                },
                model: args.model.as_deref(),
                selection: &selection,
                config,
            };
            youtube::retrieve(&video, &config.auth, &languages, args.reuse(), &options)?
        }
    };

    let window = selection.window(&transcript.chapters, transcript.linked_time)?;
    let segments = if args.raw {
        &transcript.raw_segments
    } else {
        &transcript.segments
    };
    // A recording without speech is a result, not an error.
    let section = if segments.is_empty() {
        Section {
            segments: Vec::new(),
            truncated: false,
            continuation_time: None,
        }
    } else {
        section::cut(segments, window, selection.max_chars)?
    };
    if args.model.is_some() && transcript.source != Source::LocalTranscription {
        const UNUSED: &str = "--model was not used: the video's captions were read. \
             Add --transcribe to transcribe the audio.";
        progress::finish();
        let note = if as_json {
            json::notice(UNUSED)
        } else {
            format!("note: {UNUSED}\n")
        };
        // Losing a note is not a failure.
        let _ = io::stderr().write_all(note.as_bytes());
    }
    Ok(if as_json {
        json::transcript(&transcript, &section)
    } else {
        output::markdown(
            &transcript,
            window,
            &section,
            args.raw,
            config.output.timestamps,
        )
    })
}

/// Selections that a local file cannot honour, rather than ignoring them.
/// `--no-cache` is not among them: it holds whether files are cached or not.
fn check_local(
    args: &cli::Args,
    config: &config::Config,
    selection: &Selection,
    languages: &Languages,
) -> Result<(), Error> {
    let (message, hint) = if args.captions_only {
        (
            "--captions-only forbids transcription, and a local file has no captions",
            "Leave out --captions-only.",
        )
    } else if args.reuse() == Reuse::Refresh && !config.cache_local_files {
        (
            "--refresh replaces a cached transcript; local files are not cached",
            "Leave out --refresh, or set local_files = true under [cache] in the configuration.",
        )
    } else if args.has_cookie_flags() {
        (
            "cookies are only for YouTube; a local file needs none",
            "Leave out --cookies and --cookies-from-browser.",
        )
    } else if languages.audio.is_some() {
        (
            "--audio-lang picks a YouTube audio track; a local file uses its default one",
            "Use --lang to say what language is spoken.",
        )
    } else if selection.chapter.is_some() {
        (
            "--chapter needs a YouTube video; local files have no chapters",
            "Leave out --chapter.",
        )
    } else if selection.from_url_time {
        (
            "--from-url-time needs a YouTube link",
            "Leave out --from-url-time.",
        )
    } else {
        return Ok(());
    };
    Err(Error::new(ErrorCode::InvalidInput, message, hint))
}

fn print(result: &str) -> Result<(), Error> {
    match io::stdout().write_all(result.as_bytes()) {
        // A reader such as `head` stopping early is not a failure.
        Err(error) if error.kind() != io::ErrorKind::BrokenPipe => Err(Error::new(
            ErrorCode::IoError,
            error.to_string(),
            "Check where standard output is redirected.",
        )),
        _ => Ok(()),
    }
}
