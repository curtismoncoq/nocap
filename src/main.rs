mod cli;

use std::io::{self, Write};
use std::process::ExitCode;

use nocap::{
    Error, ErrorCode, config, input, json, language, models, output, progress, pull, recommend,
    remove, section, setup,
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
        None => {}
    }
    let mut config = config::load()?;
    args.apply(&mut config);
    *as_json = config.output.json;
    if !args.quiet && !*as_json {
        progress::enable();
    }
    let result = if args.info || args.chapters {
        nocap::inspect(args.input.as_deref().unwrap_or_default(), &config.auth).map(|info| {
            match (args.info, *as_json) {
                (true, true) => json::info(&info),
                (true, false) => output::info(&info),
                (false, true) => json::chapters(&info),
                (false, false) => output::chapters(&info),
            }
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
    selection.check(input::parse(input)?.linked_time)?;
    let transcript = nocap::retrieve(input, &config.auth, &args.languages(), args.reuse())?;

    let window = selection.window(&transcript.chapters, transcript.linked_time)?;
    let segments = if args.raw {
        &transcript.raw_segments
    } else {
        &transcript.segments
    };
    let section = section::cut(segments, window, selection.max_chars)?;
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
