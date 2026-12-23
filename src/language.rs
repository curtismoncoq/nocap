//! The language codes the offered models understand.

use crate::models;

/// `text` as the code recommendation and recognition match exactly: `en-US`
/// is `en`, `zh-Hant` is `zh`. `None` if it is not a language code an offered
/// model knows, such as `english`, or a translation such as `fr-t-en`.
///
/// This is for choosing and hinting a model. Caption tracks are matched on
/// their full code.
pub fn code(text: &str) -> Option<String> {
    let mut parts = text.trim().split(['-', '_']);
    let primary = parts.next()?.to_ascii_lowercase();
    // Only a script or a region may follow.
    let subtag = |part: &str| match part.len() {
        2 | 4 => part.bytes().all(|b| b.is_ascii_alphabetic()),
        3 => part.bytes().all(|b| b.is_ascii_digit()),
        _ => false,
    };
    if !parts.all(subtag) {
        return None;
    }
    // Withdrawn codes that are still in use.
    let primary = match primary.as_str() {
        "iw" => "he".to_owned(),
        "in" => "id".to_owned(),
        "ji" => "yi".to_owned(),
        _ => advertised(&primary).to_owned(),
    };
    models::knows_language(&primary).then_some(primary)
}

/// The code models advertise, for one they are measured under.
pub(crate) fn advertised(code: &str) -> &str {
    match code {
        "nb" => "no",
        "jv" => "jw",
        "fil" => "tl",
        _ => code,
    }
}
