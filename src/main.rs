mod cli;

use std::io::{self, Write};
use std::process::ExitCode;

use nocap::{Error, ErrorCode, input, json, models, output, progress, section};

fn main() -> ExitCode {
    let as_json = cli::wants_json();
    match run() {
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

fn run() -> Result<(), Error> {
    let Some(args) = cli::parse()? else {
        return Ok(());
    };
    if let Some(cli::Command::Models(cli::Models::List { json })) = args.command {
        return print(&models::list(json)?);
    }
    if !args.quiet && !args.json {
        progress::enable();
    }
    let result = if args.info || args.chapters {
        nocap::inspect(
            args.input.as_deref().unwrap_or_default(),
            &args.credentials(),
        )
        .map(|info| match (args.info, args.json) {
            (true, true) => json::info(&info),
            (true, false) => output::info(&info),
            (false, true) => json::chapters(&info),
            (false, false) => output::chapters(&info),
        })
    } else {
        transcript(&args)
    };
    progress::finish();
    print(&result?)
}

fn transcript(args: &cli::Args) -> Result<String, Error> {
    // Clap requires an input when there is no subcommand.
    let input = args.input.as_deref().unwrap_or_default();
    let selection = args.navigation.selection();
    selection.check(input::parse(input)?.linked_time)?;
    let transcript = nocap::retrieve(input, &args.credentials())?;

    let window = selection.window(&transcript.chapters, transcript.linked_time)?;
    let segments = if args.raw {
        &transcript.raw_segments
    } else {
        &transcript.segments
    };
    let section = section::cut(segments, window, selection.max_chars)?;
    Ok(if args.json {
        json::transcript(&transcript, &section)
    } else {
        output::markdown(&transcript, window, &section, args.raw, args.timestamps)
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
