//! `nocap doctor`: what is installed, set up and cached, and what is wrong
//! with it. Offline unless asked for network checks, and quick: weights are
//! never hashed.
//!
//! A `fail` check stops something nocap does by default on this platform, and
//! the first one gives the exit status. A `warn` check does not.

use std::env;
use std::ffi::CString;
use std::fmt::Write;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use serde_json::{Map, Value, json};
use ureq::Agent;

use crate::config::{self, Config};
use crate::hub::{self, Presence};
use crate::output::one_line;
use crate::{Credentials, Error, ErrorCode, cache, inference, models, storage, temp};

#[derive(Clone, Copy, PartialEq)]
enum Status {
    Ok,
    /// Worth knowing, and normal.
    Info,
    Warn,
    Fail,
}

impl Status {
    fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Info => "info",
            Self::Warn => "warn",
            Self::Fail => "fail",
        }
    }
}

struct Check {
    name: &'static str,
    status: Status,
    summary: String,
    hint: Option<String>,
    /// Set for a failure.
    code: Option<ErrorCode>,
    /// What the JSON report says besides.
    data: Value,
}

impl Check {
    fn new(name: &'static str, status: Status, summary: impl Into<String>) -> Self {
        Self {
            name,
            status,
            summary: summary.into(),
            hint: None,
            code: None,
            data: Value::Null,
        }
    }

    fn fail(name: &'static str, code: ErrorCode, summary: impl Into<String>) -> Self {
        Self {
            code: Some(code),
            ..Self::new(name, Status::Fail, summary)
        }
    }

    fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    fn data(mut self, data: Value) -> Self {
        self.data = data;
        self
    }
}

pub struct Report {
    checks: Vec<Check>,
    network: bool,
}

/// Look at everything. Nothing that is wrong stops the rest being checked.
pub fn run(network: bool) -> Report {
    let inference = inference_supported();
    let (config_check, config) = configuration();
    let mut checks = vec![
        config_check,
        tool(
            "yt-dlp",
            &["--ignore-config", "--version"],
            0,
            Need::Required,
            "YouTube videos",
            "Install it, for example with `brew install yt-dlp`.",
        ),
    ];
    // ffmpeg only decodes audio for transcription.
    let need = if inference {
        Need::Required
    } else {
        Need::Unused
    };
    for name in ["ffmpeg", "ffprobe"] {
        checks.push(tool(
            name,
            &["-version"],
            2,
            need,
            "transcription",
            "Install ffmpeg, for example with `brew install ffmpeg`.",
        ));
    }
    checks.push(tool(
        "deno",
        &["--version"],
        1,
        Need::Recommended,
        "full YouTube support in yt-dlp",
        "Install it, for example with `brew install deno`.",
    ));
    checks.push(acceleration(inference));
    checks.push(hub_cache(inference));
    checks.push(installed_models(inference, config.as_ref()));
    checks.push(transcript_cache());
    if network {
        checks.extend(reachability());
    }
    Report { checks, network }
}

impl Report {
    /// The error to exit with: that of the first failed check.
    pub fn failure(&self) -> Option<Error> {
        let failed: Vec<&Check> = self
            .checks
            .iter()
            .filter(|check| check.status == Status::Fail)
            .collect();
        let first = failed.first()?;
        let names: Vec<&str> = failed.iter().map(|check| check.name).collect();
        Some(Error::new(
            first.code.unwrap_or(ErrorCode::IoError),
            format!("doctor found problems with: {}", names.join(", ")),
            "Fix what the report marks as failed, then run `nocap doctor` again.",
        ))
    }

    pub fn render(&self, json: bool) -> String {
        if json { self.json() } else { self.text() }
    }

    fn json(&self) -> String {
        let checks: Vec<Value> = self
            .checks
            .iter()
            .map(|check| {
                let mut fields = Map::new();
                fields.insert("name".into(), check.name.into());
                fields.insert("status".into(), check.status.as_str().into());
                fields.insert("summary".into(), check.summary.clone().into());
                fields.insert("hint".into(), check.hint.clone().into());
                fields.insert("code".into(), check.code.map(ErrorCode::as_str).into());
                if let Value::Object(data) = &check.data {
                    fields.extend(data.clone());
                }
                fields.into()
            })
            .collect();
        let document = json!({
            "version": 1,
            "kind": "doctor",
            "nocap_version": env!("CARGO_PKG_VERSION"),
            "os": env::consts::OS,
            "arch": env::consts::ARCH,
            "ok": self.failure().is_none(),
            "network_checked": self.network,
            "checks": checks,
        });
        format!("{document}\n")
    }

