//! Which model transcribes one recording. [`choose`] decides from what it is
//! given alone; ranking is [`recommend`](crate::recommend)'s.

use std::cmp::Reverse;
use std::collections::HashMap;
use std::path::PathBuf;

use crate::config::Config;
use crate::models::{self, Model};
use crate::recommend::{Recommendation, recommend_with};
use crate::{Error, ErrorCode, language, progress, pull};

/// What is known about one recording and what was asked for it.
pub struct Request<'a> {
    /// `--model`: an ID or alias.
    pub model: Option<&'a str>,
    /// `--lang`: what the caller says is spoken.
    pub hint: Option<&'a str>,
    /// What the audio's metadata says is spoken, only where that is reliable.
    pub audio_language: Option<&'a str>,
}

pub struct Chosen {
    pub model: Model,
    /// The code to hint the engine with. It comes from `--lang` alone.
    pub hint: Option<String>,
    /// The verified weights; without them the model is to be downloaded.
    installed: Option<PathBuf>,
    /// The model ranked above this one, which is not installed.
    better: Option<String>,
    /// Speech in an unknown language, and a model that lacks a usual one.
    misses_usual: bool,
}

impl Chosen {
    /// The weights, downloaded first if need be. Call this only once nothing
    /// else can stop the transcription.
    pub fn weights(&self) -> Result<PathBuf, Error> {
        let Some(path) = &self.installed else {
            // The download announces itself.
            return pull::pull(&self.model);
        };
        let better = self.better.as_ref().map_or_else(String::new, |id| {
            format!("; {id} ranks higher but is not installed")
        });
        let misses = if self.misses_usual {
            "; it does not support all your usual languages"
        } else {
            ""
        };
        progress::step(&format!(
            "Using {} ({}){better}{misses}",
            self.model.id,
            models::size(self.model.weights.size)
        ));
        Ok(path.clone())
    }
}

/// [`choose`] among the models of this binary and the weights on this machine.
pub fn select(request: &Request, config: &Config) -> Result<Chosen, Error> {
    choose(
        models::catalog()?.models,
        request,
        config,
        &Model::installed_path,
    )
}

/// The models whose earlier transcript of this recording answers `request`:
/// the pinned one, or else every one [`choose`] could pick. None where it
/// would fail.
pub fn acceptable(request: &Request, config: &Config) -> Vec<Model> {
    let Ok(catalog) = models::catalog() else {
        return Vec::new();
    };
    let hint = request.hint.map(language::code);
    if hint == Some(None) {
        return Vec::new();
    }
    let known = hint
        .flatten()
        .or_else(|| request.audio_language.and_then(language::code));
    let route = known.as_ref().and_then(|l| config.models.routes.get(l));
    let pinned = request.model.or(route.map(String::as_str));
    let mut models = catalog.models;
    models.retain(|model| {
        let named = pinned.is_none_or(|name| model.id == name || model.aliases.contains(&name));
        named
            && match &known {
                Some(language) => model.languages.contains(language),
                None => pinned.is_some() || model.capabilities.language_detection,
            }
    });
    models
}

