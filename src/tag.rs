//! The language tag of a recording's audio stream, where it can be believed.

use std::ffi::OsString;
use std::path::Path;
use std::process::Command;

use crate::{language, temp};

/// ISO 639-2 codes, which containers use, for the languages models know.
const THREE_LETTER: &str = "afr:af amh:am ara:ar asm:as aze:az bak:ba bel:be bul:bg ben:bn \
    bod:bo tib:bo bre:br bos:bs cat:ca ces:cs cze:cs cym:cy wel:cy dan:da deu:de ger:de ell:el \
    gre:el spa:es est:et eus:eu baq:eu fas:fa per:fa fin:fi fao:fo fra:fr fre:fr glg:gl guj:gu \
    hau:ha heb:he hin:hi hrv:hr hat:ht hun:hu hye:hy arm:hy ind:id isl:is ice:is ita:it jpn:ja \
    jav:jw kat:ka geo:ka kaz:kk khm:km kan:kn kor:ko lat:la ltz:lb lin:ln lao:lo lit:lt lav:lv \
    mlg:mg mri:mi mao:mi mkd:mk mac:mk mal:ml mon:mn mar:mr msa:ms may:ms mlt:mt mya:my bur:my \
    nep:ne nld:nl dut:nl nno:nn nor:no nob:no oci:oc pan:pa pol:pl pus:ps por:pt ron:ro rum:ro \
    rus:ru san:sa snd:sd sin:si slk:sk slo:sk slv:sl sna:sn som:so sqi:sq alb:sq srp:sr sun:su \
    swe:sv swa:sw tam:ta tel:te tgk:tg tha:th tuk:tk tgl:tl tur:tr tat:tt ukr:uk urd:ur uzb:uz \
    vie:vi yid:yi yor:yo zho:zh chi:zh";

/// What the first audio stream of `path` is tagged as, if that is worth
/// believing. Without ffprobe, or without a tag, nothing is known.
pub fn language(path: &Path) -> Option<String> {
    let mut input = OsString::from("file:");
    input.push(path);
    let mut command = Command::new("ffprobe");
    command
        .args(["-v", "error", "-protocol_whitelist", "file,pipe"])
        .args(["-select_streams", "a:0"])
        .args(["-show_entries", "stream_tags=language", "-of", "csv=p=0"])
        .arg(input);
    let output = temp::output(&mut command).ok()?;
    believed(String::from_utf8(output.stdout).ok()?.trim())
}

/// `und`, `mul` and the like name no language. English is not believed either:
/// Matroska means it when a file says nothing, and many tools write it by
/// default.
fn believed(tag: &str) -> Option<String> {
    let two_letter = THREE_LETTER
        .split_whitespace()
        .filter_map(|pair| pair.split_once(':'))
        .find_map(|(three, two)| three.eq_ignore_ascii_case(tag).then_some(two));
    language::code(two_letter.unwrap_or(tag)).filter(|code| code != "en")
}
