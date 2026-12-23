//! Which model should transcribe a set of languages. `models recommend`,
//! setup and automatic selection all go through [`recommend`].

use std::collections::BTreeMap;
use std::fmt::Write;
use std::path::PathBuf;
use std::str::FromStr;

use serde_json::json;

use crate::Error;
use crate::models::{self, Model};

/// The one hardware tier all offered models are measured on: the catalog's
/// accelerated runs. Speeds are never this computer's.
const BENCHMARK_MACHINE: &str = "AMD Ryzen 7 PRO 4750U (Vulkan)";
/// The broad multilingual choice when no language is known.
const FALLBACK: &str = "whisper-large-v3-turbo";
/// How far, in error points, a fast choice may trail the best in any language.
const FAST_MARGIN: f64 = 1.5;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Preference {
    #[default]
    Fast,
    Balanced,
    Accurate,
}

impl Preference {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Fast => "fast",
            Self::Balanced => "balanced",
            Self::Accurate => "accurate",
        }
    }
}

impl FromStr for Preference {
    type Err = &'static str;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        [Self::Fast, Self::Balanced, Self::Accurate]
            .into_iter()
            .find(|preference| preference.as_str() == text)
            .ok_or("expected fast, balanced or accurate")
    }
}

pub struct Choice<'a> {
    pub model: &'a Model,
    /// The verified weights, if installed.
    pub path: Option<PathBuf>,
    /// Estimated on the benchmark machine, per 30 s of audio.
    pub seconds_per_30s: Option<f64>,
    /// Published error by covered language; empty for the fallback.
    pub error_percent: BTreeMap<String, f64>,
}

impl Choice<'_> {
    /// Geometric mean error over the covered languages.
    pub fn mean_error(&self) -> Option<f64> {
        let count = self.error_percent.len();
        let product: f64 = self.error_percent.values().product();
        (count > 0).then(|| product.powf(1.0 / count as f64))
    }

    pub fn worst_error(&self) -> Option<f64> {
        self.error_percent.values().copied().reduce(f64::max)
    }
}

pub struct Recommendation<'a> {
    /// The requested languages, normalized, in priority order.
    pub languages: Vec<String>,
    /// Those the choices are not ranked on.
    pub uncovered: Vec<String>,
    pub preference: Preference,
    /// The best catalog choice, installed or not.
    pub best: Option<Choice<'a>>,
    /// Other installed models that could serve instead, best first.
    pub installed_alternatives: Vec<Choice<'a>>,
    /// Models that support every requested language but lack the published
    /// measurements to be ranked. They can still be chosen by name.
    pub unranked: Vec<&'a Model>,
}

impl<'a> Recommendation<'a> {
    /// What automatic selection runs: the best choice if installed, else the
    /// best installed alternative, else the best choice once downloaded.
    pub fn would_use(&self) -> Option<&Choice<'a>> {
        let best = self.best.as_ref()?;
        match self.installed_alternatives.first() {
            Some(alternative) if best.path.is_none() => Some(alternative),
            _ => Some(best),
        }
    }
}

/// Rank `models` for `languages`, most important first: a caller that knows
/// the spoken language puts it at the front. A caller that needs some
/// capability passes only the models that have it.
///
/// One model covering every language is preferred. If there is none, each
/// language is kept in turn as long as some measured model still covers it.
pub fn recommend<'a>(
    models: &'a [Model],
    languages: &[String],
    preference: Preference,
) -> Result<Recommendation<'a>, Error> {
    recommend_with(models, languages, preference, &Model::installed_path)
}

/// Finds a model's verified weights, if they are installed.
type Installed<'f> = dyn Fn(&Model) -> Result<Option<PathBuf>, Error> + 'f;

