//! ORSA: offizielle Elegoo-Harztabelle („Resin Setting Sheet“), in die App kompiliert.
//!
//! `assets/resins/elegoo_official.toml` entsteht mit `scripts/import_elegoo_resin_sheet.py` aus der
//! Tabelle von Elegoo (Quelle und Stand stehen in der Datei). Für den gewählten Elegoo-Drucker
//! bietet ORSA ihre Zeilen als schreibgeschützte Harzprofile an – ohne Import, auch offline.
//!
//! Kennung: `elegoo-official/<drucker>/<harz-farbe>` (z. B.
//! `elegoo-official/saturn-4-ultra-16k/standard-1-0-grey`). Eigene Profile (`resins/*.toml`) heißen
//! nie so (ihre Kennung ist ein Dateiname ohne `/`).
//!
//! Werte: Belichtung und Bodenbelichtung = Mitte der Spanne, Schichthöhe aus der Tabelle, Hub aus
//! der Tabelle (zweistufig: Summe der Wege, langsamste Geschwindigkeit – ORSA kennt eine Stufe);
//! fehlt der Hub („/“, Kippwanne), gelten die Platzhalter-Werte, ebenso für Dichte, Boden- und
//! Übergangsschichten und PWM (stehen nicht in der Tabelle). `rest_after_retract_s` wird zur
//! Wartezeit vor der Belichtung.

use std::{collections::HashMap, sync::OnceLock};

use serde::Deserialize;

use super::resins::{self, Resin};

/// Präfix der Kennungen eingebauter Elegoo-Profile.
pub const PREFIX: &str = "elegoo-official/";

const DATA: &str = include_str!("../../../assets/resins/elegoo_official.toml");

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Sheet {
    source_url: String,
    source_date: String,
    #[allow(dead_code)]
    attribution: String,
    #[allow(dead_code)]
    sheet_note: String,
    #[serde(default)]
    machine: Vec<Machine>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Machine {
    sheet_name: String,
    #[serde(default)]
    #[allow(dead_code)]
    variant: Option<String>,
    printers: Vec<String>,
    resins: Vec<Row>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Row {
    #[serde(rename = "type")]
    resin_type: String,
    name: String,
    color: String,
    bottom_exposure_s: [f32; 2],
    exposure_s: [f32; 2],
    layer_height_mm: f32,
    #[serde(default)]
    lift_mm: Option<Vec<f32>>,
    #[serde(default)]
    lift_speed_mm_min: Option<Vec<f32>>,
    #[serde(default)]
    retract_speed_mm_min: Option<Vec<f32>>,
    #[serde(default)]
    rest_after_retract_s: Option<f32>,
}

/// Eintrag im Verzeichnis: Kennung → Drucker, Maschine und Zeile.
struct Entry {
    id: String,
    printer: &'static str,
    machine: usize,
    row: usize,
}

struct Index {
    entries: Vec<Entry>,
    by_id: HashMap<String, usize>,
}

fn sheet() -> &'static Sheet {
    static SHEET: OnceLock<Sheet> = OnceLock::new();
    SHEET.get_or_init(|| {
        toml::from_str(DATA).unwrap_or_else(|err| {
            tracing::warn!("Elegoo resin table invalid: {err}");
            Sheet {
                source_url: String::new(),
                source_date: String::new(),
                attribution: String::new(),
                sheet_note: String::new(),
                machine: Vec::new(),
            }
        })
    })
}

fn index() -> &'static Index {
    static INDEX: OnceLock<Index> = OnceLock::new();
    INDEX.get_or_init(|| {
        let mut entries = Vec::new();
        let mut by_id = HashMap::new();
        for (m, machine) in sheet().machine.iter().enumerate() {
            for printer in &machine.printers {
                for (r, row) in machine.resins.iter().enumerate() {
                    let id = make_id(printer, row);
                    if by_id.contains_key(&id) {
                        continue; // doppelt (sollte das Skript verhindern)
                    }
                    by_id.insert(id.clone(), entries.len());
                    entries.push(Entry {
                        id,
                        printer: printer.as_str(),
                        machine: m,
                        row: r,
                    });
                }
            }
        }
        Index { entries, by_id }
    })
}

fn make_id(printer: &str, row: &Row) -> String {
    format!(
        "{PREFIX}{}/{}",
        resins::slug(printer),
        resins::slug(&format!("{} {}", row.name, row.color))
    )
}

/// Gehört die Kennung zu einem eingebauten Elegoo-Profil?
pub fn is_official(id: &str) -> bool {
    id.starts_with(PREFIX)
}

/// Adresse der Tabelle bei Elegoo.
pub fn source_url() -> &'static str {
    &sheet().source_url
}

/// Stand der Tabelle (`JJJJ-MM-TT`).
pub fn source_date() -> &'static str {
    &sheet().source_date
}

/// Stand der Tabelle nach Oberflächensprache („15.10.2026“ bzw. „2026-10-15“).
pub fn source_date_display() -> String {
    let date = source_date();
    let parts: Vec<&str> = date.split('-').collect();
    match (crate::i18n::language(), parts.as_slice()) {
        (crate::i18n::Language::German, [y, m, d]) => format!("{d}.{m}.{y}"),
        _ => date.to_owned(),
    }
}

