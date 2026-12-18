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

    /// Sprachcode nach außen (`current.toml`, Live-Kanal `list_models`): „de“ bzw. „en“.
    pub fn code(self) -> &'static str {
        match self {
            Self::German => "de",
            Self::English => "en",
        }
    }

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

/// Oberflächensprache für Texte der Engine (Risikozonen, Lochwirkung): `meshkit::Lang`.
pub fn engine_lang() -> meshkit::Lang {
    match language() {
        Language::German => meshkit::Lang::De,
        Language::English => meshkit::Lang::En,
    }
}

/// Name in Anführungszeichen nach Oberflächensprache: Deutsch „Bracket“, Englisch “Bracket”.
pub fn quoted(text: &str) -> String {
    match language() {
        Language::German => format!("\u{201e}{text}\u{201c}"),
        Language::English => format!("\u{201c}{text}\u{201d}"),
    }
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
    let mut out = Vec::new();
    for f in rs_files() {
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

/// Alle `.rs`-Dateien unter `src/` (sortiert).
#[cfg(test)]
fn rs_files() -> Vec<std::path::PathBuf> {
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
    files.sort();
    files
}

/// Deutsch aussehende Stringliterale im Code außerhalb von `tr!`/`tr_ctx` – ohne Kommentare,
/// Testdateien (`*tests.rs`) und `#[cfg(test)]`-Einträge. Liefert (Datei, Zeile, Literal).
#[cfg(test)]
pub(crate) fn german_literals() -> Vec<(std::path::PathBuf, usize, String)> {
    let mut out = Vec::new();
    for f in rs_files() {
        if f.file_name().is_some_and(|n| n.to_string_lossy().ends_with("tests.rs")) {
            continue;
        }
        let src = std::fs::read_to_string(&f).unwrap();
        for (pos, lit) in code_literals(&src) {
            if looks_german(lit) && !inside_tr(&src[..pos]) {
                let line = src[..pos].matches('\n').count() + 1;
                out.push((f.clone(), line, lit.to_owned()));
            }
        }
    }
    out
}

/// Typisch deutsche Wörter in UI-Texten ohne Umlaut (Groß-/Kleinschreibung zählt).
#[cfg(test)]
const GERMAN_WORDS: &[&str] = &[
    "und", "oder", "nicht", "mit", "ist", "sind", "ein", "eine", "einen", "kein", "keine", "Kein",
    "Keine", "wird", "werden", "wurde", "bitte", "Bitte", "noch", "auch", "jetzt", "alle", "Alle",
    "Datei", "Dateien", "Drucker", "Modell", "Modelle", "Loch", "Lage", "Netz", "Halt", "Harz",
    "Vorschau", "Ansicht", "Fehler", "Weiter", "Abbrechen", "Speichern", "Zeigen", "Kritisch",
    "Risiken", "erkannt", "unkalibriert", "Einstellungen", "Auswahl", "Werkzeug", "Schritt",
    "Schichten", "Kippen", "kippen", "Ergebnis", "Bohren", "bohren", "Hohlraum", "Saugnapf",
    "Harzfalle", "Teile", "laden", "einzeln", "entfernen", "verwerfen", "geladen", "ersetzt",
    "Antwort", "Klick", "Knopf", "Maus", "Tastatur", "Sitzung", "Startvorschlag",
];

/// Deutsch: Umlaut oder ß, „ vor Text oder ein Wort aus [`GERMAN_WORDS`].
#[cfg(test)]
fn looks_german(lit: &str) -> bool {
    if lit.contains(['ä', 'ö', 'ü', 'ß', 'Ä', 'Ö', 'Ü']) {
        return true;
    }
    // „ als öffnendes Anführungszeichen vor Text (nicht in Zeichenlisten wie `„“«`)
    let opens_quote = lit.match_indices('\u{201e}').any(|(i, q)| {
        let after = &lit[i + q.len()..];
        after.starts_with(|c: char| c.is_alphanumeric() || c == '{')
    });
    opens_quote || lit.split(|c: char| !c.is_alphabetic()).any(|w| GERMAN_WORDS.contains(&w))
}

/// Steht ein Literal, vor dem `before` steht, in `tr!(…)` oder `tr_ctx(…, …)`?
#[cfg(test)]
fn inside_tr(before: &str) -> bool {
    let b = before.trim_end();
    if b.ends_with("tr!(") || b.ends_with("tr_ctx(") {
        return true;
    }
    // zweites Argument von tr_ctx("kontext", "Text")
    b.rfind("tr_ctx(").is_some_and(|i| {
        let rest = b[i + "tr_ctx(".len()..].trim();
        let Some(ctx) = rest.strip_suffix(',').map(str::trim_end) else { return false };
        ctx.len() >= 2 && ctx.starts_with('"') && ctx.ends_with('"') && ctx.matches('"').count() == 2
    })
}

/// Stringliterale im Code (Startposition, Inhalt roh): ohne Kommentare und ohne `#[cfg(test)]`-
/// Einträge (Modul, Funktion, Konstante, `use`). Kennt `"…"`, `r"…"`, `r#"…"#`, `b"…"` und
/// überspringt Zeichenliterale.
#[cfg(test)]
fn code_literals(src: &str) -> Vec<(usize, &str)> {
    let b = src.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    // Klammertiefe; Tiefe, ab der ein `#[cfg(test)]`-Block läuft; Attribut wartet auf sein Element
    let (mut depth, mut test_depth, mut pending) = (0usize, None::<usize>, false);
    while i < b.len() {
        let rest = &src[i..];
        let skip = test_depth.is_some() || pending;
        if rest.starts_with("//") {
            i += rest.find('\n').unwrap_or(rest.len());
        } else if rest.starts_with("/*") {
            let mut d = 0;
            while i < b.len() {
                if src[i..].starts_with("/*") {
                    d += 1;
                    i += 2;
                } else if src[i..].starts_with("*/") {
                    d -= 1;
                    i += 2;
                    if d == 0 {
                        break;
                    }
                } else {
                    i += 1;
                }
            }
        } else if rest.starts_with("#[cfg(test)]") {
            pending = true;
            i += "#[cfg(test)]".len();
        } else if b[i] == b'{' {
            if pending && test_depth.is_none() {
                test_depth = Some(depth);
            }
            pending = false;
            depth += 1;
            i += 1;
        } else if b[i] == b'}' {
            depth = depth.saturating_sub(1);
            if test_depth == Some(depth) {
                test_depth = None;
            }
            i += 1;
        } else if b[i] == b';' {
            if test_depth.is_none() {
                pending = false;
            }
            i += 1;
        } else if let Some(hashes) = raw_start(src, i) {
            let start = i + rest.find('"').unwrap() + 1;
            let close = format!("\"{}", "#".repeat(hashes));
            let end = src[start..].find(&close).map_or(b.len(), |e| start + e);
            if !skip {
                out.push((i, &src[start..end]));
            }
            i = end + close.len();
        } else if b[i] == b'"' {
            let mut j = i + 1;
            while j < b.len() && b[j] != b'"' {
                j += if b[j] == b'\\' { 2 } else { 1 };
            }
            if !skip {
                out.push((i, &src[i + 1..j.min(b.len())]));
            }
            i = j + 1;
        } else if b[i] == b'\'' {
            // Zeichenliteral überspringen ('"', '\'', '\u{…}'); Lebensdauern ('a) bleiben
            let end = if rest[1..].starts_with("\\'") {
                Some(2) // '\''
            } else {
                rest[1..].find('\'').filter(|&e| {
                    let inner = &rest[1..1 + e];
                    inner.chars().count() == 1 || inner.starts_with('\\')
                })
            };
            i += end.map_or(1, |e| e + 2);
        } else {
            i += rest.chars().next().map_or(1, char::len_utf8);
        }
    }
    out
}

/// Beginnt bei `i` ein Rohstring (`r"`, `r#"`, `br"` …)? Liefert die Zahl der `#`.
#[cfg(test)]
fn raw_start(src: &str, i: usize) -> Option<usize> {
    if src[..i].ends_with(|c: char| c.is_alphanumeric() || c == '_') {
        return None;
    }
    let rest = src[i..].strip_prefix('b').unwrap_or(&src[i..]);
    let rest = rest.strip_prefix('r')?;
    let hashes = rest.len() - rest.trim_start_matches('#').len();
    rest[hashes..].starts_with('"').then_some(hashes)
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

    /// Deutsche Texte gehören in die Kataloge: im Code englisch mit `tr!("…")`. Ausnahmen nur mit
    /// Grund – Texte, die ORSA vom MCP-Server liest (ältere Server schreiben deutsch), ein
    /// Protokoll-Marker und die deutsche Sprachvorgabe für Claude.
    #[test]
    fn no_german_literals_outside_tr() {
        const ALLOWED: &[(&str, &str)] = &[
            // Ton der Tags und Stützen-Block in Assistenten-Karten: Wörter des MCP-Servers
            ("interface/cards.rs", "Kritisch"),
            ("interface/cards.rs", "unkalibriert"),
            ("interface/cards.rs", "Prüfen"),
            ("interface/cards.rs", "Keine Risiken erkannt"),
            ("interface/cards.rs", "Stützen"),
            // Ablehnung weiterer Clients: der MCP-Server erkennt „anderen Sitzung“
            ("system/live.rs", "ORSA ist mit einer anderen Sitzung verbunden: "),
            // Sprachvorgabe für Claude bei deutscher Oberfläche
            ("system/assistant_chat.rs", "## Sprache"),
        ];
        let found: Vec<String> = german_literals()
            .into_iter()
            .filter(|(f, _, lit)| {
                let f = f.to_string_lossy().replace('\\', "/");
                !ALLOWED.iter().any(|(file, start)| f.ends_with(file) && lit.starts_with(start))
            })
            .map(|(f, line, lit)| format!("{}:{line}: {lit:?}", f.display()))
            .collect();
        assert!(found.is_empty(), "{} deutsche Texte außerhalb von tr!:\n{}", found.len(), found.join("\n"));
    }

    #[test]
    fn german_literal_scanner() {
        let src = r##"
            // Kommentar: „Datei geöffnet“
            let a = tr!("File opened: {name}");
            let b = "Datei geöffnet";
            let c = crate::i18n::tr_ctx("hole side", "top");
            let d = r#"Löcher "gebohrt""#;
            let e = '"'; let q = '\''; let f = "Drucker wählen";
            fn l<'a>(x: &'a str) -> &'a str { "Loch" }
            #[cfg(test)]
            mod tests { fn t() { let x = "Löcher"; } }
            let g = "„{name}“"; let h = "„“«";
        "##;
        let lits: Vec<&str> = (code_literals(src).into_iter())
            .filter(|(p, l)| looks_german(l) && !inside_tr(&src[..*p]))
            .map(|(_, l)| l)
            .collect();
        assert_eq!(lits, ["Datei geöffnet", "Löcher \"gebohrt\"", "Drucker wählen", "Loch", "„{name}“"]);
        assert!(!looks_german("Deutsch") && !looks_german("Supports") && looks_german("Halt"));
        assert!(inside_tr(r#"x = tr_ctx("hole side", "#) && !inside_tr(r#"f("a", "#));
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
