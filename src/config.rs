//! The optional TOML file under the XDG configuration directory.
//!
//! ```toml
//! languages = ["en", "fr"]        # usual spoken languages, most important first
//! preference = "fast"             # fast, balanced or accurate
//!
//! [models]
//! auto_download = true
//! fallback = "whisper-turbo"      # model ID or alias
//! routes = { fr = "cohere-2" }    # model by language
//!
//! [transcription]
//! max_duration_minutes = 120      # limit for automatic transcription
//! jobs = 1                        # transcriptions at once
//!
//! [output]
//! format = "markdown"             # or "json"
//! timestamps = false
//!
//! [cache]
//! local_files = false
//!
//! [auth]                          # one of:
//! cookies = "~/cookies.txt"       # relative paths start at this file's directory
//! cookies_from_browser = "firefox"
//! ```
//!
//! Errors name the setting and line but never quote the file, which can hold
//! paths to credentials.

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::io::{self, Write};
use std::num::NonZeroUsize;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::Duration;

use toml_edit::{Array, Document, DocumentMut, Item, TableLike, Value};

use crate::recommend::Preference;
use crate::{Credentials, Error, ErrorCode, language, models};

/// The settings in effect. The default is what applies without a file.
pub struct Config {
    /// Codes from [`language::code`], most important first.
    pub languages: Vec<String>,
    pub preference: Preference,
    pub models: Models,
    pub transcription: Transcription,
    pub output: Output,
    /// Whether transcripts of local files are cached.
    pub cache_local_files: bool,
    pub auth: Credentials,
}

pub struct Models {
    pub auto_download: bool,
    /// A model ID.
    pub fallback: Option<String>,
    /// Model ID by language code.
    pub routes: BTreeMap<String, String>,
}

pub struct Transcription {
    /// The most audio transcribed without being asked to explicitly.
    pub max_duration: Duration,
    pub jobs: NonZeroUsize,
}

#[derive(Default)]
pub struct Output {
    pub json: bool,
    pub timestamps: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            languages: Vec::new(),
            preference: Preference::default(),
            models: Models {
                auto_download: true,
                fallback: None,
                routes: BTreeMap::new(),
            },
            transcription: Transcription {
                max_duration: Duration::from_secs(2 * 60 * 60),
                jobs: NonZeroUsize::MIN,
            },
            output: Output::default(),
            cache_local_files: false,
            auth: Credentials::None,
        }
    }
}

/// Where the file is, or would be. `None` without a home directory.
pub fn path() -> Option<PathBuf> {
    // The XDG specification says to ignore a relative XDG_CONFIG_HOME.
    let base = env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .or_else(|| Some(home()?.join(".config")))?;
    Some(base.join("nocap/config.toml"))
}

fn home() -> Option<PathBuf> {
    env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .map(PathBuf::from)
}

pub fn load() -> Result<Config, Error> {
    match path() {
        Some(path) => parse(&path, &read(&path)?),
        None => Ok(Config::default()),
    }
}

/// The file's text, empty if there is none.
fn read(path: &Path) -> Result<String, Error> {
    match fs::read_to_string(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(Error::new(
            ErrorCode::InvalidConfig,
            format!("cannot read {}: {}", path.display(), error.kind()),
            "Check the configuration file, or remove it.",
        )),
        text => Ok(text.unwrap_or_default()),
    }
}

/// Where a problem is, for error messages.
struct Source<'a> {
    path: &'a Path,
    text: &'a str,
}

