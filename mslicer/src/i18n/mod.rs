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
        let de = german();
        let mut missing = Vec::new();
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
                if !de.contains_key(key) {
                    missing.push(format!("{}: {key:?}", f.display()));
                }
            }
        }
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