    fn text(&self) -> String {
        let mut out = format!(
            "nocap {} on {} {}\n\n",
            env!("CARGO_PKG_VERSION"),
            env::consts::OS,
            env::consts::ARCH
        );
        for check in &self.checks {
            let status = match check.status {
                Status::Fail => "FAIL",
                status => status.as_str(),
            };
            let _ = writeln!(out, "{status:<4}  {}: {}", check.name, check.summary);
            if let Some(hint) = &check.hint {
                let _ = writeln!(out, "      hint: {hint}");
            }
        }
        if !self.network {
            out.push_str("\nNetwork checks skipped; add --network to run them.\n");
        }
        out
    }
}

/// The home directory as `~`, so that a report can be shared.
fn private(text: &str) -> String {
    let home = env::var("HOME").unwrap_or_default();
    let home = home.trim_end_matches('/');
    if home.is_empty() {
        return text.to_owned();
    }
    text.replace(&format!("{home}/"), "~/")
}

fn shown(path: &Path) -> String {
    private(&path.to_string_lossy())
}

fn inference_supported() -> bool {
    // Lets tests see another platform's report. Release builds compile this out.
    #[cfg(debug_assertions)]
    if env::var_os("NOCAP_TEST_NO_ENGINE").is_some() {
        return false;
    }
    inference::check_platform().is_ok()
}

/// The configuration check, and the settings if the file is usable.
fn configuration() -> (Check, Option<Config>) {
    let path = config::path();
    let location = path.as_deref().map(shown);
    let exists = path.as_deref().is_some_and(Path::exists);
    let config = match config::load() {
        Ok(config) => config,
        Err(error) => {
            let check = Check::fail("config", error.code, private(&error.message))
                .hint(error.hint)
                .data(json!({ "path": location, "exists": exists }));
            return (check, None);
        }
    };

    let cookies = match &config.auth {
        Credentials::None => "none",
        Credentials::CookieFile(_) => "cookie file",
        Credentials::Browser(_) => "browser cookies",
    };
    let routes: Vec<String> = config
        .models
        .routes
        .iter()
        .map(|(language, model)| format!("{language}={model}"))
        .collect();
    let languages = if config.languages.is_empty() {
        "none".to_owned()
    } else {
        config.languages.join(",")
    };
    let on = |yes: bool| if yes { "on" } else { "off" };
    let summary = format!(
        "{}\n      languages {languages}; preference {}; automatic downloads {}; \
         fallback {}; routes {}\n      automatic limit {} minutes; jobs {}; \
         {} output, timestamps {}; local file cache {}; authentication: {cookies}",
        match &location {
            Some(path) if exists => path.clone(),
            Some(path) => format!("defaults; no file at {path}"),
            None => "defaults; there is no home directory for a file".to_owned(),
        },
        config.preference.as_str(),
        on(config.models.auto_download),
        config.models.fallback.as_deref().unwrap_or("none"),
        if routes.is_empty() {
            "none".to_owned()
        } else {
            routes.join(",")
        },
        config.transcription.max_duration.as_secs() / 60,
        config.transcription.jobs,
        if config.output.json {
            "json"
        } else {
            "markdown"
        },
        on(config.output.timestamps),
        on(config.cache_local_files),
    );
    let data = json!({
        "path": location,
        "exists": exists,
        "settings": {
            "languages": config.languages,
            "preference": config.preference.as_str(),
            "auto_download": config.models.auto_download,
            "fallback": config.models.fallback,
            "routes": config.models.routes,
            "max_duration_minutes": config.transcription.max_duration.as_secs() / 60,
            "jobs": config.transcription.jobs,
            "format": if config.output.json { "json" } else { "markdown" },
            "timestamps": config.output.timestamps,
            "cache_local_files": config.cache_local_files,
            "auth": cookies,
        },
    });
    let unreadable_cookies = match &config.auth {
        Credentials::CookieFile(file) => !file.is_file() || fs::File::open(file).is_err(),
        _ => false,
    };
    let check = if unreadable_cookies {
        Check::fail(
            "config",
            ErrorCode::InvalidInput,
            format!("{summary}\n      the configured cookie file cannot be read"),
        )
        .hint("Correct auth.cookies, or remove it.")
    } else {
        Check::new("config", Status::Ok, summary)
    };
    (check.data(data), Some(config))
}

#[derive(Clone, Copy, PartialEq)]
enum Need {
    Required,
    Recommended,
    /// Nothing on this platform runs it.
    Unused,
}