/// Herkunftszeile („Offizielle Elegoo-Empfehlung (Resin Setting Sheet, Stand 15.10.2026)“).
pub fn attribution() -> String {
    tr!("Official Elegoo recommendation (Resin Setting Sheet, as of {date})")
        .replace("{date}", &source_date_display())
}

/// Spannen der Tabelle zu einem eingebauten Profil.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ranges {
    pub exposure_s: [f32; 2],
    pub bottom_exposure_s: [f32; 2],
}

/// Spannen zu einer Kennung (`None`: kein eingebautes Profil).
pub fn ranges(id: &str) -> Option<Ranges> {
    let (_, row) = lookup(id)?;
    Some(Ranges {
        exposure_s: row.exposure_s,
        bottom_exposure_s: row.bottom_exposure_s,
    })
}

fn lookup(id: &str) -> Option<(&'static Entry, &'static Row)> {
    let index = index();
    let entry = &index.entries[*index.by_id.get(id)?];
    Some((entry, &sheet().machine[entry.machine].resins[entry.row]))
}

/// Drucker (Vorlagenname ohne Marke) eines eingebauten Profils.
pub fn printer_of(id: &str) -> Option<&'static str> {
    lookup(id).map(|(e, _)| e.printer)
}

/// Eingebautes Profil zu einer Kennung – unabhängig vom gewählten Drucker, damit eine gespeicherte
/// Auswahl gültig bleibt.
pub fn get(id: &str) -> Option<Resin> {
    let (entry, row) = lookup(id)?;
    Some(to_resin(entry, row))
}

/// Alle eingebauten Profile eines Elegoo-Druckers (Vorlagenname ohne Marke, z. B.
/// „Saturn 4 Ultra 16K“), sortiert nach Namen.
pub fn for_printer(printer: &str) -> Vec<(String, Resin)> {
    let mut out: Vec<(String, Resin)> = index()
        .entries
        .iter()
        .filter(|e| e.printer == printer)
        .map(|e| {
            (
                e.id.clone(),
                to_resin(e, &sheet().machine[e.machine].resins[e.row]),
            )
        })
        .collect();
    out.sort_by(|a, b| a.1.name.to_lowercase().cmp(&b.1.name.to_lowercase()));
    out
}

/// Elegoo-Drucker, für die die Tabelle Werte hat (Vorlagennamen ohne Marke).
#[cfg(test)]
fn printers() -> Vec<&'static str> {
    let mut out: Vec<&'static str> = sheet()
        .machine
        .iter()
        .flat_map(|m| m.printers.iter().map(String::as_str))
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// Anzeigename ohne den Zusatz „(Elegoo-Tabelle)“ – Vorschlag für eine eigene Kopie.
pub fn plain_name(id: &str) -> Option<String> {
    let (_, row) = lookup(id)?;
    Some(format!("Elegoo {} {}", row.name, row.color))
}

fn mid(r: [f32; 2]) -> f32 {
    ((r[0] + r[1]) / 2.0 * 1000.0).round() / 1000.0
}

/// Zahlen für Texte („2,3“ bzw. „2.3“; ganze Zahlen ohne Nachkommastellen).
pub fn num(v: f32) -> String {
    crate::i18n::format_number(v as f64, 0..=3)
}

/// Spanne als Text („2,3–2,8 s“, „60 s“).
pub fn range_text(r: [f32; 2]) -> String {
    if r[0] == r[1] {
        format!("{} s", num(r[0]))
    } else {
        format!("{}–{} s", num(r[0]), num(r[1]))
    }
}

fn stages_text(v: &[f32]) -> String {
    v.iter().map(|x| num(*x)).collect::<Vec<_>>().join("+")
}

