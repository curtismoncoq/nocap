mod cli;

use std::io::{self, Write};
use std::process::ExitCode;

use nocap::{Error, ErrorCode, json, output, progress};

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
    if !args.quiet && !args.json {
        progress::enable();
    }
    let result = if args.info || args.chapters {
        nocap::inspect(&args.input).map(|info| match (args.info, args.json) {
            (true, true) => json::info(&info),
            (true, false) => output::info(&info),
            (false, true) => json::chapters(&info),
            (false, false) => output::chapters(&info),
        })
    } else {
        nocap::retrieve(&args.input).map(|transcript| {
            if args.json {
                json::transcript(&transcript)
            } else {
                output::markdown(&transcript, args.timestamps)
            }
        })
    };
    progress::finish();
    print(&result?)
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
