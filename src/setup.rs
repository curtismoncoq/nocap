//! `nocap setup`: ask for the preferences worth saving. The only interactive
//! command. Questions go to stderr, and nothing changes until all are answered.

use std::io::{self, BufRead, IsTerminal, Write};

use crate::recommend::{self, Preference};
use crate::{Error, ErrorCode, config, language, models, progress, pull};

/// Returns what to print on stdout.
pub fn run() -> Result<String, Error> {
    let path = config::path().ok_or_else(|| {
        Error::new(
            ErrorCode::InvalidConfig,
            "there is nowhere to keep the configuration",
            "Set HOME or XDG_CONFIG_HOME.",
        )
    })?;
    if !io::stdin().is_terminal() {
        return Err(Error::new(
            ErrorCode::InvalidInput,
            "setup needs a terminal to ask its questions",
            format!(
                "Run it in a terminal, or set `languages` and `preference` in {}.",
                path.display()
            ),
        ));
    }
    let current = config::load()?;
    let catalog = models::catalog()?;

    let kept = if current.languages.is_empty() {
        "none".to_owned()
    } else {
        current.languages.join(",")
    };
    let languages = ask(
        &format!("Languages you usually listen to, most important first, such as en,fr [{kept}]: "),
        |answer| match answer {
            "" => Ok(current.languages.clone()),
            "none" => Ok(Vec::new()),
            _ => answer
                .split(',')
                .map(str::trim)
                .filter(|part| !part.is_empty())
                .map(|part| {
                    language::code(part).ok_or_else(|| {
                        format!("{part} is not a language code that any model knows, such as en.")
                    })
                })
                .collect(),
        },
    )?;
    let kept = current.preference.as_str();
    let preference: Preference = ask(
        &format!("Preference (fast, balanced or accurate) [{kept}]: "),
        |answer| match answer {
            "" => Ok(current.preference),
            _ => answer
                .parse()
                .map_err(|_| "Answer fast, balanced or accurate.".to_owned()),
        },
    )?;

    let recommendation = recommend::recommend(&catalog.models, &languages, preference)?;
    say(&format!("\n{}\n", recommend::readable(&recommendation)));
    if !confirm(&format!("Save to {}?", path.display()), true)? {
        return Ok("Nothing changed.\n".to_owned());
    }
    let download = match &recommendation.best {
        Some(best) if best.path.is_none() => {
            let size = models::size(best.model.weights.size);
            let question = format!("Download {} ({size}) now?", best.model.id);
            confirm(&question, false)?.then_some(best.model)
        }
        _ => None,
    };

    config::save(&path, &languages, preference)?;
    let mut result = format!("Saved {}\n", path.display());
    if let Some(model) = download {
        progress::enable();
        let weights = pull::pull(model);
        progress::finish();
        result += &format!("{}: installed at {}\n", model.id, weights?.display());
    }
    Ok(result)
}

fn say(text: &str) {
    // A closed terminal shows up as the end of input.
    let _ = io::stderr().write_all(text.as_bytes());
}

/// Repeat `question` until `read` accepts the answer.
fn ask<T>(question: &str, read: impl Fn(&str) -> Result<T, String>) -> Result<T, Error> {
    loop {
        say(question);
        let mut line = String::new();
        let got = io::stdin().lock().read_line(&mut line);
        // A line cut off by the end of input was never confirmed.
        if got.is_err() || !line.ends_with('\n') {
            say("\n");
            return Err(Error::new(
                ErrorCode::InvalidInput,
                "setup was cancelled, and nothing was changed",
                "Run `nocap setup` again to save preferences.",
            ));
        }
        match read(line.trim()) {
            Ok(answer) => return Ok(answer),
            Err(problem) => say(&format!("{problem}\n")),
        }
    }
}

fn confirm(question: &str, default: bool) -> Result<bool, Error> {
    let choices = if default { "Y/n" } else { "y/N" };
    ask(&format!("{question} [{choices}] "), |answer| {
        match answer.to_ascii_lowercase().as_str() {
            "" => Ok(default),
            "y" | "yes" => Ok(true),
            "n" | "no" => Ok(false),
            _ => Err("Answer y or n.".to_owned()),
        }
    })
}
