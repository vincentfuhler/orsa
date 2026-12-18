//! SolidCraft: ORSA unter „Send to Slicer“ → „Custom…“ eintragen.
//!
//! `~/Library/Application Support/SolidCraft/app.ron` ist der eframe-Speicher: eine RON-Map
//! `{ "schlüssel": "wert", … }`, deren Werte Zeichenketten sind. Unter `"solidcraft.prefs"`
//! steht ein JSON-Text; darin unter `"preferences"` u. a. `"custom_slicers":[]`,
//! `"send_slicer":""` und `"send_formats":{}`.
//!
//! # TODO (Schema unbekannt)
//!
//! Wie ein Eintrag in `custom_slicers` aussieht, ließ sich nicht sicher bestimmen: die Liste
//! ist auf diesem Rechner leer, die Programmdatei verrät nur die Feldnamen der Einstellungen
//! (`custom_slicers`, `send_slicer`, `send_formats`) und das Format von `file.slicers`
//! (`{id, name, program, icon?}`; `id` ist für selbst gewählte Programme `custom`). Ob ein
//! gespeicherter Eintrag genauso aussieht, ein reiner Pfad ist oder anders, ist offen; ebenso,
//! welchen Wert `send_slicer` für ein eigenes Programm bekommt.
//!
//! Deshalb schreibt [`install`] nur mit einem vom Aufrufer übergebenen Eintrag
//! ([`orsa_entry`] liefert bis dahin [`IntegrationError::SchemaUnknown`]). Sicher klären:
//! ORSA einmal von Hand in SolidCraft unter „Send to Slicer“ → „Custom…“ hinzufügen,
//! SolidCraft beenden und dann [`inspect`] lesen – das zeigt den echten Eintrag.
//!
//! Alles Übrige ist fertig und getestet: RON-Zeichenkette lesen/schreiben (nur dieser Wert
//! ändert sich, der Rest der Datei bleibt Byte für Byte gleich), JSON-Felder gezielt
//! ersetzen (keine Umsortierung), Idempotenz, Sicherung, Rückgängig, Laufzeitprüfung.

use std::{
    fs,
    ops::Range,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail};
use serde_json::Value;

use crate::{FileChange, IntegrationError, files, process};

pub const PREFS_KEY: &str = "solidcraft.prefs";
/// Objekt im Prefs-JSON, in dem die Slicer-Felder liegen.
pub const SECTION_KEY: &str = "preferences";
pub const CUSTOM_KEY: &str = "custom_slicers";
pub const SELECTED_KEY: &str = "send_slicer";

pub fn config_path() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .map(|home| PathBuf::from(home).join("Library/Application Support/SolidCraft/app.ron"))
}

/// TODO(schema): Eintrag für ORSA in `custom_slicers`. Erst freischalten, wenn das Format an
/// einem echten, von SolidCraft selbst angelegten Eintrag bestätigt ist (siehe Moduldoku).
pub fn orsa_entry(_app: &str) -> Result<Value> {
    Err(IntegrationError::SchemaUnknown("SolidCraft custom_slicers-Eintrag").into())
}

#[derive(Debug, Clone, PartialEq)]
pub struct SolidCraftState {
    pub custom_slicers: Vec<Value>,
    pub send_slicer: Option<String>,
}

impl SolidCraftState {
    /// Ist ein Eintrag vorhanden, der irgendwo den ORSA-Pfad enthält?
    pub fn has_app(&self, app: &str) -> bool {
        self.custom_slicers.iter().any(|e| mentions(e, app))
    }
}

/// Enthält der JSON-Wert irgendwo eine Zeichenkette, die auf `app` zeigt (das Bundle oder
/// eine Datei darin)?
fn mentions(value: &Value, app: &str) -> bool {
    let app = app.trim_end_matches('/');
    match value {
        Value::String(s) => {
            let s = s.trim_end_matches('/');
            s == app || s.starts_with(&format!("{app}/"))
        }
        Value::Array(items) => items.iter().any(|v| mentions(v, app)),
        Value::Object(map) => map.values().any(|v| mentions(v, app)),
        _ => false,
    }
}

