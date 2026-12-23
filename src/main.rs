mod cli;

use std::io::{self, Write};
use std::process::ExitCode;

use nocap::{Error, ErrorCode, output};

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            // Nothing useful can be done if stderr itself is gone.
            let _ = io::stderr().write_all(output::error(&error).as_bytes());
            ExitCode::from(error.code.exit_status())
        }
    }
}

fn run() -> Result<(), Error> {
    let Some(args) = cli::parse()? else {
        return Ok(());
    };
    let transcript = nocap::retrieve(&args.input, &args.credentials())?;
    print(&output::markdown(&transcript))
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