impl Source<'_> {
    fn invalid(&self, span: Option<Range<usize>>, problem: &str) -> Error {
        let start = span.map_or(0, |span| span.start);
        let before = &self.text.as_bytes()[..start.min(self.text.len())];
        let line = 1 + before.iter().filter(|&&byte| byte == b'\n').count();
        Error::new(
            ErrorCode::InvalidConfig,
            format!("{problem} (line {line} of {})", self.path.display()),
            "Correct or remove that line.",
        )
    }

    fn table<'t>(&self, item: &'t Item, name: &str) -> Result<&'t dyn TableLike, Error> {
        item.as_table_like()
            .ok_or_else(|| self.invalid(item.span(), &format!("{name} must be a table")))
    }

    fn string<'t>(&self, item: &'t Item, name: &str) -> Result<&'t str, Error> {
        item.as_str()
            .filter(|text| !text.is_empty())
            .ok_or_else(|| self.invalid(item.span(), &format!("{name} must be a non-empty string")))
    }

    fn boolean(&self, item: &Item, name: &str) -> Result<bool, Error> {
        item.as_bool()
            .ok_or_else(|| self.invalid(item.span(), &format!("{name} must be true or false")))
    }

    fn positive(&self, item: &Item, name: &str) -> Result<usize, Error> {
        item.as_integer()
            .and_then(|number| usize::try_from(number).ok())
            // Small enough to turn into seconds.
            .filter(|number| (1..=u32::MAX as usize).contains(number))
            .ok_or_else(|| self.invalid(item.span(), &format!("{name} must be a positive integer")))
    }

    fn model(&self, item: &Item, name: &str) -> Result<String, Error> {
        match models::resolve(self.string(item, name)?) {
            Ok(model) => Ok(model.id),
            Err(error) if error.code == ErrorCode::InvalidInput => Err(self.invalid(
                item.span(),
                &format!("{name} must be a model from `nocap models list`"),
            )),
            Err(error) => Err(error),
        }
    }

    fn unknown(&self, table: &dyn TableLike, key: &str, place: &str) -> Error {
        let span = table.key(key).and_then(|key| key.span());
        self.invalid(span, &format!("unknown setting{place}"))
    }
}

fn parse(path: &Path, text: &str) -> Result<Config, Error> {
    let source = Source { path, text };
    // The library's own report quotes the offending line.
    let document = Document::parse(text)
        .map_err(|error| source.invalid(error.span(), "invalid TOML syntax"))?;
    let root: &dyn TableLike = document.as_table();
    let mut config = Config::default();
    for (key, item) in root.iter() {
        match key {
            "languages" => config.languages = languages(&source, item)?,
            "preference" => {
                config.preference = item
                    .as_str()
                    .and_then(|text| text.parse().ok())
                    .ok_or_else(|| {
                        source.invalid(item.span(), "preference must be fast, balanced or accurate")
                    })?;
            }
            "models" => model_settings(&source, item, &mut config.models)?,
            "transcription" => {
                let table = source.table(item, "transcription")?;
                for (key, item) in table.iter() {
                    match key {
                        "max_duration_minutes" => {
                            let minutes =
                                source.positive(item, "transcription.max_duration_minutes")?;
                            config.transcription.max_duration =
                                Duration::from_secs(minutes as u64 * 60);
                        }
                        "jobs" => {
                            let jobs = source.positive(item, "transcription.jobs")?;
                            config.transcription.jobs =
                                NonZeroUsize::new(jobs).unwrap_or(NonZeroUsize::MIN);
                        }
                        _ => return Err(source.unknown(table, key, " in [transcription]")),
                    }
                }
            }
            "output" => {
                let table = source.table(item, "output")?;
                for (key, item) in table.iter() {
                    match key {
                        "format" => {
                            config.output.json = match item.as_str() {
                                Some("json") => true,
                                Some("markdown") => false,
                                _ => {
                                    return Err(source.invalid(
                                        item.span(),
                                        "output.format must be markdown or json",
                                    ));
                                }
                            }
                        }
                        "timestamps" => {
                            config.output.timestamps = source.boolean(item, "output.timestamps")?;
                        }
                        _ => return Err(source.unknown(table, key, " in [output]")),
                    }
                }
            }
            "cache" => {
                let table = source.table(item, "cache")?;
                for (key, item) in table.iter() {
                    match key {
                        "local_files" => {
                            config.cache_local_files = source.boolean(item, "cache.local_files")?;
                        }
                        _ => return Err(source.unknown(table, key, " in [cache]")),
                    }
                }
            }
            "auth" => config.auth = auth(&source, item)?,
            _ => return Err(source.unknown(root, key, "")),
        }
    }
    Ok(config)
}

fn languages(source: &Source, item: &Item) -> Result<Vec<String>, Error> {
    let problem = "languages must be a list of language codes, such as [\"en\", \"fr\"]";
    let array = item
        .as_array()
        .ok_or_else(|| source.invalid(item.span(), problem))?;
    let mut codes = Vec::new();
    for value in array {
        let code = value
            .as_str()
            .and_then(language::code)
            .ok_or_else(|| source.invalid(value.span(), problem))?;
        if !codes.contains(&code) {
            codes.push(code);
        }
    }
    Ok(codes)
}