// ---------------------------------------------------------------------------------------------
// Datei
// ---------------------------------------------------------------------------------------------

pub fn inspect(path: &Path) -> Result<SolidCraftState> {
    let text =
        fs::read_to_string(path).map_err(|_| IntegrationError::ConfigMissing(path.into()))?;
    let (prefs, _) = read_prefs(&text)?;
    read_state(&prefs)
}

/// Fügt `entry` zu `custom_slicers` hinzu (falls noch kein Eintrag auf `app` zeigt) und setzt
/// `send_slicer` auf `select` (falls angegeben). Verweigert, solange SolidCraft läuft.
pub fn install(
    path: &Path,
    app: &str,
    entry: &Value,
    select: Option<&str>,
    dry_run: bool,
) -> Result<FileChange> {
    install_with(
        path,
        app,
        entry,
        select,
        dry_run,
        process::solidcraft_running(),
    )
}

pub fn install_with(
    path: &Path,
    app: &str,
    entry: &Value,
    select: Option<&str>,
    dry_run: bool,
    running: bool,
) -> Result<FileChange> {
    if running && !dry_run {
        return Err(IntegrationError::AppRunning("SolidCraft").into());
    }
    let old = fs::read_to_string(path).map_err(|_| IntegrationError::ConfigMissing(path.into()))?;
    let new = apply(&old, app, entry, select)?;
    files::write_with_backup(path, old.as_bytes(), new.as_bytes(), dry_run)
}

pub fn undo(path: &Path, dry_run: bool) -> Result<FileChange> {
    if process::solidcraft_running() && !dry_run {
        return Err(IntegrationError::AppRunning("SolidCraft").into());
    }
    files::restore_latest(path, dry_run)
}

// ---------------------------------------------------------------------------------------------
// Reine Textumformung
// ---------------------------------------------------------------------------------------------

/// Ganze `app.ron` → neue `app.ron` (unverändert, wenn schon eingetragen).
pub fn apply(app_ron: &str, app: &str, entry: &Value, select: Option<&str>) -> Result<String> {
    if !mentions(entry, app) {
        bail!("Eintrag zeigt nicht auf {app}");
    }
    let (prefs, literal) = read_prefs(app_ron)?;
    let state = read_state(&prefs)?;

    let mut new_prefs = prefs.clone();
    if !state.has_app(app) {
        let mut list = state.custom_slicers.clone();
        list.push(entry.clone());
        set_member(
            &mut new_prefs,
            SECTION_KEY,
            CUSTOM_KEY,
            &serde_json::to_string(&list)?,
        )?;
    }
    if let Some(select) = select
        && state.send_slicer.as_deref() != Some(select)
    {
        set_member(
            &mut new_prefs,
            SECTION_KEY,
            SELECTED_KEY,
            &serde_json::to_string(select)?,
        )?;
    }
    if new_prefs == prefs {
        return Ok(app_ron.to_owned());
    }
    serde_json::from_str::<Value>(&new_prefs).context("interner Fehler: JSON ungültig")?;

    let mut out = app_ron.to_owned();
    out.replace_range(literal, &ron_string(&new_prefs));
    Ok(out)
}

pub fn read_state(prefs: &str) -> Result<SolidCraftState> {
    let root: Value = serde_json::from_str(prefs).context("solidcraft.prefs ist kein JSON")?;
    let value = (root.get(SECTION_KEY).filter(|v| v.is_object()))
        .with_context(|| format!("solidcraft.prefs ohne Objekt \"{SECTION_KEY}\""))?;
    let custom_slicers = match value.get(CUSTOM_KEY) {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(items)) => items.clone(),
        Some(other) => bail!("custom_slicers hat unerwarteten Typ: {other}"),
    };
    let send_slicer = value
        .get(SELECTED_KEY)
        .and_then(Value::as_str)
        .map(str::to_owned);
    Ok(SolidCraftState {
        custom_slicers,
        send_slicer,
    })
}

