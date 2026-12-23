mod cli;

use std::io::{self, Write};
use std::process::ExitCode;

use nocap::{Error, ErrorCode, json, models, output, progress, recommend};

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
    if let Some(cli::Command::Models(cli::Models::Recommend {
        languages,
        preference,
        json,
    })) = args.command
    {
        return print(&recommend::report(&languages, preference, json)?);
    }
    if !args.quiet && !args.json {
        progress::enable();
    }
    // Clap requires an input when there is no subcommand.
    let transcript = nocap::retrieve(&args.input.unwrap_or_default());
    progress::finish();
    let transcript = transcript?;
    print(&if args.json {
        json::transcript(&transcript)
    } else {
        output::markdown(&transcript, args.timestamps)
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
