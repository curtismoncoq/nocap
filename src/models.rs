//! The speech models nocap offers, from the pinned Handy catalog.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::{Error, ErrorCode, hub, language};

/// The catalog models nocap offers, each with its alias. The aliases are
/// nocap's own: the Handy catalog and transcribe.cpp define none.
const OFFERED: [(&str, &[&str]); 7] = [
    ("cohere-transcribe-2.0", &["cohere-2"]),
    ("cohere-transcribe-2.0-nano", &["cohere-2-nano"]),
    ("parakeet-unified-en-0.6b", &["parakeet-unified"]),
    ("parakeet-tdt-0.6b-v2", &["parakeet-v2"]),
    ("parakeet-tdt-0.6b-v3", &["parakeet-v3"]),
    ("whisper-large-v3", &["whisper-v3"]),
    ("whisper-large-v3-turbo", &["whisper-turbo"]),
];

pub struct Catalog {
    /// The transcribe.cpp version the catalog was published for.
    pub transcribe_cpp: String,
    pub models: Vec<Model>,
}

pub struct Model {
    pub id: String,
    pub name: String,
    pub aliases: &'static [&'static str],
    pub repository: String,
    /// The Hub revision to download from.
    pub revision: String,
    /// The weights in the catalog's default quantization, which is the one
    /// its measurements were taken with.
    pub weights: Weights,
    /// SPDX identifier, or `other`.
    pub license: String,
    pub capabilities: Capabilities,
    /// Granularities such as `word` or `segment`.
    pub timestamps: Vec<String>,
    pub languages: Vec<String>,
    /// Published error rate in percent by language. Unmeasured ones are absent.
    pub error_percent: BTreeMap<String, f64>,
    pub speed: Speed,
}

#[derive(Clone, Deserialize)]
pub struct Weights {
    pub filename: String,
    pub size: u64,
    pub sha256: String,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all(deserialize = "camelCase"))]
pub struct Capabilities {
    pub streaming: bool,
    pub translate: bool,
    pub language_detection: bool,
    pub diarize: bool,
}

/// Realtime factors on the catalog's benchmark machine, not on this one.
#[derive(Clone, Default, Deserialize)]
pub struct Speed {
    pub accelerated: Option<f64>,
    pub cpu: Option<f64>,
}

impl Model {
    /// The verified weights in the Hub cache, if they are there.
    pub fn installed_path(&self) -> Result<Option<PathBuf>, Error> {
        hub::find(&self.repository, &self.revision, &self.weights)
    }