/// Den JSON-Text unter `"solidcraft.prefs"` und den Bereich seines RON-Literals finden.
pub fn read_prefs(app_ron: &str) -> Result<(String, Range<usize>)> {
    let key = format!("\"{PREFS_KEY}\"");
    let mut search = 0;
    while let Some(i) = app_ron[search..].find(&key) {
        let after = search + i + key.len();
        let rest = &app_ron[after..];
        let trimmed = rest.trim_start();
        if let Some(value) = trimmed.strip_prefix(':') {
            let value_start = after + (rest.len() - trimmed.len()) + 1;
            let lead = value.len() - value.trim_start().len();
            let start = value_start + lead;
            let (text, len) = parse_ron_string(&app_ron[start..])?;
            return Ok((text, start..start + len));
        }
        search = after;
    }
    bail!("\"{PREFS_KEY}\" nicht in app.ron gefunden")
}

/// RON-Zeichenkette am Anfang von `s` → (Inhalt, Länge des Literals in Bytes).
fn parse_ron_string(s: &str) -> Result<(String, usize)> {
    let mut chars = s.char_indices();
    match chars.next() {
        Some((_, '"')) => {}
        _ => bail!("RON: Zeichenkette erwartet"),
    }
    let mut out = String::new();
    while let Some((i, c)) = chars.next() {
        match c {
            '"' => return Ok((out, i + 1)),
            '\\' => {
                let (_, e) = chars.next().context("RON: Escape am Ende")?;
                match e {
                    '"' => out.push('"'),
                    '\\' => out.push('\\'),
                    '\'' => out.push('\''),
                    '/' => out.push('/'),
                    'n' => out.push('\n'),
                    'r' => out.push('\r'),
                    't' => out.push('\t'),
                    '0' => out.push('\0'),
                    'b' => out.push('\u{8}'),
                    'f' => out.push('\u{c}'),
                    'x' => {
                        let hex: String = (0..2)
                            .filter_map(|_| chars.next().map(|(_, c)| c))
                            .collect();
                        out.push(u8::from_str_radix(&hex, 16).context("RON: \\x")? as char);
                    }
                    'u' => {
                        let mut hex = String::new();
                        let braced = s[i + 2..].starts_with('{');
                        if braced {
                            chars.next();
                            for (_, c) in chars.by_ref() {
                                if c == '}' {
                                    break;
                                }
                                hex.push(c);
                            }
                        } else {
                            hex = (0..4)
                                .filter_map(|_| chars.next().map(|(_, c)| c))
                                .collect();
                        }
                        let code = u32::from_str_radix(&hex, 16).context("RON: \\u")?;
                        out.push(char::from_u32(code).context("RON: ungültiges Zeichen")?);
                    }
                    other => bail!("RON: unbekanntes Escape \\{other}"),
                }
            }
            c => out.push(c),
        }
    }
    bail!("RON: Zeichenkette nicht geschlossen")
}

/// Wie RON schreibt: `"` und `\` maskieren, Steuerzeichen als Escape.
fn ron_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 16);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\u{{{:x}}}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Wert von `json[section][key]` ersetzen bzw. am Ende von `section` anhängen – ohne den
/// Rest neu zu serialisieren (Reihenfolge und Zahlenformat bleiben).
fn set_member(json: &mut String, section: &str, key: &str, value: &str) -> Result<()> {
    let (_, outer) = (top_level_members(json)?
        .into_iter()
        .find(|(k, _)| k == section))
    .with_context(|| format!("JSON ohne \"{section}\""))?;
    let inner = &json[outer.clone()];
    let members = top_level_members(inner)?;
    if let Some((_, range)) = members.iter().find(|(k, _)| k == key) {
        let range = outer.start + range.start..outer.start + range.end;
        json.replace_range(range, value);
        return Ok(());
    }
    let close = outer.start + inner.rfind('}').context("JSON-Objekt nicht geschlossen")?;
    let sep = if members.is_empty() { "" } else { "," };
    json.insert_str(
        close,
        &format!("{sep}{}:{value}", serde_json::to_string(key)?),
    );
    Ok(())
}

