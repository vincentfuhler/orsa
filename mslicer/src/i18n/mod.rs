//! mslicer-ai: minimale Lokalisierung.
//!
//! Texte bleiben im Code englisch und laufen durch [`tr`] bzw. `tr!("…")`. Übersetzungen stehen in
//! `i18n/<sprache>.toml` als `"English" = "Übersetzung"`. Fehlt ein Eintrag, wird der englische Text
//! angezeigt. Die Sprache ist global (eine UI pro Prozess) und wird aus `UiConfig::language` gesetzt.

use std::{
    collections::HashMap,
    sync::{
        OnceLock,
        atomic::{AtomicU8, Ordering},
    },
};

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Language {
    #[default]
    German,
    English,
}

impl Language {
    pub const ALL: [Self; 2] = [Self::German, Self::English];

    /// Name in der jeweiligen Sprache selbst (nicht übersetzen).
    pub fn native_name(self) -> &'static str {
        match self {
            Self::German => "Deutsch",
            Self::English => "English",
        }
    }
}

static CURRENT: AtomicU8 = AtomicU8::new(0);
static GERMAN: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();

pub fn set_language(lang: Language) {
    CURRENT.store(lang as u8, Ordering::Relaxed);
}

pub fn language() -> Language {
    match CURRENT.load(Ordering::Relaxed) {
        0 => Language::German,
        _ => Language::English,
    }
}

/// Ganze Zahl mit Tausendertrennzeichen nach Oberflächensprache: Deutsch „179.238“,
/// Englisch „179,238“. Dezimalzahlen mit Komma bleiben davon unberührt.
pub fn thousands(n: impl TryInto<u64>) -> String {
    let sep = match language() {
        Language::German => '.',
        Language::English => ',',
    };
    group_thousands(n.try_into().unwrap_or(u64::MAX), sep)
}

fn group_thousands(n: u64, sep: char) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(sep);
        }
        out.push(c);
    }
    out
}

/// Einzahl oder Mehrzahl nach `n` (Deutsch wie Englisch: nur genau 1 ist Einzahl, auch „0 Objekte“).
/// Beide Formen übersetzt übergeben: `plural(n, tr!("object"), tr!("objects"))`.
pub fn plural<'a>(n: impl TryInto<u64>, one: &'a str, many: &'a str) -> &'a str {
    if n.try_into().is_ok_and(|n| n == 1) { one } else { many }
}

/// Anzahl mit passendem Wort: „1 Objekt“, „3 Objekte“, „1.234 Dreiecke“ (Tausendertrennzeichen
/// nach Sprache). Beide Formen übersetzt übergeben: `count(n, tr!("object"), tr!("objects"))`.
pub fn count(n: impl TryInto<u64>, one: &str, many: &str) -> String {
    let n = n.try_into().unwrap_or(u64::MAX);
    format!("{} {}", thousands(n), plural(n, one, many))
}

/// Dezimaltrennzeichen der Oberfläche: Deutsch Komma, Englisch Punkt.
pub fn decimal_separator() -> char {
    match language() {
        Language::German => ',',
        Language::English => '.',
    }
}

/// Zahl für Eingabefelder (`DragValue`, Slider) nach Oberflächensprache: Deutsch „43,5“,
/// Englisch „43.5“. `decimals` wie bei egui (mindestens … höchstens Nachkommastellen).
pub fn format_number(value: f64, decimals: std::ops::RangeInclusive<usize>) -> String {
    with_separator(egui::emath::format_with_decimals_in_range(value, decimals), decimal_separator())
}

/// Zahl mit fester Zahl an Nachkommastellen nach Oberflächensprache („0,40“ bzw. „0.40“).
pub fn fixed(value: f64, decimals: usize) -> String {
    with_separator(format!("{value:.decimals$}"), decimal_separator())
}

fn with_separator(text: String, sep: char) -> String {
    if sep == '.' { text } else { text.replace('.', &sep.to_string()) }
}

