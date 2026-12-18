//! Fusion 360: ORSA als benutzerdefiniertes Druckprogramm („3D-Druck“ → Druckprogramm →
//! „Benutzerdefiniert“).
//!
//! Fusion merkt sich die letzte Auswahl des 3D-Druck-Befehls in
//! `~/Library/Application Support/Autodesk/Neutron Platform/Options/NMachineSpecificOptions.xml`
//! (UTF-16 LE mit BOM), Gruppe `<UIRemLastSetValueOptionGroup>` → `<DynamicStubs>`:
//!
//! ```xml
//! <ThreeDprintCmdDef-infoPreparationType Value="infoPrintUtilityOption"/>
//! <ThreeDprintCmdDef-infoPrintUtilityOptionsInput Value="infoBambuStudioOption"/>
//! <ThreeDprintCmdDef-infoCustomPrintUtilityFile Value="/Applications/ELEGOO SatelLite.app"/>
//! ```
//!
//! Die Werte der Auswahlliste stammen aus `NaFusionUI10.dylib` / der String-Tabelle
//! `NaFusionUI10.xml` (en-US): `infoBambuStudioOption`, `infoCuraOption`, `infoNetfabbOption`,
//! `infoPreFormOption`, `infoPrusaSlicerOption` und `infoCustomUtilityOption` („Custom“,
//! „Sends the exported 3MF, STL, or OBJ files directly to a custom application“). Fusion kennt
//! genau EIN benutzerdefiniertes Programm – ein vorhandenes wird daher nur nach Rückfrage
//! ersetzt ([`IntegrationError::WouldReplace`]).
//!
//! Der Befehl „Als Netz speichern“ (`FusionSaveAsSTLCommand-…`) hat eigene Schlüssel und wird
//! bewusst nicht verändert.

use std::{
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail};

use crate::{FileChange, IntegrationError, files, process};

pub const KEY_PREPARATION: &str = "ThreeDprintCmdDef-infoPreparationType";
pub const KEY_UTILITY: &str = "ThreeDprintCmdDef-infoPrintUtilityOptionsInput";
pub const KEY_CUSTOM_FILE: &str = "ThreeDprintCmdDef-infoCustomPrintUtilityFile";

pub const PREPARATION_PRINT_UTILITY: &str = "infoPrintUtilityOption";
pub const UTILITY_CUSTOM: &str = "infoCustomUtilityOption";

const GROUP: &str = "UIRemLastSetValueOptionGroup";
const STUBS: &str = "DynamicStubs";

/// Was Fusion gerade eingestellt hat.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FusionState {
    pub preparation: Option<String>,
    /// z. B. `infoBambuStudioOption`, `infoCustomUtilityOption`
    pub utility: Option<String>,
    /// Pfad des benutzerdefinierten Programms, z. B. `/Applications/ELEGOO SatelLite.app`
    pub custom_app: Option<String>,
}

impl FusionState {
    /// Anzeigename des eingetragenen benutzerdefinierten Programms („ELEGOO SatelLite“).
    pub fn custom_app_name(&self) -> Option<String> {
        self.custom_app.as_deref().map(app_display_name)
    }

    /// Ist ORSA (unter `app`) schon vollständig eingestellt?
    pub fn is_set_to(&self, app: &str) -> bool {
        self.preparation.as_deref() == Some(PREPARATION_PRINT_UTILITY)
            && self.utility.as_deref() == Some(UTILITY_CUSTOM)
            && self.custom_app.as_deref().is_some_and(|c| same_app(c, app))
    }
}

pub fn app_display_name(path: &str) -> String {
    let name = path
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or(path);
    name.strip_suffix(".app").unwrap_or(name).to_owned()
}

fn same_app(a: &str, b: &str) -> bool {
    a.trim_end_matches('/') == b.trim_end_matches('/')
}

// ---------------------------------------------------------------------------------------------
// Dateien
// ---------------------------------------------------------------------------------------------

pub fn options_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|home| {
        PathBuf::from(home).join("Library/Application Support/Autodesk/Neutron Platform/Options")
    })
}