fn to_resin(entry: &Entry, row: &Row) -> Resin {
    let base: Resin = toml::from_str(resins::PLACEHOLDER).expect("placeholder resin");
    let machine = &sheet().machine[entry.machine];
    // Hub: Summe der Stufen, langsamste Geschwindigkeit (ORSA kennt eine Stufe)
    let lift = match (
        &row.lift_mm,
        &row.lift_speed_mm_min,
        &row.retract_speed_mm_min,
    ) {
        (Some(d), Some(up), Some(down)) => {
            let distance: f32 = d.iter().sum();
            let slowest = |v: &[f32]| {
                v.iter()
                    .copied()
                    .filter(|x| *x > 0.0)
                    .fold(f32::INFINITY, f32::min)
            };
            let (up_s, down_s) = (slowest(up), slowest(down));
            (distance > 0.0 && up_s.is_finite() && down_s.is_finite())
                .then_some((distance, up_s, down_s, d, up, down))
        }
        _ => None,
    };
    let mut source = format!(
        "{} – {}. Elegoo {} · {} · {}. {}",
        attribution(),
        source_url(),
        machine.sheet_name,
        row.resin_type,
        row.color,
        tr!("Exposure {exposure}, bottom exposure {bottom} – ORSA uses the middle of each range.")
            .replace("{exposure}", &range_text(row.exposure_s))
            .replace("{bottom}", &range_text(row.bottom_exposure_s)),
    );
    let (lift_distance, lift_speed, retract_speed) = match lift {
        Some((distance, up_s, down_s, d, up, down)) => {
            if d.len() > 1 {
                source.push(' ');
                source.push_str(
                    &tr!("Two-stage lift {lift} mm at {up} mm/min, retract {down} mm/min – ORSA uses one stage: total distance, slowest speed.")
                        .replace("{lift}", &stages_text(d))
                        .replace("{up}", &stages_text(up))
                        .replace("{down}", &stages_text(down)),
                );
            }
            (distance, up_s, down_s)
        }
        None => {
            source.push(' ');
            source.push_str(tr!("No lift values in the table (tilt vat, the printer controls the movement) – lift from the placeholder profile."));
            (
                base.lift_distance_mm,
                base.lift_speed_mm_min,
                base.retract_speed_mm_min,
            )
        }
    };
    source.push(' ');
    source.push_str(tr!("Density, bottom and transition layers from the placeholder profile (not in the table). Check with your own exposure test."));
    Resin {
        name: format!(
            "Elegoo {} {} ({})",
            row.name,
            row.color,
            tr!("Elegoo table")
        ),
        source,
        calibrated: false,
        layer_height_mm: row.layer_height_mm,
        exposure_s: mid(row.exposure_s),
        bottom_exposure_s: mid(row.bottom_exposure_s),
        exposure_delay_s: row.rest_after_retract_s.unwrap_or(base.exposure_delay_s),
        lift_distance_mm: lift_distance,
        lift_speed_mm_min: lift_speed,
        retract_speed_mm_min: retract_speed,
        bottom_lift_distance_mm: lift_distance,
        bottom_lift_speed_mm_min: lift_speed,
        bottom_retract_speed_mm_min: retract_speed,
        ..base
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_parses_and_maps_to_presets() {
        let sheet = sheet();
        assert!(sheet.source_url.starts_with("https://www.elegoo.com/"));
        assert_eq!(sheet.source_date.len(), 10);
        let rows: usize = sheet.machine.iter().map(|m| m.resins.len()).sum();
        assert!(rows > 2000, "{rows}");
        // jede Zuordnung zeigt auf eine Elegoo-Vorlage aus printers.toml
        let presets = asset_data::DEFAULT_PRINTERS
            .iter()
            .find(|(brand, _)| *brand == "Elegoo")
            .unwrap()
            .1;
        for p in printers() {
            assert!(presets.iter().any(|x| x.name == p), "{p}");
        }
        assert!(printers().contains(&"Saturn 4 Ultra 16K"));
        // Kennungen sind eindeutig und ohne Leerzeichen
        let index = index();
        assert_eq!(index.entries.len(), index.by_id.len());
        assert!(
            index
                .entries
                .iter()
                .all(|e| is_official(&e.id) && !e.id.contains(' '))
        );
    }

    #[test]
    fn values_from_the_table() {
        let all = for_printer("Saturn 4 Ultra 16K");
        assert!(all.len() > 100);
        let (id, r) = all
            .iter()
            .find(|(id, _)| id.ends_with("/standard-1-0-grey"))
            .unwrap();
        assert_eq!(id, "elegoo-official/saturn-4-ultra-16k/standard-1-0-grey");
        assert!(!r.calibrated);
        assert!(r.source.contains(source_url()), "{}", r.source);
        let ranges = ranges(id).unwrap();
        assert!(ranges.exposure_s[0] <= r.exposure_s && r.exposure_s <= ranges.exposure_s[1]);
        assert_eq!(
            r.exposure_s,
            (ranges.exposure_s[0] + ranges.exposure_s[1]) / 2.0
        );
        assert_eq!(
            r.bottom_exposure_s,
            (ranges.bottom_exposure_s[0] + ranges.bottom_exposure_s[1]) / 2.0
        );
        // Kippwanne: Hub aus dem Platzhalter, Dichte ebenso
        let placeholder: Resin = toml::from_str(resins::PLACEHOLDER).unwrap();
        assert_eq!(r.lift_distance_mm, placeholder.lift_distance_mm);
        assert_eq!(r.density_g_ml, placeholder.density_g_ml);
        assert_eq!(get(id).as_ref(), Some(r));
        assert_eq!(printer_of(id), Some("Saturn 4 Ultra 16K"));

        // zweistufiger Hub (Jupiter: 3+4 mm, 65+180 mm/min, 180+65 mm/min)
        let (_, j) = for_printer("Jupiter")
            .into_iter()
            .find(|(id, _)| id.ends_with("/standard-1-0-grey"))
            .unwrap();
        assert_eq!(j.lift_distance_mm, 7.0);
        assert_eq!(j.lift_speed_mm_min, 65.0);
        assert_eq!(j.retract_speed_mm_min, 65.0);
        assert_eq!(j.exposure_delay_s, 0.5);
        assert!(get("elegoo-official/nope/nope").is_none());
        assert!(for_printer("Mars C").is_empty());
    }
}