/// Schlüssel und Wertbereiche der obersten Ebene eines JSON-Objekts.
fn top_level_members(json: &str) -> Result<Vec<(String, Range<usize>)>> {
    let bytes = json.as_bytes();
    let mut i = skip_ws(bytes, 0);
    if bytes.get(i) != Some(&b'{') {
        bail!("JSON-Objekt erwartet");
    }
    i += 1;
    let mut members = Vec::new();
    loop {
        i = skip_ws(bytes, i);
        match bytes.get(i) {
            Some(b'}') => return Ok(members),
            Some(b',') => {
                i += 1;
                continue;
            }
            Some(b'"') => {}
            _ => bail!("JSON: Schlüssel erwartet bei {i}"),
        }
        let key_end = skip_string(bytes, i)?;
        let key: String = serde_json::from_str(&json[i..key_end])?;
        i = skip_ws(bytes, key_end);
        if bytes.get(i) != Some(&b':') {
            bail!("JSON: ':' erwartet bei {i}");
        }
        let start = skip_ws(bytes, i + 1);
        let end = skip_value(bytes, start)?;
        members.push((key, start..end));
        i = end;
    }
}

fn skip_ws(b: &[u8], mut i: usize) -> usize {
    while i < b.len() && b[i].is_ascii_whitespace() {
        i += 1;
    }
    i
}

fn skip_string(b: &[u8], start: usize) -> Result<usize> {
    let mut i = start + 1;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 2,
            b'"' => return Ok(i + 1),
            _ => i += 1,
        }
    }
    bail!("JSON: Zeichenkette nicht geschlossen")
}