    /// The licence's name, where the catalog only says `other`.
    fn license_name(&self) -> Option<&'static str> {
        (self.id == "parakeet-unified-en-0.6b").then_some("NVIDIA Open Model License")
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawCatalog {
    transcribe_cpp: String,
    models: Vec<RawModel>,
    results: HashMap<String, RawResults>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawModel {
    id: String,
    name: String,
    role: String,
    repository: String,
    revision: String,
    quant: String,
    files: HashMap<String, Weights>,
    license: String,
    capabilities: Capabilities,
    timestamp_granularities: Vec<String>,
    languages: Vec<String>,
}

#[derive(Default, Deserialize)]
struct RawResults {
    accuracy: HashMap<String, RawError>,
    performance: Speed,
}

#[derive(Deserialize)]
struct RawError {
    error: f64,
}

/// The catalog built into this binary.
pub fn catalog() -> Result<Catalog, Error> {
    // Tests substitute tiny weights. Release builds compile this out, so no
    // environment can change which weights a released binary trusts.
    #[cfg(debug_assertions)]
    if let Some(path) = std::env::var_os("NOCAP_TEST_CATALOG") {
        let text = std::fs::read_to_string(path).map_err(|error| invalid(error.to_string()))?;
        return parse(&text);
    }
    parse(handy_models::CATALOG_JSON)
}

fn parse(text: &str) -> Result<Catalog, Error> {
    let mut raw: RawCatalog =
        serde_json::from_str(text).map_err(|error| invalid(error.to_string()))?;
    let mut models = Vec::new();
    for model in raw.models {
        let offered = OFFERED.iter().find(|(id, _)| *id == model.id);
        let (Some((_, aliases)), "asr") = (offered, model.role.as_str()) else {
            continue;
        };
        let weights = model
            .files
            .get(&model.quant)
            .ok_or_else(|| invalid(format!("{} has no default weights", model.id)))?
            .clone();
        let results = raw.results.remove(&model.id).unwrap_or_default();
        models.push(Model {
            id: model.id,
            name: model.name,
            aliases,
            repository: model.repository,
            revision: model.revision,
            weights,
            license: model.license,
            capabilities: model.capabilities,
            timestamps: model.timestamp_granularities,
            languages: model.languages,
            error_percent: results
                .accuracy
                .into_iter()
                .map(|(code, cell)| (language::advertised(&code).to_owned(), cell.error))
                .collect(),
            speed: results.performance,
        });
    }
    Ok(Catalog {
        transcribe_cpp: raw.transcribe_cpp,
        models,
    })
}

fn invalid(message: impl Into<String>) -> Error {
    Error::new(
        ErrorCode::InvalidConfig,
        format!("the model catalog is unusable: {}", message.into()),
        "Reinstall nocap.",
    )
}

/// Whether an offered model supports or is measured on `code`, going by the
/// built-in catalog even when tests substitute another.
pub(crate) fn knows_language(code: &str) -> bool {
    parse(handy_models::CATALOG_JSON).is_ok_and(|catalog| {
        catalog.models.iter().any(|model| {
            model.languages.iter().any(|known| known == code)
                || model.error_percent.contains_key(code)
        })
    })
}

/// The model with this ID or alias.
pub fn resolve(name: &str) -> Result<Model, Error> {
    catalog()?
        .models
        .into_iter()
        .find(|model| model.id == name || model.aliases.contains(&name))
        .ok_or_else(|| unknown(name))
}

pub(crate) fn unknown(name: &str) -> Error {
    Error::new(
        ErrorCode::InvalidInput,
        format!("unknown model: {name}"),
        "Run `nocap models list` for the model IDs and aliases.",
    )
}

/// The output of `models list`.
pub fn list(json: bool) -> Result<String, Error> {
    let mut models = Vec::new();
    for model in catalog()?.models {
        let path = model.installed_path()?;
        models.push((model, path));
    }

    if json {
        let models: Vec<_> = models.iter().map(|(m, path)| entry(m, path)).collect();
        let document = json!({ "version": 1, "kind": "models", "models": models });
        return Ok(format!("{document}\n"));
    }
    let blocks: Vec<String> = models.iter().map(|(m, path)| block(m, path)).collect();
    Ok(blocks.join("\n"))
}

fn entry(model: &Model, path: &Option<PathBuf>) -> serde_json::Value {
    let mut capabilities = json!(model.capabilities);
    capabilities["timestamps"] = json!(model.timestamps);
    json!({
        "id": model.id,
        "name": model.name,
        "aliases": model.aliases,
        "repository": model.repository,
        "revision": model.revision,
        "size_bytes": model.weights.size,
        "license": model.license,
        "license_name": model.license_name(),
        "capabilities": capabilities,
        "languages": model.languages,
        "installed": path.is_some(),
        "path": path.as_ref().map(|path| path.to_string_lossy()),
    })
}

fn block(model: &Model, path: &Option<PathBuf>) -> String {
    let status = if path.is_some() {
        "installed"
    } else {
        "not installed"
    };
    let license = match model.license_name() {
        Some(name) => name,
        None => &model.license,
    };
    let can = &model.capabilities;
    let mut capabilities: Vec<String> = [
        (can.language_detection, "language detection"),
        (can.streaming, "streaming"),
        (can.translate, "translation"),
        (can.diarize, "diarization"),
    ]
    .into_iter()
    .filter(|(has, _)| *has)
    .map(|(_, name)| name.to_owned())
    .collect();
    capabilities.extend(model.timestamps.iter().map(|g| format!("{g} timestamps")));

    let mut out = format!("{} ({status})\n", model.id);
    let _ = writeln!(out, "  Name: {}", model.name);
    let _ = writeln!(out, "  Aliases: {}", model.aliases.join(", "));
    let _ = writeln!(out, "  Size: {}", size(model.weights.size));
    let _ = writeln!(out, "  License: {license}");
    let _ = writeln!(out, "  Capabilities: {}", capabilities.join(", "));
    let _ = writeln!(out, "  Languages: {}", model.languages.join(", "));
    if let Some(path) = path {
        let _ = writeln!(out, "  Path: {}", path.display());
    }
    out
}

/// Decimal units, as Hugging Face shows them.
pub(crate) fn size(bytes: u64) -> String {
    match bytes {
        1_000_000_000.. => format!("{:.2} GB", bytes as f64 / 1e9),
        1_000_000.. => format!("{:.1} MB", bytes as f64 / 1e6),
        _ => format!("{bytes} B"),
    }
}