/// Zu ändernde Dateien unter `options_dir`: alle `N*MachineSpecificOptions.xml` direkt im
/// Ordner und in den Benutzerordnern `Options/<id>/`, die die 3D-Druck-Einstellungen schon
/// enthalten. Enthält keine sie, ist es die Hauptdatei `NMachineSpecificOptions.xml` (dort
/// legt Fusion sie an; auf Vincents Rechner liegen sie nur dort, die Benutzerkopie
/// `Options/<id>/NUserMachineSpecificOptions.xml` enthält sie nicht).
pub fn config_files(options_dir: &Path) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    let mut scan = |dir: &Path| {
        if let Ok(entries) = fs::read_dir(dir) {
            let mut found: Vec<PathBuf> = entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    let name = p.file_name().map(|n| n.to_string_lossy().into_owned());
                    name.is_some_and(|n| {
                        n.starts_with('N') && n.ends_with("MachineSpecificOptions.xml")
                    })
                })
                .collect();
            found.sort();
            candidates.extend(found);
        }
    };
    scan(options_dir);
    if let Ok(entries) = fs::read_dir(options_dir) {
        let mut dirs: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        dirs.sort();
        dirs.iter().for_each(|d| scan(d));
    }

    let with_settings: Vec<PathBuf> = candidates
        .iter()
        .filter(|p| {
            fs::read(p)
                .ok()
                .and_then(|b| decode(&b).ok())
                .is_some_and(|(text, _)| {
                    text.contains(KEY_CUSTOM_FILE) || text.contains(KEY_UTILITY)
                })
        })
        .cloned()
        .collect();
    if !with_settings.is_empty() {
        return with_settings;
    }
    vec![options_dir.join("NMachineSpecificOptions.xml")]
}

/// Liest den Zustand aller betroffenen Dateien (nur lesend).
pub fn inspect(options_dir: &Path) -> Result<Vec<(PathBuf, FusionState)>> {
    let mut out = Vec::new();
    for path in config_files(options_dir) {
        let bytes = fs::read(&path).map_err(|_| IntegrationError::ConfigMissing(path.clone()))?;
        let (text, _) = decode(&bytes)?;
        out.push((path, read_state(&text)?));
    }
    Ok(out)
}

/// Trägt ORSA ein. Verweigert, solange Fusion läuft, und – ohne `replace_other` – wenn schon
/// ein anderes benutzerdefiniertes Programm eingetragen ist.
pub fn install(
    options_dir: &Path,
    app: &str,
    replace_other: bool,
    dry_run: bool,
) -> Result<Vec<FileChange>> {
    install_with(
        options_dir,
        app,
        replace_other,
        dry_run,
        process::fusion_running(),
    )
}

pub fn install_with(
    options_dir: &Path,
    app: &str,
    replace_other: bool,
    dry_run: bool,
    fusion_running: bool,
) -> Result<Vec<FileChange>> {
    if fusion_running && !dry_run {
        return Err(IntegrationError::AppRunning("Autodesk Fusion").into());
    }
    let mut prepared = Vec::new();
    for path in config_files(options_dir) {
        let old = fs::read(&path).map_err(|_| IntegrationError::ConfigMissing(path.clone()))?;
        let (text, encoding) = decode(&old)?;
        let edit = apply(&text, app)?;
        if let Some(previous) = &edit.previous.custom_app
            && !same_app(previous, app)
            && !replace_other
        {
            return Err(IntegrationError::WouldReplace {
                previous: app_display_name(previous),
            }
            .into());
        }
        prepared.push((path, old, encode(&edit.text, encoding)));
    }
    // erst alles prüfen, dann schreiben
    prepared
        .into_iter()
        .map(|(path, old, new)| files::write_with_backup(&path, &old, &new, dry_run))
        .collect()
}

/// Jüngste Sicherung jeder betroffenen Datei zurückspielen.
pub fn undo(options_dir: &Path, dry_run: bool) -> Result<Vec<FileChange>> {
    if process::fusion_running() && !dry_run {
        return Err(IntegrationError::AppRunning("Autodesk Fusion").into());
    }
    config_files(options_dir)
        .iter()
        .map(|p| files::restore_latest(p, dry_run))
        .collect()
}

// ---------------------------------------------------------------------------------------------
// Kodierung
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encoding {
    Utf16Le,
    Utf16Be,
    Utf8 { bom: bool },
}