fn skip_value(b: &[u8], start: usize) -> Result<usize> {
    match b.get(start) {
        Some(b'"') => skip_string(b, start),
        Some(b'{') | Some(b'[') => {
            let mut depth = 0usize;
            let mut i = start;
            while i < b.len() {
                match b[i] {
                    b'"' => {
                        i = skip_string(b, i)?;
                        continue;
                    }
                    b'{' | b'[' => depth += 1,
                    b'}' | b']' => {
                        depth -= 1;
                        if depth == 0 {
                            return Ok(i + 1);
                        }
                    }
                    _ => {}
                }
                i += 1;
            }
            bail!("JSON: Klammer nicht geschlossen")
        }
        Some(_) => {
            let mut i = start;
            while i < b.len() && !matches!(b[i], b',' | b'}' | b']') && !b[i].is_ascii_whitespace()
            {
                i += 1;
            }
            Ok(i)
        }
        None => bail!("JSON: Wert erwartet"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::tests::temp_dir;
    use serde_json::json;

    const APP: &str = "/Applications/ORSA.app";

    fn fixture() -> String {
        let prefs = r#"{"agent_cursor":{"follow_camera":false,"speed":1.0},"panel":{"text":"{\"a\":[1,2]}"},"preferences":{"custom_slicers":[],"dark":true,"send_formats":{},"send_slicer":"","zoom":1.25},"recent":[]}"#;
        format!(
            "{{\n    \"solidcraft.prefs\": {},\n    \"egui\": \"(x:1)\",\n    \"window\": \"(fullscreen:false)\",\n}}",
            ron_string(prefs)
        )
    }

    /// Beispiel-Eintrag nur für Tests – NICHT das echte Schema (siehe TODO).
    fn entry() -> Value {
        json!({"name": "ORSA", "program": APP})
    }

    #[test]
    fn ron_string_roundtrip() {
        let text = fixture();
        let (prefs, range) = read_prefs(&text).unwrap();
        assert!(prefs.starts_with("{\"agent_cursor\""));
        assert_eq!(&text[range.clone()], ron_string(&prefs));
        let (s, len) = parse_ron_string("\"a\\u{e4}\\x41\\n\\\"\" rest").unwrap();
        assert_eq!((s.as_str(), len), ("aäA\n\"", 17));
    }

    #[test]
    fn adds_entry_selects_and_is_idempotent() {
        let text = fixture();
        let out = apply(&text, APP, &entry(), Some("custom")).unwrap();
        let (prefs, _) = read_prefs(&out).unwrap();
        let state = read_state(&prefs).unwrap();
        assert_eq!(state.custom_slicers, vec![entry()]);
        assert_eq!(state.send_slicer.as_deref(), Some("custom"));
        // Reihenfolge, Zahlen und eingebettete JSON-Texte unverändert
        assert_eq!(
            prefs,
            r#"{"agent_cursor":{"follow_camera":false,"speed":1.0},"panel":{"text":"{\"a\":[1,2]}"},"preferences":{"custom_slicers":[{"name":"ORSA","program":"/Applications/ORSA.app"}],"dark":true,"send_formats":{},"send_slicer":"custom","zoom":1.25},"recent":[]}"#
        );
        // nur der Wert von solidcraft.prefs geändert
        assert!(
            out.ends_with("\n    \"egui\": \"(x:1)\",\n    \"window\": \"(fullscreen:false)\",\n}")
        );

        let again = apply(&out, APP, &entry(), Some("custom")).unwrap();
        assert_eq!(again, out);
        // anderer Eintrag mit demselben Programm → kein Duplikat
        let other = json!({"path": "/Applications/ORSA.app/Contents/MacOS/orsa"});
        assert_eq!(apply(&out, APP, &other, None).unwrap(), out);
    }

    #[test]
    fn keeps_existing_entries_and_adds_missing_keys() {
        let prefs = r#"{"preferences":{"custom_slicers":[{"name":"X","program":"/Applications/X.app"}],"dark":true}}"#;
        let text = format!("{{\n    \"solidcraft.prefs\": {},\n}}", ron_string(prefs));
        let out = apply(&text, APP, &entry(), Some("custom")).unwrap();
        let state = read_state(&read_prefs(&out).unwrap().0).unwrap();
        assert_eq!(state.custom_slicers.len(), 2);
        assert_eq!(state.send_slicer.as_deref(), Some("custom"));
        assert!(apply(&text, APP, &json!({"name": "falsch"}), None).is_err());
    }

    #[test]
    fn schema_is_still_unknown() {
        let err = orsa_entry(APP).unwrap_err();
        assert!(matches!(
            err.downcast_ref(),
            Some(IntegrationError::SchemaUnknown(_))
        ));
    }

    #[test]
    fn install_on_fixture_copy() {
        let dir = temp_dir("solidcraft");
        let path = dir.join("app.ron");
        fs::write(&path, fixture()).unwrap();

        let err = install_with(&path, APP, &entry(), None, false, true).unwrap_err();
        assert_eq!(
            err.downcast_ref(),
            Some(&IntegrationError::AppRunning("SolidCraft"))
        );

        let dry = install_with(&path, APP, &entry(), None, true, true).unwrap();
        assert!(dry.changed && dry.backup.is_none());
        assert_eq!(fs::read_to_string(&path).unwrap(), fixture());

        let done = install_with(&path, APP, &entry(), None, false, false).unwrap();
        assert!(done.changed && done.backup.is_some());
        assert!(inspect(&path).unwrap().has_app(APP));
        let again = install_with(&path, APP, &entry(), None, false, false).unwrap();
        assert!(!again.changed);

        files::restore_latest(&path, false).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), fixture());
        fs::remove_dir_all(&dir).unwrap();
    }

    /// Nur lesend: die echte app.ron lässt sich zerlegen und unverändert wieder zusammensetzen.
    #[test]
    fn real_file_roundtrip_if_present() {
        let Some(path) = config_path() else { return };
        let Ok(text) = fs::read_to_string(&path) else {
            return;
        };
        let (prefs, range) = read_prefs(&text).unwrap();
        assert_eq!(&text[range], ron_string(&prefs), "RON-Literal verlustfrei");
        let state = read_state(&prefs).unwrap();
        println!(
            "SolidCraft custom_slicers={:?} send_slicer={:?}",
            state.custom_slicers, state.send_slicer
        );
        assert!(
            top_level_members(&prefs)
                .unwrap()
                .iter()
                .any(|(k, _)| k == SECTION_KEY)
        );
        let out = apply(&text, APP, &entry(), None).unwrap();
        assert!(
            read_state(&read_prefs(&out).unwrap().0)
                .unwrap()
                .has_app(APP)
        );
    }
}