/// An explicit model wins, then the route for the known language. Either is
/// used or downloaded, never replaced. Otherwise the models that can serve are
/// ranked for the known and usual languages, and failing that the fallback
/// stands. With downloads off, an installed model that can serve replaces an
/// automatic choice; a choice that still needs a download fails.
pub fn choose(
    mut models: Vec<Model>,
    request: &Request,
    config: &Config,
    installed: &dyn Fn(&Model) -> Result<Option<PathBuf>, Error>,
) -> Result<Chosen, Error> {
    let find = |models: &[Model], name: &str| {
        models
            .iter()
            .position(|model| model.id == name || model.aliases.contains(&name))
            .ok_or_else(|| models::unknown(name))
    };
    let explicit = request.model.map(|name| find(&models, name)).transpose()?;
    let hint = request
        .hint
        .map(|given| {
            language::code(given).ok_or_else(|| match explicit {
                Some(index) => unsupported(&models[index], given),
                None => invalid_language(given),
            })
        })
        .transpose()?;
    let known = hint
        .clone()
        .or_else(|| request.audio_language.and_then(language::code));

    let route = known.as_ref().and_then(|l| config.models.routes.get(l));
    let pinned = match (explicit, route) {
        (Some(index), _) => Some(index),
        (None, Some(id)) => Some(find(&models, id)?),
        (None, None) => None,
    };
    let mut misses_usual = false;
    let (model, path, better) = if let Some(index) = pinned {
        let model = models.swap_remove(index);
        if let Some(known) = known.as_ref().filter(|l| !model.languages.contains(l)) {
            return Err(match request.hint {
                _ if explicit.is_none() => misconfigured(
                    format!(
                        "models.routes gives {known} to {}, which does not support it",
                        model.id
                    ),
                    "Change that route, or pass --model ID.",
                ),
                Some(given) => unsupported(&model, given),
                None => Error::new(
                    ErrorCode::InvalidInput,
                    format!(
                        "the audio is tagged {known}, which {} does not support",
                        model.id
                    ),
                    "Pass --lang to say what is really spoken, or choose another --model.",
                ),
            });
        }
        let path = installed(&model)?;
        (model, path, None)
    } else {
        // Only models that can transcribe this at all are ever considered.
        models.retain(|model| match &known {
            Some(language) => model.languages.contains(language),
            None => model.capabilities.language_detection,
        });
        if let Some(known) = known.as_ref().filter(|_| models.is_empty()) {
            return Err(invalid_language(known));
        }
        let languages: Vec<String> = known.iter().chain(&config.languages).cloned().collect();
        let rank = |languages: &[String]| {
            recommend_with(&models, languages, config.preference, installed).map(picked)
        };
        let ranked = if languages.is_empty() {
            None
        } else {
            rank(&languages)?
        };
        let (id, path, better) = match (ranked, &config.models.fallback) {
            (None, Some(id)) => {
                let index = find(&models, id).map_err(|_| {
                    let why = match &known {
                        Some(language) => format!("does not support {language}"),
                        None => "cannot detect the spoken language".to_owned(),
                    };
                    misconfigured(
                        format!("models.fallback is {id}, which {why}"),
                        "Pass --lang or --model, or change models.fallback.",
                    )
                })?;
                (id.clone(), installed(&models[index])?, None)
            }
            (ranked, _) => {
                let choice = match ranked {
                    Some(ranked) => Some(ranked),
                    None => rank(&[])?,
                };
                let downloads = choice.as_ref().is_some_and(|(_, path, _)| path.is_none());
                let stand_in = if config.models.auto_download || !(downloads || choice.is_none()) {
                    None
                } else {
                    on_hand(&mut models, known.as_ref(), config, installed)?
                };
                match stand_in {
                    Some((id, path, misses)) => {
                        misses_usual = misses;
                        (id, Some(path), choice.map(|(best, ..)| best))
                    }
                    None => choice.ok_or_else(|| {
                        Error::new(
                            ErrorCode::ModelUnavailable,
                            "no model can be chosen automatically for this recording",
                            "Pass --model ID; `nocap models list` shows the models.",
                        )
                    })?,
                }
            }
        };
        let index = find(&models, &id)?;
        (models.swap_remove(index), path, better)
    };

    if path.is_none() && !config.models.auto_download {
        return Err(Error::new(
            ErrorCode::ModelUnavailable,
            format!("{} is not installed and downloads are turned off", model.id),
            format!("Run `nocap models pull {}`.", model.id),
        ));
    }
    Ok(Chosen {
        model,
        hint,
        installed: path,
        better,
        misses_usual,
    })
}

/// The installed model to use when downloads are off, and whether speech in an
/// unknown language may be in a usual one it lacks. `models` can all
/// transcribe the recording; if one is installed, it is narrowed to those
/// considered. Models that
/// support every usual language come first, then the ranking, then the
/// unmeasured; with nothing to rank on, the broadest.
fn on_hand(
    models: &mut Vec<Model>,
    known: Option<&String>,
    config: &Config,
    installed: &dyn Fn(&Model) -> Result<Option<PathBuf>, Error>,
) -> Result<Option<(String, PathBuf, bool)>, Error> {
    let mut paths = HashMap::new();
    for model in models.iter() {
        if let Some(path) = installed(model)? {
            paths.insert(model.id.clone(), path);
        }
    }
    if paths.is_empty() {
        return Ok(None);
    }
    models.retain(|model| paths.contains_key(&model.id));
    let covers = |model: &Model| config.languages.iter().all(|l| model.languages.contains(l));
    let all = models.iter().any(covers);
    if all {
        models.retain(covers);
    }
    let languages: Vec<String> = known
        .into_iter()
        .chain(&config.languages)
        .cloned()
        .collect();
    let ranked = if languages.is_empty() || (known.is_none() && !all) {
        None
    } else {
        recommend_with(models, &languages, config.preference, installed)?
            .best
            .map(|best| best.model.id.clone())
    };
    let broadest = || {
        models
            .iter()
            .max_by_key(|m| (m.languages.len(), Reverse(m.weights.size), Reverse(&m.id)))
            .map(|model| model.id.clone())
    };
    Ok(ranked.or_else(broadest).and_then(|id| {
        let path = paths.remove(&id)?;
        Some((id, path, known.is_none() && !all))
    }))
}

/// The model automatic selection would run, its weights, and the better one it
/// stands in for.
fn picked(recommendation: Recommendation) -> Option<(String, Option<PathBuf>, Option<String>)> {
    let used = recommendation.would_use()?;
    let better = recommendation
        .best
        .as_ref()
        .filter(|best| best.model.id != used.model.id)
        .map(|best| best.model.id.clone());
    Some((used.model.id.clone(), used.path.clone(), better))
}

fn unsupported(model: &Model, given: &str) -> Error {
    Error::new(
        ErrorCode::InvalidInput,
        format!("{} does not support the language {given:?}", model.id),
        format!(
            "Pass --lang with one of {}, or leave it out.",
            model.languages.join(", ")
        ),
    )
}

fn invalid_language(given: &str) -> Error {
    Error::new(
        ErrorCode::InvalidInput,
        format!("no offered model supports the language {given:?}"),
        "Pass --lang with a language code such as `en`; `nocap models list` shows each model's.",
    )
}

fn misconfigured(message: String, hint: &str) -> Error {
    Error::new(ErrorCode::InvalidConfig, message, hint)
}