/// Liest eine Zahl aus einem Eingabefeld – unabhängig von der Sprache mit Punkt oder Komma als
/// Dezimaltrennzeichen („43,5“, „43.5“). Stehen beide da, ist das letzte das Dezimaltrennzeichen
/// und das andere ein Tausendertrennzeichen („1.234,5“, „1,234.5“). Leerzeichen werden
/// übergangen, „−“ gilt als Minus.
pub fn parse_number(text: &str) -> Option<f64> {
    let mut text: String = text
        .chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| if c == '−' { '-' } else { c })
        .collect();
    if let (Some(dot), Some(comma)) = (text.rfind('.'), text.rfind(',')) {
        let thousands = if dot > comma { ',' } else { '.' };
        text.retain(|c| c != thousands);
    }
    text.replace(',', ".").parse().ok()
}

fn german() -> &'static HashMap<&'static str, &'static str> {
    GERMAN.get_or_init(|| {
        // spätere Kataloge gewinnen: Ribbon-Begriffe (z. B. „Ausrichten“) vor älteren Einträgen
        let mut map = parse(include_str!("de_consts.toml"));
        map.extend(parse(include_str!("de.toml")));
        map.extend(parse(include_str!("de_ribbon.toml")));
        map
    })
}

fn parse(src: &'static str) -> HashMap<&'static str, &'static str> {
    let table: HashMap<String, String> = toml::from_str(src).unwrap_or_else(|err| {
        tracing::warn!("i18n: de.toml invalid: {err}");
        HashMap::new()
    });
    table
        .into_iter()
        .map(|(k, v)| (&*Box::leak(k.into_boxed_str()), &*Box::leak(v.into_boxed_str())))
        .collect()
}

/// Übersetzt einen englischen UI-Text in die aktuelle Sprache.
pub fn tr(text: &'static str) -> &'static str {
    match language() {
        Language::English => text,
        Language::German => german().get(text).copied().unwrap_or(text),
    }
}

/// Übersetzung mit Kontext, wenn derselbe englische Text je nach Stelle anders heißt
/// (z. B. „Light“: Design „Hell“ vs. Stützen „Leicht“). Katalog-Schlüssel: `"<kontext>|<text>"`.
pub fn tr_ctx(context: &'static str, text: &'static str) -> &'static str {
    if language() == Language::English {
        return text;
    }
    let key = format!("{context}|{text}");
    german().get(key.as_str()).copied().unwrap_or_else(|| tr(text))
}

#[macro_export]
macro_rules! tr {
    ($text:literal) => {
        $crate::i18n::tr($text)
    };
}

/// Alle `tr!("…")`-Texte im Quellcode (Datei, Text) – ohne solche mit Escapes (im Rohtext nicht
/// vergleichbar). Für die Tests (Übersetzungen vollständig, Schrift kann jedes Zeichen).
#[cfg(test)]
pub(crate) fn tr_literals() -> Vec<(std::path::PathBuf, String)> {
    fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                out.push(p);
            }
        }
    }
    let mut files = Vec::new();
    walk(std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/src")), &mut files);
    let mut out = Vec::new();
    for f in files {
        if f.ends_with("i18n/mod.rs") {
            continue; // `include_str!("…")` sieht für den Scanner wie `tr!("…")` aus
        }
        let src = std::fs::read_to_string(&f).unwrap();
        for (pos, _) in src.match_indices("tr!(\"") {
            // `include_str!("…")` u. ä. ausschließen
            if src[..pos].ends_with(|c: char| c.is_alphanumeric() || c == '_') {
                continue;
            }
            let part = &src[pos + 5..];
            let Some(end) = part.find("\")") else { continue };
            let key = &part[..end];
            if key.contains('\\') {
                continue; // Escapes: nicht im Rohtext vergleichbar
            }
            out.push((f.clone(), key.to_owned()));
        }
    }
    out
}