fn model_settings(source: &Source, item: &Item, models: &mut Models) -> Result<(), Error> {
    let table = source.table(item, "models")?;
    for (key, item) in table.iter() {
        match key {
            "auto_download" => {
                models.auto_download = source.boolean(item, "models.auto_download")?;
            }
            "fallback" => models.fallback = Some(source.model(item, "models.fallback")?),
            "routes" => {
                let routes = source.table(item, "models.routes")?;
                for (key, item) in routes.iter() {
                    let span = routes.key(key).and_then(|key| key.span());
                    let code = language::code(key).ok_or_else(|| {
                        source.invalid(span.clone(), "models.routes keys must be language codes")
                    })?;
                    let model = source.model(item, "models.routes")?;
                    if models.routes.insert(code, model).is_some() {
                        return Err(source.invalid(span, "models.routes names one language twice"));
                    }
                }
            }
            _ => return Err(source.unknown(table, key, " in [models]")),
        }
    }
    Ok(())
}

fn auth(source: &Source, item: &Item) -> Result<Credentials, Error> {
    let table = source.table(item, "auth")?;
    let mut auth = Credentials::None;
    for (key, item) in table.iter() {
        let credentials = match key {
            "cookies" => {
                let file = Path::new(source.string(item, "auth.cookies")?);
                Credentials::CookieFile(match (file.strip_prefix("~"), home()) {
                    (Ok(rest), Some(home)) => home.join(rest),
                    // An absolute path replaces the directory.
                    _ => source.path.with_file_name("").join(file),
                })
            }
            "cookies_from_browser" => {
                Credentials::Browser(source.string(item, "auth.cookies_from_browser")?.to_owned())
            }
            _ => return Err(source.unknown(table, key, " in [auth]")),
        };
        if auth.is_authenticated() {
            let span = table.key(key).and_then(|key| key.span());
            return Err(source.invalid(span, "auth takes only one source of cookies"));
        }
        auth = credentials;
    }
    Ok(auth)
}

/// Write `languages` and `preference` into the file, leaving the rest of it as
/// it was. The file is replaced atomically, or not at all.
pub fn save(path: &Path, languages: &[String], preference: Preference) -> Result<(), Error> {
    // Read again: it may have changed while setup was asking.
    let text = read(path)?;
    let current = parse(path, &text)?;
    let mut document: DocumentMut = text
        .parse()
        .map_err(|_| Source { path, text: &text }.invalid(None, "invalid TOML syntax"))?;
    let new = !document.contains_key("languages") && !document.contains_key("preference");
    // An unchanged answer leaves the user's own spelling of it.
    if !document.contains_key("languages") || current.languages != languages {
        set(
            &mut document,
            "languages",
            Array::from_iter(languages).into(),
        );
    }
    if !document.contains_key("preference") || current.preference != preference {
        set(&mut document, "preference", preference.as_str().into());
    }
    let mut updated = document.to_string();
    // The library writes bare line feeds.
    if text.contains("\r\n") {
        updated = updated.replace("\r\n", "\n").replace('\n', "\r\n");
    }
    // A file of only comments keeps them on top.
    if new && text.parse::<DocumentMut>().is_ok_and(|old| old.is_empty()) {
        let comments = updated.strip_suffix(&text).map(str::to_owned);
        if let Some(settings) = comments {
            let newline = if text.is_empty() || text.ends_with('\n') {
                ""
            } else {
                "\n"
            };
            updated = format!("{text}{newline}{settings}");
        }
    }
    if updated == text {
        return Ok(());
    }
    replace(path, &updated).map_err(|error| {
        Error::new(
            ErrorCode::IoError,
            format!("cannot write {}: {}", path.display(), error.kind()),
            "Check free disk space and permissions.",
        )
    })
}

/// Set a top-level value, keeping the comment beside the one it replaces.
fn set(document: &mut DocumentMut, key: &str, mut value: Value) {
    if let Some(old) = document.get(key).and_then(Item::as_value) {
        *value.decor_mut() = old.decor().clone();
    }
    match document.get_mut(key) {
        Some(item) => *item = Item::Value(value),
        None => {
            document.insert(key, Item::Value(value));
        }
    }
}

fn replace(path: &Path, contents: &str) -> io::Result<()> {
    // A linked file, as dotfile managers make, is updated where it lives.
    let path = match fs::canonicalize(path) {
        Ok(target) => target,
        Err(error) if error.kind() == io::ErrorKind::NotFound => path.to_owned(),
        Err(error) => return Err(error),
    };
    let dir = path.parent().unwrap_or(Path::new("/"));
    fs::create_dir_all(dir)?;
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(contents.as_bytes())?;
    match fs::metadata(&path) {
        Ok(old) => file.as_file().set_permissions(old.permissions())?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    file.as_file().sync_all()?;
    file.persist(&path)?;
    Ok(())
}
