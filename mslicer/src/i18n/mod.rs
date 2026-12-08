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

fn german() -> &'static HashMap<&'static str, &'static str> {
    GERMAN.get_or_init(|| parse(include_str!("de.toml")))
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

/// Wie [`tr`], für zur Laufzeit erzeugte Texte (z. B. Platzhalter `{}` im Katalog-Schlüssel).
/// `tr_fmt("Loaded {} models", &[&n])` – Platzhalter werden der Reihe nach ersetzt.
pub fn tr_fmt(template: &'static str, args: &[&dyn std::fmt::Display]) -> String {
    let mut out = String::new();
    let mut parts = tr(template).split("{}");
    if let Some(first) = parts.next() {
        out.push_str(first);
    }
    for (i, part) in parts.enumerate() {
        if let Some(a) = args.get(i) {
            out.push_str(&a.to_string());
        }
        out.push_str(part);
    }
    out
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

    #[test]
    fn fallback_and_switch() {
        set_language(Language::German);
        assert_eq!(tr("__not_in_catalog__"), "__not_in_catalog__");
        set_language(Language::English);
        assert_eq!(tr("Cancel"), "Cancel");
        set_language(Language::German);
    }
}