/// [`recommend`], told by `installed` which weights are there.
pub fn recommend_with<'a>(
    models: &'a [Model],
    languages: &[String],
    preference: Preference,
    installed: &Installed,
) -> Result<Recommendation<'a>, Error> {
    let mut requested: Vec<String> = Vec::new();
    for language in languages {
        let language = language.trim().to_ascii_lowercase();
        if !language.is_empty() && !requested.contains(&language) {
            requested.push(language);
        }
    }
    if requested.is_empty() {
        return fallback(models, preference, installed);
    }

    let mut candidates: Vec<&Model> = models
        .iter()
        .filter(|model| model.speed.accelerated.is_some())
        .collect();
    let (mut covered, mut uncovered) = (Vec::new(), Vec::new());
    for language in &requested {
        let still: Vec<&Model> = candidates
            .iter()
            .copied()
            .filter(|model| model.error_percent.contains_key(language))
            .collect();
        if still.is_empty() {
            uncovered.push(language.clone());
        } else {
            candidates = still;
            covered.push(language.clone());
        }
    }
    if covered.is_empty() {
        candidates.clear();
    }

    let unranked = models
        .iter()
        .filter(|model| requested.iter().all(|l| model.languages.contains(l)))
        .filter(|model| {
            model.speed.accelerated.is_none()
                || !requested
                    .iter()
                    .all(|l| model.error_percent.contains_key(l))
        })
        .collect();

    let mut ranked = rank(candidates, &covered, preference).into_iter();
    let best = match ranked.next() {
        Some(model) => Some(choice(model, &covered, installed)?),
        None => None,
    };
    let mut installed_alternatives = Vec::new();
    for model in ranked {
        let alternative = choice(model, &covered, installed)?;
        if alternative.path.is_some() {
            installed_alternatives.push(alternative);
        }
    }

    Ok(Recommendation {
        languages: requested,
        uncovered,
        preference,
        best,
        installed_alternatives,
        unranked,
    })
}

/// Order candidates that are all measured in every one of `languages`.
fn rank<'a>(
    mut candidates: Vec<&'a Model>,
    languages: &[String],
    preference: Preference,
) -> Vec<&'a Model> {
    let lowest: Vec<f64> = languages
        .iter()
        .map(|language| {
            candidates
                .iter()
                .map(|model| model.error_percent[language])
                .fold(f64::INFINITY, f64::min)
        })
        .collect();
    let key = |model: &Model| -> (f64, f64) {
        let errors: Vec<f64> = languages.iter().map(|l| model.error_percent[l]).collect();
        let latency = 30.0 / model.speed.accelerated.unwrap_or_default();
        let mean = errors
            .iter()
            .product::<f64>()
            .powf(1.0 / errors.len() as f64);
        match preference {
            Preference::Accurate => (mean, 0.0),
            Preference::Balanced => (mean * latency, 0.0),
            Preference::Fast => {
                let gap = errors
                    .iter()
                    .zip(&lowest)
                    .map(|(error, best)| error - best)
                    .fold(0.0, f64::max);
                // Rounded so that binary fractions neither break a tie nor
                // push a model that is exactly on the margin outside it.
                let gap = (gap * 1e6).round() / 1e6;
                // The shortlist all counts as zero, ahead of every other gap,
                // and an empty one leaves the smallest worst gap in front.
                (if gap <= FAST_MARGIN { 0.0 } else { gap }, latency)
            }
        }
    };
    candidates.sort_by(|a, b| {
        let (first, second) = (key(a), key(b));
        first
            .0
            .total_cmp(&second.0)
            .then(first.1.total_cmp(&second.1))
            .then(a.weights.size.cmp(&b.weights.size))
            .then(a.id.cmp(&b.id))
    });
    candidates
}

fn choice<'a>(
    model: &'a Model,
    languages: &[String],
    installed: &Installed,
) -> Result<Choice<'a>, Error> {
    Ok(Choice {
        model,
        path: installed(model)?,
        seconds_per_30s: model.speed.accelerated.map(|speed| 30.0 / speed),
        error_percent: languages
            .iter()
            .filter_map(|l| Some((l.clone(), *model.error_percent.get(l)?)))
            .collect(),
    })
}

/// With no language to go on, nothing is ranked: the fallback is the choice,
/// and only an installed model at least as broad can stand in for it.
fn fallback<'a>(
    models: &'a [Model],
    preference: Preference,
    installed: &Installed,
) -> Result<Recommendation<'a>, Error> {
    let mut best = None;
    let mut installed_alternatives = Vec::new();
    if let Some(broad) = models.iter().find(|model| model.id == FALLBACK) {
        best = Some(choice(broad, &[], installed)?);
        for model in models {
            if model.id != FALLBACK
                && model.capabilities.language_detection
                && broad.languages.iter().all(|l| model.languages.contains(l))
            {
                let alternative = choice(model, &[], installed)?;
                if alternative.path.is_some() {
                    installed_alternatives.push(alternative);
                }
            }
        }
    }
    Ok(Recommendation {
        languages: Vec::new(),
        uncovered: Vec::new(),
        preference,
        best,
        installed_alternatives,
        unranked: Vec::new(),
    })
}