/// Run `name` for its version, the `word`th word of the first line.
fn tool(
    name: &'static str,
    args: &[&str],
    word: usize,
    need: Need,
    purpose: &str,
    install: &str,
) -> Check {
    let problem = match temp::output(Command::new(name).args(args)) {
        Ok(output) if output.status.success() => {
            let text = String::from_utf8_lossy(&output.stdout);
            let line = text.lines().next().unwrap_or_default();
            let version = line.split_whitespace().nth(word).map(one_line);
            let summary = version.clone().unwrap_or_else(|| "installed".to_owned());
            return Check::new(name, Status::Ok, summary).data(json!({ "version": version }));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => "not installed or not on PATH",
        // Its own message could name anything.
        _ => "found, but it does not run",
    };
    let data = json!({ "version": null });
    match need {
        Need::Required => Check::fail(
            name,
            ErrorCode::MissingDependency,
            format!("{problem}; needed for {purpose}"),
        )
        .hint(install),
        Need::Recommended => Check::new(
            name,
            Status::Warn,
            format!("{problem}; needed for {purpose}"),
        )
        .hint(install),
        Need::Unused => Check::new(
            name,
            Status::Info,
            format!("{problem}; only transcription needs it, which this platform lacks"),
        ),
    }
    .data(data)
}

fn acceleration(supported: bool) -> Check {
    let metal = supported && cfg!(all(target_os = "macos", target_arch = "aarch64"));
    let check = if supported {
        let how = if metal { " with Metal" } else { "" };
        Check::new(
            "inference",
            Status::Ok,
            format!("local transcription is supported{how}"),
        )
    } else {
        Check::new(
            "inference",
            Status::Info,
            "local transcription needs a Mac with Apple Silicon; YouTube captions work here",
        )
    };
    check.data(json!({ "supported": supported, "acceleration": metal.then_some("metal") }))
}

/// A cache that does not exist yet is created when first needed.
fn hub_cache(inference: bool) -> Check {
    let source = if env::var_os("HF_HUB_CACHE").is_some_and(|value| !value.is_empty()) {
        "HF_HUB_CACHE"
    } else if env::var_os("HF_HOME").is_some_and(|value| !value.is_empty()) {
        "HF_HOME"
    } else {
        "default"
    };
    let broken = |summary: String, path: Option<String>| {
        let hint = "Check its permissions, or point HF_HUB_CACHE elsewhere.";
        let check = if inference {
            Check::fail("hub_cache", ErrorCode::CacheError, summary)
        } else {
            Check::new("hub_cache", Status::Warn, summary)
        };
        check
            .hint(hint)
            .data(json!({ "path": path, "source": source }))
    };
    let path = match hub::cache_dir() {
        Ok(path) => path,
        Err(error) => return broken(error.message, None),
    };
    let location = shown(&path);
    let data = json!({ "path": location, "source": source });
    match fs::read_dir(&path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Check::new(
            "hub_cache",
            Status::Ok,
            format!("{location} (not created yet)"),
        ),
        Err(error) => broken(
            format!("cannot read {location}: {}", error.kind()),
            Some(location.clone()),
        ),
        Ok(_) if !writable(&path) => Check::new(
            "hub_cache",
            Status::Warn,
            format!("{location} is read-only, so models cannot be downloaded or removed"),
        ),
        Ok(_) => Check::new("hub_cache", Status::Ok, location.clone()),
    }
    .data(data)
}

fn installed_models(inference: bool, config: Option<&Config>) -> Check {
    let found = models::catalog().and_then(|catalog| {
        catalog
            .models
            .into_iter()
            .map(|model| {
                let presence = hub::presence(&model.repository, &model.weights)?;
                Ok((model.id, presence))
            })
            .collect::<Result<Vec<_>, Error>>()
    });
    let found = match found {
        Ok(found) => found,
        Err(error) => {
            let summary = private(&error.message);
            let check = if inference {
                Check::fail("models", error.code, summary)
            } else {
                Check::new("models", Status::Warn, summary)
            };
            return check.hint(error.hint);
        }
    };

    let named = |wanted: Presence| -> Vec<&str> {
        found
            .iter()
            .filter(|(_, presence)| *presence == wanted)
            .map(|(id, _)| id.as_str())
            .collect()
    };
    let installed = named(Presence::Verified);
    let pending = named(Presence::Unverified);
    let damaged = named(Presence::Damaged);
    let mut parts = Vec::new();
    if !installed.is_empty() {
        parts.push(format!("installed: {}", installed.join(", ")));
    }
    if !pending.is_empty() {
        parts.push(format!("verification pending: {}", pending.join(", ")));
    }
    if !damaged.is_empty() {
        parts.push(format!("damaged: {}", damaged.join(", ")));
    }
    if parts.is_empty() {
        parts.push("none installed".to_owned());
    }
    let none = installed.is_empty() && pending.is_empty();
    let summary = parts.join("; ");
    let downloads = config.is_none_or(|config| config.models.auto_download);
    let check = if !damaged.is_empty() {
        Check::new("models", Status::Warn, summary).hint(format!(
            "Run `nocap models pull {}` to download it again.",
            damaged[0]
        ))
    } else if inference && none && !downloads {
        Check::new("models", Status::Warn, summary)
            .hint("Automatic downloads are off: run `nocap models pull ID` before transcribing.")
    } else if inference && none {
        Check::new("models", Status::Info, summary)
            .hint("The first transcription downloads one, which can be several GB.")
    } else if !pending.is_empty() {
        Check::new("models", Status::Ok, summary).hint(
            "Pending weights are verified when first used, or by `nocap models list`, \
             which can take a while.",
        )
    } else {
        Check::new("models", Status::Ok, summary)
    };
    let status = |presence| match presence {
        Presence::Verified => "installed",
        Presence::Unverified => "verification_pending",
        Presence::Damaged => "damaged",
        Presence::Absent => "not_installed",
    };
    let models: Vec<Value> = found
        .iter()
        .map(|(id, presence)| json!({ "id": id, "status": status(*presence) }))
        .collect();
    check.data(json!({ "models": models }))
}

/// Requests work without the cache, so no problem with it is a failure.
fn transcript_cache() -> Check {
    let root = cache::root();
    let location = root.as_deref().map(shown);
    let data = |count: Option<u64>, size: Option<u64>| json!({ "path": location, "transcripts": count, "size_bytes": size });
    let hint = "Check the permissions of the transcript cache.";
    let listed = storage::list(true).and_then(|listed| {
        serde_json::from_str::<Value>(&listed)
            .map_err(|error| Error::new(ErrorCode::CacheError, error.to_string(), hint))
    });
    let listed = match listed {
        Ok(listed) => listed,
        Err(error) => {
            return Check::new("transcript_cache", Status::Warn, private(&error.message))
                .hint(hint)
                .data(data(None, None));
        }
    };
    let count = listed["transcripts"].as_array().map_or(0, Vec::len) as u64;
    let size = listed["size_bytes"].as_u64().unwrap_or(0);
    let summary = format!(
        "recordings: {count}, {}, in {}",
        models::size(size),
        location.as_deref().unwrap_or_default()
    );
    // Whatever exists nearest to it decides whether it can be written.
    let present = root
        .as_deref()
        .and_then(|root| root.ancestors().find(|path| path.exists()));
    match present {
        Some(path) if !writable(path) => Check::new(
            "transcript_cache",
            Status::Warn,
            format!("{summary}; not writable, so nothing new is cached"),
        )
        .hint(hint),
        _ => Check::new("transcript_cache", Status::Ok, summary),
    }
    .data(data(Some(count), Some(size)))
}

fn writable(path: &Path) -> bool {
    CString::new(path.as_os_str().as_bytes()).is_ok_and(|path| {
        // SAFETY: the path is a NUL-terminated string that outlives the call.
        unsafe { libc::access(path.as_ptr(), libc::W_OK | libc::X_OK) == 0 }
    })
}

fn reachability() -> Vec<Check> {
    let endpoint = |variable: &str, real: &str| {
        // Tests stand local servers in; release builds compile this out.
        #[cfg(debug_assertions)]
        if let Ok(url) = env::var(variable) {
            return url;
        }
        let _ = variable;
        real.to_owned()
    };
    let agent = Agent::config_builder()
        .http_status_as_error(false)
        .user_agent(concat!("nocap/", env!("CARGO_PKG_VERSION")))
        .timeout_global(Some(Duration::from_secs(15)))
        .build()
        .new_agent();
    [
        (
            "youtube",
            endpoint("NOCAP_TEST_YOUTUBE", "https://www.youtube.com/robots.txt"),
        ),
        (
            "hugging_face",
            endpoint("NOCAP_TEST_HUB", "https://huggingface.co"),
        ),
    ]
    .into_iter()
    .map(|(name, url)| match agent.head(&url).call() {
        Ok(response) if response.status() == 429 => Check::new(
            name,
            Status::Warn,
            "reachable, but it is limiting requests from here",
        )
        .hint("Wait before trying again."),
        Ok(response) if response.status().is_server_error() => Check::fail(
            name,
            ErrorCode::NetworkError,
            format!("answered with status {}", response.status().as_u16()),
        )
        .hint("Try again later."),
        Ok(_) => Check::new(name, Status::Ok, "reachable"),
        // The error could quote a proxy address with its password.
        Err(_) => Check::fail(name, ErrorCode::NetworkError, "cannot be reached")
            .hint("Check the network connection and any proxy settings."),
    })
    .collect()
}