/// Alle Einträge der deutschen Kataloge (englischer Schlüssel, Übersetzung) – für die Tests.
#[cfg(test)]
pub(crate) fn german_catalog() -> impl Iterator<Item = (&'static str, &'static str)> {
    german().iter().map(|(k, v)| (*k, *v))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_parses_and_has_no_empty_values() {
        let de = german();
        assert!(!de.is_empty());
        for (k, v) in de {
            assert!(!v.trim().is_empty(), "leere Übersetzung für {k:?}");
            // führende/abschließende Leerzeichen (Icon-Abstände) müssen erhalten bleiben
            assert_eq!(k.starts_with(' '), v.starts_with(' '), "Leerzeichen am Anfang: {k:?}");
        }
    }

    /// Jeder `tr!("…")`-Text im Quellcode braucht eine deutsche Übersetzung.
    #[test]
    fn every_tr_literal_is_translated() {
        let de = german();
        let mut missing: Vec<String> = (tr_literals().into_iter())
            .filter(|(_, key)| !de.contains_key(key.as_str()))
            .map(|(f, key)| format!("{}: {key:?}", f.display()))
            .collect();
        missing.sort();
        missing.dedup();
        assert!(missing.is_empty(), "{} fehlende Übersetzungen:\n{}", missing.len(), missing.join("\n"));
    }

    #[test]
    fn thousands_grouping() {
        assert_eq!(group_thousands(0, '.'), "0");
        assert_eq!(group_thousands(999, '.'), "999");
        assert_eq!(group_thousands(1000, '.'), "1.000");
        assert_eq!(group_thousands(179_238, '.'), "179.238");
        assert_eq!(group_thousands(179_238, ','), "179,238");
        assert_eq!(group_thousands(12_345_678, ','), "12,345,678");
    }

    #[test]
    fn plural_forms() {
        assert_eq!(plural(0, "object", "objects"), "objects");
        assert_eq!(plural(1, "object", "objects"), "object");
        assert_eq!(plural(2_usize, "Objekt", "Objekte"), "Objekte");
        assert_eq!(plural(-1_i32, "object", "objects"), "objects");
        assert_eq!(count(1_usize, "Objekt", "Objekte"), "1 Objekt");
        assert_eq!(count(3_usize, "Objekt", "Objekte"), "3 Objekte");
        assert_eq!(count(0_u32, "Schicht", "Schichten"), "0 Schichten");
        // jede Mehrzahl-/Einzahlform im Katalog übersetzt
        let de = german();
        for word in ["object", "objects", "triangle", "triangles", "model", "models", "layer", "layers", "step", "steps"] {
            assert!(de.contains_key(word), "fehlende Übersetzung für {word:?}");
        }
        assert_eq!(de["object"], "Objekt");
        assert_eq!(de["step"], "Schritt");
    }

    #[test]
    fn number_format_by_separator() {
        assert_eq!(with_separator("43.5".into(), ','), "43,5");
        assert_eq!(with_separator("0.40".into(), ','), "0,40");
        assert_eq!(with_separator("50.00".into(), '.'), "50.00");
        assert_eq!(with_separator("12".into(), ','), "12");
        assert_eq!(with_separator(egui::emath::format_with_decimals_in_range(43.5, 1..=1), ','), "43,5");
    }

    #[test]
    fn number_parsing_accepts_dot_and_comma() {
        assert_eq!(parse_number("43,5"), Some(43.5));
        assert_eq!(parse_number("43.5"), Some(43.5));
        assert_eq!(parse_number(" 0,40 "), Some(0.4));
        assert_eq!(parse_number("−12,25"), Some(-12.25));
        assert_eq!(parse_number("-3"), Some(-3.0));
        assert_eq!(parse_number("1.234,5"), Some(1234.5));
        assert_eq!(parse_number("1,234.5"), Some(1234.5));
        assert_eq!(parse_number("1 234,5"), Some(1234.5));
        assert_eq!(parse_number(""), None);
        assert_eq!(parse_number("abc"), None);
        // Anzeige und Eingabe passen zusammen
        for sep in [',', '.'] {
            let shown = with_separator(egui::emath::format_with_decimals_in_range(-7.25, 2..=2), sep);
            assert_eq!(parse_number(&shown), Some(-7.25));
        }
    }

    #[test]
    fn fallback_and_switch() {
        set_language(Language::German);
        assert_eq!(tr("__not_in_catalog__"), "__not_in_catalog__");
        set_language(Language::English);
        assert_eq!(tr("Cancel"), "Cancel");
        set_language(Language::German);
    }
}

/// Laufzeit-Gegenstück zu `const_format::concatcp!` für Texte mit `tr!` (Icon + übersetzter Text).
#[macro_export]
macro_rules! cat {
    ($($e:expr),+ $(,)?) => {{
        let mut s = String::new();
        $( s.push_str(&$e); )+
        s
    }};
}