/// The output of `models recommend`.
pub fn report(languages: &[String], preference: Preference, json: bool) -> Result<String, Error> {
    let catalog = models::catalog()?;
    let recommendation = recommend(&catalog.models, languages, preference)?;
    Ok(if json {
        document(&recommendation)
    } else {
        readable(&recommendation)
    })
}

fn document(recommendation: &Recommendation) -> String {
    let hundredths = |value: f64| (value * 100.0).round() / 100.0;
    let entry = |choice: &Choice| {
        json!({
            "id": choice.model.id,
            "size_bytes": choice.model.weights.size,
            "installed": choice.path.is_some(),
            "path": choice.path.as_ref().map(|path| path.to_string_lossy()),
            "estimated_seconds_per_30s": choice.seconds_per_30s.map(hundredths),
            "error_percent": choice.error_percent,
            "mean_error_percent": choice.mean_error().map(hundredths),
            "worst_error_percent": choice.worst_error(),
        })
    };
    let alternatives: Vec<_> = recommendation
        .installed_alternatives
        .iter()
        .map(entry)
        .collect();
    let unranked: Vec<&str> = recommendation
        .unranked
        .iter()
        .map(|model| model.id.as_str())
        .collect();
    let document = json!({
        "version": 1,
        "kind": "recommendation",
        "languages": recommendation.languages,
        "uncovered": recommendation.uncovered,
        "preference": recommendation.preference.as_str(),
        "speed_estimated_on": format!("{BENCHMARK_MACHINE}, not this computer"),
        "best": recommendation.best.as_ref().map(entry),
        "installed_alternatives": alternatives,
        "would_use": recommendation.would_use().map(|choice| &choice.model.id),
        "unranked": unranked,
    });
    format!("{document}\n")
}

pub(crate) fn readable(recommendation: &Recommendation) -> String {
    let languages = &recommendation.languages;
    let mut out = if languages.is_empty() {
        "Languages: none given, using a broad multilingual model\n".to_owned()
    } else {
        format!("Languages: {}\n", languages.join(", "))
    };
    let _ = writeln!(out, "Preference: {}", recommendation.preference.as_str());
    let _ = writeln!(
        out,
        "Speeds are estimates from {BENCHMARK_MACHINE}, not this computer."
    );
    if !recommendation.uncovered.is_empty() {
        let uncovered = recommendation.uncovered.join(", ");
        // Either nothing measures them, or no single model has them all.
        let why = if recommendation.best.is_some() {
            "Not covered together with the earlier languages"
        } else {
            "No published measurements cover"
        };
        let _ = writeln!(out, "{why}: {uncovered}");
    }

    match &recommendation.best {
        Some(best) => {
            let _ = write!(out, "\nBest: {}", block(best, languages));
        }
        None => out.push_str("\nBest: none\n"),
    }
    if recommendation.installed_alternatives.is_empty() {
        out.push_str("\nInstalled alternatives: none\n");
    } else {
        out.push_str("\nInstalled alternatives:\n");
        for alternative in &recommendation.installed_alternatives {
            out.push_str(&block(alternative, languages));
        }
    }
    if !recommendation.unranked.is_empty() {
        let ids: Vec<&str> = recommendation
            .unranked
            .iter()
            .map(|model| model.id.as_str())
            .collect();
        let _ = writeln!(
            out,
            "\nNot ranked for lack of published measurements (still selectable): {}",
            ids.join(", ")
        );
    }
    if let Some(used) = recommendation.would_use() {
        let id = &used.model.id;
        let status = if used.path.is_some() {
            "installed".to_owned()
        } else {
            format!("needs download: nocap models pull {id}")
        };
        let _ = writeln!(out, "\nWould use: {id} ({status})");
    }
    out
}

fn block(choice: &Choice, languages: &[String]) -> String {
    let status = if choice.path.is_some() {
        "installed"
    } else {
        "not installed"
    };
    let mut out = format!("{} ({status})\n", choice.model.id);
    if let Some(seconds) = choice.seconds_per_30s {
        let _ = writeln!(out, "  Estimated speed: {seconds:.2} s per 30 s of audio");
    }
    if let (Some(mean), Some(worst)) = (choice.mean_error(), choice.worst_error()) {
        let errors: Vec<String> = languages
            .iter()
            .filter_map(|l| Some(format!("{l} {}%", choice.error_percent.get(l)?)))
            .collect();
        let _ = writeln!(
            out,
            "  Error: {} (geometric mean {mean:.2}%, worst {worst}%)",
            errors.join(", ")
        );
    }
    let _ = writeln!(out, "  Size: {}", models::size(choice.model.weights.size));
    out
}