pub fn decode(bytes: &[u8]) -> Result<(String, Encoding)> {
    fn utf16(body: &[u8], le: bool) -> Result<String> {
        if !body.len().is_multiple_of(2) {
            bail!("UTF-16-Datei mit ungerader Länge");
        }
        let units = body.as_chunks::<2>().0.iter().map(|&c| match le {
            true => u16::from_le_bytes(c),
            false => u16::from_be_bytes(c),
        });
        char::decode_utf16(units)
            .collect::<Result<String, _>>()
            .context("ungültiges UTF-16")
    }
    match bytes {
        [0xFF, 0xFE, rest @ ..] => Ok((utf16(rest, true)?, Encoding::Utf16Le)),
        [0xFE, 0xFF, rest @ ..] => Ok((utf16(rest, false)?, Encoding::Utf16Be)),
        [0xEF, 0xBB, 0xBF, rest @ ..] => Ok((
            String::from_utf8(rest.to_vec())?,
            Encoding::Utf8 { bom: true },
        )),
        _ => Ok((
            String::from_utf8(bytes.to_vec())?,
            Encoding::Utf8 { bom: false },
        )),
    }
}

pub fn encode(text: &str, encoding: Encoding) -> Vec<u8> {
    match encoding {
        Encoding::Utf16Le => [0xFF, 0xFE]
            .into_iter()
            .chain(text.encode_utf16().flat_map(u16::to_le_bytes))
            .collect(),
        Encoding::Utf16Be => [0xFE, 0xFF]
            .into_iter()
            .chain(text.encode_utf16().flat_map(u16::to_be_bytes))
            .collect(),
        Encoding::Utf8 { bom } => {
            let mut out = if bom {
                vec![0xEF, 0xBB, 0xBF]
            } else {
                Vec::new()
            };
            out.extend_from_slice(text.as_bytes());
            out
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Reine Textumformung
// ---------------------------------------------------------------------------------------------

pub struct Edit {
    pub text: String,
    pub previous: FusionState,
    pub changed: bool,
}

pub fn read_state(text: &str) -> Result<FusionState> {
    let Some(region) = stubs_region(text)? else {
        return Ok(FusionState::default());
    };
    let body = &text[region.clone()];
    let value = |key| find_element(body, key).map(|el| el.value);
    Ok(FusionState {
        preparation: value(KEY_PREPARATION).flatten(),
        utility: value(KEY_UTILITY).flatten(),
        custom_app: value(KEY_CUSTOM_FILE).flatten(),
    })
}

/// Setzt die drei Schlüssel; alles andere bleibt Byte für Byte erhalten.
pub fn apply(text: &str, app: &str) -> Result<Edit> {
    let previous = read_state(text)?;
    let wanted = [
        (KEY_PREPARATION, PREPARATION_PRINT_UTILITY),
        (KEY_UTILITY, UTILITY_CUSTOM),
        (KEY_CUSTOM_FILE, app),
    ];

    let mut text = text.to_owned();
    if stubs_region(&text)?.is_none() {
        ensure_group(&mut text)?;
    }
    for (key, value) in wanted {
        let region = stubs_region(&text)?.context("DynamicStubs fehlt")?;
        let body = &text[region.clone()];
        match find_element(body, key) {
            Some(el) if el.value.as_deref() == Some(value) => {}
            Some(el) => match el.value_range {
                Some(range) => {
                    let (start, end) = (region.start + range.start, region.start + range.end);
                    text.replace_range(start..end, &escape_attr(value));
                }
                None => {
                    let (start, end) = (region.start + el.range.start, region.start + el.range.end);
                    text.replace_range(start..end, &element(key, value));
                }
            },
            None => {
                // vor </DynamicStubs> einfügen, eingerückt wie die Nachbarn
                let at = region.end;
                let insert = format!("\n      {}", element(key, value));
                let insert = if text[..at].ends_with('\n') {
                    insert.trim_start_matches('\n').to_owned()
                } else {
                    insert
                };
                text.insert_str(at, &insert);
            }
        }
    }
    let changed = !previous.is_set_to(app);
    Ok(Edit {
        text,
        previous,
        changed,
    })
}

fn element(key: &str, value: &str) -> String {
    format!("<{key} Value=\"{}\"/>", escape_attr(value))
}

/// Inhalt zwischen `<DynamicStubs>` und `</DynamicStubs>` innerhalb der Gruppe; eine leere
/// `<DynamicStubs/>` wird dabei nicht erkannt (→ `ensure_group` macht sie auf).
fn stubs_region(text: &str) -> Result<Option<std::ops::Range<usize>>> {
    let Some(group_start) = find_tag(text, GROUP, 0) else {
        return Ok(None);
    };
    let group_end = text[group_start..]
        .find(&format!("</{GROUP}>"))
        .map(|i| group_start + i)
        .context("UIRemLastSetValueOptionGroup nicht geschlossen")?;
    let Some(stubs) = find_tag(&text[..group_end], STUBS, group_start) else {
        return Ok(None);
    };
    let open_end = text[stubs..]
        .find('>')
        .map(|i| stubs + i)
        .context("kaputtes XML")?;
    if text[..open_end].ends_with('/') {
        return Ok(None);
    }
    let close = text[open_end..group_end]
        .find(&format!("</{STUBS}>"))
        .map(|i| open_end + i)
        .context("DynamicStubs nicht geschlossen")?;
    Ok(Some(open_end + 1..close))
}

/// Legt Gruppe bzw. `<DynamicStubs>` an, wenn sie fehlen (wie Fusion sie schreibt).
fn ensure_group(text: &mut String) -> Result<()> {
    if let Some(group_start) = find_tag(text, GROUP, 0) {
        let group_end = text[group_start..]
            .find(&format!("</{GROUP}>"))
            .map(|i| group_start + i)
            .context("UIRemLastSetValueOptionGroup nicht geschlossen")?;
        if let Some(stubs) = find_tag(&text[..group_end], STUBS, group_start) {
            // <DynamicStubs/> → <DynamicStubs></DynamicStubs>
            let end = text[stubs..]
                .find("/>")
                .map(|i| stubs + i)
                .context("kaputtes XML")?;
            text.replace_range(end..end + 2, &format!("></{STUBS}>"));
        } else {
            let open_end = text[group_start..]
                .find('>')
                .map(|i| group_start + i)
                .context("kaputtes XML")?;
            text.insert_str(open_end + 1, &format!("\n    <{STUBS}></{STUBS}>"));
        }
        return Ok(());
    }
    let root_end = text
        .rfind("</OptionGroups>")
        .context("kein <OptionGroups>-Wurzelelement")?;
    let group = format!(
        "  <{GROUP} SchemaVersion=\"2\" ToolTip=\"Remember Last Setting\" UserName=\"Remember Last Setting\">\n    <{STUBS}></{STUBS}>\n  </{GROUP}>\n"
    );
    text.insert_str(root_end, &group);
    Ok(())
}

/// Position von `<name` gefolgt von Leerraum, `>` oder `/`.
fn find_tag(text: &str, name: &str, from: usize) -> Option<usize> {
    let needle = format!("<{name}");
    let mut at = from;
    while let Some(i) = text[at..].find(&needle) {
        let pos = at + i;
        let next = text[pos + needle.len()..].chars().next();
        if matches!(next, Some(c) if c.is_whitespace() || c == '>' || c == '/') {
            return Some(pos);
        }
        at = pos + needle.len();
    }
    None
}

struct Element {
    range: std::ops::Range<usize>,
    value: Option<String>,
    /// Bereich des Attributwerts (ohne Anführungszeichen)
    value_range: Option<std::ops::Range<usize>>,
}

fn find_element(body: &str, key: &str) -> Option<Element> {
    let start = find_tag(body, key, 0)?;
    let end = start + body[start..].find('>')? + 1;
    let tag = &body[start..end];
    let mut value = None;
    let mut value_range = None;
    // Attribut Value="…" oder Value='…'
    let mut search = 0;
    while let Some(i) = tag[search..].find("Value") {
        let pos = search + i;
        let before_ok = tag[..pos].ends_with(char::is_whitespace);
        let after = tag[pos + 5..].trim_start();
        if before_ok && after.starts_with('=') {
            let after_eq = after[1..].trim_start();
            let quote = after_eq.chars().next()?;
            if quote == '"' || quote == '\'' {
                // after_eq ist ein Suffix von tag → absolute Position des Anführungszeichens
                let abs_quote = start + (tag.len() - after_eq.len());
                let close = body[abs_quote + 1..end].find(quote)? + abs_quote + 1;
                value = Some(unescape_attr(&body[abs_quote + 1..close]));
                value_range = Some(abs_quote + 1..close);
                break;
            }
        }
        search = pos + 5;
    }
    Some(Element {
        range: start..end,
        value,
        value_range,
    })
}

fn escape_attr(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn unescape_attr(s: &str) -> String {
    s.replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::tests::temp_dir;

    /// Ausschnitt wie auf Vincents Rechner (gekürzt).
    const FIXTURE: &str = r#"<?xml version="1.0" encoding="UTF-16" standalone="no" ?>
<OptionGroups>
  <BootstrapOptionsGroup SchemaVersion="2" ToolTip="x" UserName="Bootstrap">
    <DynamicStubs>
      <ThreeDprintCmdDef-infoCustomPrintUtilityFile Value="nicht diese Gruppe"/>
    </DynamicStubs>
  </BootstrapOptionsGroup>
  <UIRemLastSetValueOptionGroup SchemaVersion="2" ToolTip="Remember Last Setting" UserName="Remember Last Setting">
    <DynamicStubs>
      <ThreeDprintCmdDef-infoRefinementOptionsInput Value="infoHighRefinementOption"/>
      <ThreeDprintCmdDef-infoFileFormatInput Value="info3MFFileFormat"/>
      <ThreeDprintCmdDef-infoPreparationType Value="infoPrintUtilityOption"/>
      <ThreeDprintCmdDef-infoPrintUtilityOptionsInput Value="infoBambuStudioOption"/>
      <FusionSaveAsSTLCommand-infoPrintUtilityOptionsInput Value="infoBambuStudioOption"/>
      <FusionSaveAsSTLCommand-infoPreparationType Value="infoPrintUtilityOption"/>
      <ThreeDprintCmdDef-infoCustomPrintUtilityFile Value="/Applications/ELEGOO SatelLite.app"/></DynamicStubs>
  </UIRemLastSetValueOptionGroup>
  <AutomatedModelingOptionGroup SchemaVersion="2" ToolTip="A" UserName="A"/>
</OptionGroups>
"#;

    #[test]
    fn reads_previous_and_sets_orsa() {
        let state = read_state(FIXTURE).unwrap();
        assert_eq!(state.utility.as_deref(), Some("infoBambuStudioOption"));
        assert_eq!(state.custom_app_name().as_deref(), Some("ELEGOO SatelLite"));

        let edit = apply(FIXTURE, "/Applications/ORSA.app").unwrap();
        assert!(edit.changed);
        assert_eq!(edit.previous, state);
        let after = read_state(&edit.text).unwrap();
        assert!(after.is_set_to("/Applications/ORSA.app"));
        // nur die beiden Werte geändert, alles andere identisch
        let expected = FIXTURE
            .replace(
                "ThreeDprintCmdDef-infoPrintUtilityOptionsInput Value=\"infoBambuStudioOption\"",
                "ThreeDprintCmdDef-infoPrintUtilityOptionsInput Value=\"infoCustomUtilityOption\"",
            )
            .replace(
                "Value=\"/Applications/ELEGOO SatelLite.app\"",
                "Value=\"/Applications/ORSA.app\"",
            );
        assert_eq!(edit.text, expected);
        // „Als Netz speichern“ und die fremde Gruppe unberührt
        assert!(edit.text.contains(
            "FusionSaveAsSTLCommand-infoPrintUtilityOptionsInput Value=\"infoBambuStudioOption\""
        ));
        assert!(edit.text.contains("Value=\"nicht diese Gruppe\""));

        // idempotent
        let again = apply(&edit.text, "/Applications/ORSA.app").unwrap();
        assert!(!again.changed);
        assert_eq!(again.text, edit.text);
    }

    #[test]
    fn inserts_missing_keys_and_group() {
        let without_custom = FIXTURE.replace(
            "\n      <ThreeDprintCmdDef-infoCustomPrintUtilityFile Value=\"/Applications/ELEGOO SatelLite.app\"/>",
            "",
        );
        let edit = apply(&without_custom, "/Applications/ORSA.app").unwrap();
        assert!(edit.previous.custom_app.is_none());
        assert!(
            read_state(&edit.text)
                .unwrap()
                .is_set_to("/Applications/ORSA.app")
        );

        let bare = "<?xml version=\"1.0\"?>\n<OptionGroups>\n</OptionGroups>\n";
        let edit = apply(bare, "/Applications/ORSA.app").unwrap();
        assert!(
            read_state(&edit.text)
                .unwrap()
                .is_set_to("/Applications/ORSA.app")
        );
        assert!(edit.text.ends_with("</OptionGroups>\n"));

        let empty_stubs = "<OptionGroups><UIRemLastSetValueOptionGroup SchemaVersion=\"2\"><DynamicStubs/></UIRemLastSetValueOptionGroup></OptionGroups>";
        let edit = apply(empty_stubs, "/Applications/A & B.app").unwrap();
        let state = read_state(&edit.text).unwrap();
        assert_eq!(state.custom_app.as_deref(), Some("/Applications/A & B.app"));
        assert!(edit.text.contains("A &amp; B.app"));
    }

    #[test]
    fn utf16_roundtrip() {
        let bytes = encode(FIXTURE, Encoding::Utf16Le);
        assert_eq!(&bytes[..2], &[0xFF, 0xFE]);
        let (text, enc) = decode(&bytes).unwrap();
        assert_eq!(enc, Encoding::Utf16Le);
        assert_eq!(text, FIXTURE);
    }

    #[test]
    fn install_on_fixture_copy() {
        let dir = temp_dir("fusion");
        let main = dir.join("NMachineSpecificOptions.xml");
        fs::write(&main, encode(FIXTURE, Encoding::Utf16Le)).unwrap();
        // Benutzerordner ohne 3D-Druck-Einstellungen bleibt unberührt
        fs::create_dir(dir.join("ABC123")).unwrap();
        let user = dir.join("ABC123/NUserMachineSpecificOptions.xml");
        fs::write(
            &user,
            encode("<OptionGroups></OptionGroups>", Encoding::Utf16Le),
        )
        .unwrap();
        assert_eq!(config_files(&dir), vec![main.clone()]);

        let app = "/Applications/ORSA.app";
        let err = install_with(&dir, app, false, false, true).unwrap_err();
        assert_eq!(
            err.downcast_ref(),
            Some(&IntegrationError::AppRunning("Autodesk Fusion"))
        );
        let err = install_with(&dir, app, false, false, false).unwrap_err();
        assert_eq!(
            err.downcast_ref(),
            Some(&IntegrationError::WouldReplace {
                previous: "ELEGOO SatelLite".into()
            })
        );

        let dry = install_with(&dir, app, true, true, false).unwrap();
        assert!(dry[0].changed && dry[0].backup.is_none());
        assert_eq!(decode(&fs::read(&main).unwrap()).unwrap().0, FIXTURE);

        let done = install_with(&dir, app, true, false, false).unwrap();
        assert!(done[0].changed && done[0].backup.is_some());
        let (text, enc) = decode(&fs::read(&main).unwrap()).unwrap();
        assert_eq!(enc, Encoding::Utf16Le);
        assert!(read_state(&text).unwrap().is_set_to(app));

        // idempotent: keine weitere Sicherung; ORSA ersetzt sich selbst ohne Rückfrage
        let again = install_with(&dir, app, false, false, false).unwrap();
        assert!(!again[0].changed && again[0].backup.is_none());
        assert_eq!(files::backups(&main).unwrap().len(), 1);

        let undone = files::restore_latest(&main, false).unwrap();
        assert!(undone.changed);
        assert_eq!(decode(&fs::read(&main).unwrap()).unwrap().0, FIXTURE);
        fs::remove_dir_all(&dir).unwrap();
    }

    /// Nur lesend: die echte Datei lässt sich umformen (geschrieben wird nichts).
    #[test]
    fn real_file_transform_if_present() {
        let Some(dir) = options_dir() else { return };
        let path = dir.join("NMachineSpecificOptions.xml");
        let Ok(bytes) = fs::read(&path) else { return };
        let (text, enc) = decode(&bytes).unwrap();
        assert_eq!(encode(&text, enc), bytes, "Kodierung verlustfrei");
        let edit = apply(&text, "/Applications/ORSA.app").unwrap();
        println!("Fusion vorher: {:?}", edit.previous);
        assert!(
            read_state(&edit.text)
                .unwrap()
                .is_set_to("/Applications/ORSA.app")
        );
        // höchstens drei Zeilen dürfen sich unterscheiden
        let diff = text
            .lines()
            .zip(edit.text.lines())
            .filter(|(a, b)| a != b)
            .count();
        assert!(diff <= 3, "{diff} Zeilen geändert");
    }
}
