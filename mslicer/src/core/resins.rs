//! mslicer-ai: Harzprofile als TOML-Dateien im mslicer-Konfigurationsordner (`resins/*.toml`).
//!
//! Ein Harzprofil enthält Belichtung, Schichten, Hubbewegung, Dichte und Preis sowie Herkunft und
//! Kalibrierstatus. Dasselbe Format liest der mslicer-ai MCP-Server – App und Claude verwenden damit
//! dieselben Werte. Die aktuelle Auswahl (Drucker + Harz) schreibt die App nach
//! `mslicer-ai/current.toml`; ohne ausdrückliche Angabe sliced Claude genau damit.

use std::{
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context as _, Result};
use common::{
    slice::{ExposureConfig, Height, SliceConfig},
    units::{Milimeter, Milimeters, MilimetersPerMinute, Minute, Second, Seconds},
};
use serde::{Deserialize, Serialize};

use crate::core::{config::sliced::SlicedConfig, official_resins};

pub const PLACEHOLDER: &str = include_str!("resin_placeholder.toml");

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Resin {
    pub name: String,
    /// Herkunft der Werte (Pflicht).
    pub source: String,
    #[serde(default)]
    pub calibrated: bool,
    pub density_g_ml: f32,
    #[serde(default)]
    pub price_per_l: f32,
    pub layer_height_mm: f32,
    pub bottom_layers: u32,
    pub transition_layers: u32,
    pub exposure_s: f32,
    pub bottom_exposure_s: f32,
    pub exposure_delay_s: f32,
    pub pwm_percent: f32,
    pub lift_distance_mm: f32,
    pub lift_speed_mm_min: f32,
    pub retract_speed_mm_min: f32,
    pub bottom_lift_distance_mm: f32,
    pub bottom_lift_speed_mm_min: f32,
    pub bottom_retract_speed_mm_min: f32,
}

/// Was die App über die aktuelle Auswahl nach außen meldet (für den MCP-Server).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Current {
    pub printer_name: String,
    pub resolution_px: [u32; 2],
    pub build_volume_mm: [f32; 3],
    /// Dateiname ohne Endung in `resins/`.
    pub resin: Option<String>,
    /// true, wenn die Projektwerte vom Harzprofil abweichen.
    pub modified: bool,
    /// ORSA: Drucker bewusst gewählt bzw. bestätigt? Sonst vor dem Slicen per Auswahlblock fragen.
    #[serde(default)]
    pub printer_confirmed: bool,
    /// ORSA: Format, das der Drucker annimmt – Schlüssel wie in printers.toml (`goo`, `ctb` = v5,
    /// `ctb-legacy` = v4, `nanodlp`); unbekannt: `goo` (Standard beim Speichern)
    #[serde(default)]
    pub output_format: Option<String>,
    /// ORSA: Oberflächensprache (`de` bzw. `en`) – in dieser Sprache schreibt der MCP-Server
    /// Karten, Statuszeilen und Risikotexte. Fehlt sie (ältere ORSA), gilt Deutsch.
    #[serde(default)]
    pub ui_language: Option<String>,
    /// ORSA: `per_layer_settings` im .goo-Kopf für den gewählten Drucker (`goo_per_layer` in
    /// printers.toml); `None` bzw. fehlend: `true` (mslicer-Standard).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goo_per_layer_settings: Option<bool>,
    /// ORSA: Druckername im .goo-Kopf („ELEGOO Saturn 4 Ultra 16K“); `None`: mslicer-Standard.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goo_printer_name: Option<String>,
}

pub fn resin_dir(config_dir: &Path) -> PathBuf {
    config_dir.join("resins")
}

pub fn current_file(config_dir: &Path) -> PathBuf {
    config_dir.join("mslicer-ai").join("current.toml")
}

/// Alle Harzprofile (Dateiname ohne Endung, Profil), alphabetisch. Legt beim ersten Mal das
/// Platzhalter-Profil an.
pub fn load_all(config_dir: &Path) -> Vec<(String, Resin)> {
    let dir = resin_dir(config_dir);
    if !dir.exists() {
        let _ = fs::create_dir_all(&dir);
        let _ = fs::write(dir.join("platzhalter.toml"), PLACEHOLDER);
    }
    let mut out: Vec<(String, Resin)> = fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "toml"))
        .filter_map(|e| {
            let stem = e.path().file_stem()?.to_string_lossy().into_owned();
            let text = fs::read_to_string(e.path()).ok()?;
            match toml::from_str::<Resin>(&text) {
                Ok(r) => Some((stem, r)),
                Err(err) => {
                    tracing::warn!("Resin profile {} invalid: {err}", e.path().display());
                    None
                }
            }
        })
        .collect();
    out.sort_by(|a, b| a.1.name.to_lowercase().cmp(&b.1.name.to_lowercase()));
    out
}

pub fn save(config_dir: &Path, stem: &str, resin: &Resin) -> Result<()> {
    let dir = resin_dir(config_dir);
    fs::create_dir_all(&dir)?;
    let text = toml::to_string_pretty(resin)?;
    write_atomic(&dir.join(format!("{stem}.toml")), &text).context("Saving resin profile")
}

/// ORSA: eigene Profile und die eingebauten der Elegoo-Tabelle für den gewählten Drucker
/// (`printer`: Elegoo-Vorlagenname ohne Marke, z. B. „Saturn 4 Ultra 16K“). Eine gewählte
/// eingebaute Kennung eines anderen Druckers kommt hinzu, damit die Auswahl auffindbar bleibt.
/// Reihenfolge: eigene Profile, dann die eingebauten (jeweils alphabetisch).
pub fn load_with_official(config_dir: &Path, printer: Option<&str>, selected: Option<&str>) -> Vec<(String, Resin)> {
    let mut out = load_all(config_dir);
    if let Some(printer) = printer {
        out.extend(official_resins::for_printer(printer));
    }
    if let Some(id) = selected.filter(|id| official_resins::is_official(id))
        && !out.iter().any(|(k, _)| k == id)
        && let Some(resin) = official_resins::get(id)
    {
        out.push((id.to_owned(), resin));
    }
    out
}

/// ORSA: Elegoo-Vorlage des gewählten Druckers (Name ohne Marke) – nur dafür gibt es eingebaute
/// Profile.
pub fn official_printer(selected: crate::core::selected::SelectedPrinter) -> Option<&'static str> {
    match selected {
        crate::core::selected::SelectedPrinter::Preset(brand, model) => {
            let (name, presets) = asset_data::DEFAULT_PRINTERS.get(brand)?;
            (*name == "Elegoo").then(|| presets.get(model).map(|p| p.name)).flatten()
        }
        _ => None,
    }
}

/// ORSA: Kopie eines gewählten eingebauten Profils unter `resins/elegoo-official/…/*.toml` für den
/// MCP-Server (er liest das gewählte Profil als `resins/<kennung>.toml`). `load_all` liest nur die
/// oberste Ebene von `resins/`, die Kopie erscheint also nicht als eigenes Profil.
pub fn mirror_official(config_dir: &Path, id: &str) -> Result<()> {
    let resin = official_resins::get(id).context("unknown built-in resin profile")?;
    let path = resin_dir(config_dir).join(format!("{id}.toml"));
    let text = format!(
        "# Generated by ORSA from the built-in Elegoo resin table (read-only copy for the MCP server).\n\
         # Changes are overwritten; save your own profile in ORSA instead.\n{}",
        toml::to_string_pretty(&resin)?
    );
    if fs::read_to_string(&path).is_ok_and(|old| old == text) {
        return Ok(());
    }
    fs::create_dir_all(path.parent().context("resin path")?)?;
    write_atomic(&path, &text)
}

/// Schreibt erst eine temporäre Datei im selben Ordner und benennt sie dann um.
fn write_atomic(path: &Path, text: &str) -> Result<()> {
    use std::io::Write as _;
    let dir = path.parent().context("no parent directory")?;
    let name = path.file_name().context("no file name")?.to_string_lossy();
    let tmp = dir.join(format!(".{name}.tmp-{}", std::process::id()));
    let result = (|| {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result.with_context(|| format!("writing {}", path.display()))
}

/// Stamm des Platzhalter-Profils (eingebaut, legt ORSA beim ersten Start an).
pub const PLACEHOLDER_STEM: &str = "platzhalter";

/// ORSA: Ist `resin` unter `stem` das mitgelieferte Platzhalter-Profil mit unverändertem Namen?
/// Die Oberfläche zeigt es dann als „Standardwerte (unkalibriert)“; Datei, Kennung und
/// gespeicherter Name bleiben, ein umbenanntes Profil behält seinen Namen.
pub fn is_shipped_placeholder(stem: &str, resin: &Resin) -> bool {
    static NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    stem == PLACEHOLDER_STEM
        && resin.name == *NAME.get_or_init(|| toml::from_str::<Resin>(PLACEHOLDER).map(|r| r.name).unwrap_or_default())
}

/// ORSA: Name für Oberfläche und Assistent – das mitgelieferte Platzhalter-Profil heißt
/// „Standardwerte (unkalibriert)“ (in der Oberflächensprache), alle anderen wie gespeichert.
pub fn display_name<'a>(stem: &str, resin: &'a Resin) -> &'a str {
    if is_shipped_placeholder(stem, resin) { tr!("Default values (uncalibrated)") } else { &resin.name }
}

/// Ergebnis von [`save_user_profile`].
#[derive(Clone, Debug, PartialEq)]
pub struct Saved {
    pub id: String,
    /// `false`: ein vorhandenes Profil wurde (mit Sicherung) überschrieben
    pub created: bool,
    pub path: PathBuf,
    /// Sicherung des überschriebenen Profils
    pub backup: Option<PathBuf>,
    /// Felder, die gefehlt haben und aus dem Platzhalter-Profil kommen
    pub defaulted: Vec<String>,
    pub resin: Resin,
}

/// ORSA (Live-Kanal `save_resin`): schreibt ein eigenes Harzprofil nach `resins/<id>.toml`.
/// `resin` ist ein JSON-Objekt mit den Feldern von [`Resin`] (`name` und `source` Pflicht;
/// fehlende Werte kommen aus dem Platzhalter-Profil und stehen in `defaulted`). Ohne `id` gilt
/// [`slug`] des Namens. Eingebaute Kennungen (Elegoo-Tabelle, Platzhalter) sind gesperrt; ein
/// vorhandenes Profil wird nur mit `overwrite` ersetzt, vorher als `<id>.toml.bak-<zeit>`
/// gesichert. Geschrieben wird atomar (temporäre Datei, Umbenennen).
pub fn save_user_profile(
    config_dir: &Path,
    resin: &serde_json::Value,
    id: Option<&str>,
    overwrite: bool,
) -> std::result::Result<Saved, String> {
    let (resin, defaulted) = resin_from_json(resin)?;
    validate(&resin)?;
    let id = match id.map(str::trim) {
        Some(id) => {
            check_id(id)?;
            id.to_owned()
        }
        None => {
            let id = slug(&resin.name);
            check_id(&id)?;
            id
        }
    };
    let dir = resin_dir(config_dir);
    fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let path = dir.join(format!("{id}.toml"));
    let exists = path.exists();
    let mut backup = None;
    if exists {
        if !overwrite {
            return Err(format!(
                "resin profile '{id}' already exists ({}); pass \"overwrite\": true to replace it (a backup is kept)",
                path.display()
            ));
        }
        let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
        let mut bak = dir.join(format!("{id}.toml.bak-{stamp}"));
        let mut n = 1;
        while bak.exists() {
            bak = dir.join(format!("{id}.toml.bak-{stamp}-{n}"));
            n += 1;
        }
        fs::copy(&path, &bak).map_err(|e| format!("cannot back up {}: {e}", path.display()))?;
        backup = Some(bak);
    }
    let text = toml::to_string_pretty(&resin).map_err(|e| e.to_string())?;
    write_atomic(&path, &text).map_err(|e| format!("{e:#}"))?;
    Ok(Saved { id, created: !exists, path, backup, defaulted, resin })
}

/// Kennung eines eigenen Profils: Kleinbuchstaben, Ziffern, Bindestriche (wie [`slug`]); keine
/// eingebaute.
pub fn check_id(id: &str) -> std::result::Result<(), String> {
    if official_resins::is_official(id) {
        return Err(format!("'{id}' is a built-in profile from the Elegoo table (read-only); save it under an own id"));
    }
    if id == PLACEHOLDER_STEM {
        return Err(format!("'{id}' is the built-in placeholder profile (read-only); save it under an own id"));
    }
    let valid = !id.is_empty()
        && id.len() <= 100
        && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && !id.starts_with('-')
        && !id.ends_with('-')
        && !id.contains("--");
    if !valid {
        return Err(format!("invalid id '{id}': use lowercase letters, digits and single hyphens (e.g. 'elegoo-grey-8k')"));
    }
    Ok(())
}

/// JSON-Objekt → Profil; fehlende Felder aus dem Platzhalter (Liste zurück), unbekannte sind ein
/// Fehler.
fn resin_from_json(value: &serde_json::Value) -> std::result::Result<(Resin, Vec<String>), String> {
    let given = value.as_object().ok_or("\"resin\" must be an object with the resin profile fields")?;
    let base: Resin = toml::from_str(PLACEHOLDER).map_err(|e| e.to_string())?;
    let serde_json::Value::Object(mut merged) = serde_json::to_value(&base).map_err(|e| e.to_string())? else {
        return Err("internal: placeholder is not an object".into());
    };
    for key in ["name", "source"] {
        if !given.get(key).and_then(|v| v.as_str()).is_some_and(|s| !s.trim().is_empty()) {
            return Err(format!("\"resin.{key}\" is required (non-empty text)"));
        }
    }
    let unknown: Vec<&str> = given.keys().map(String::as_str).filter(|k| !merged.contains_key(*k)).collect();
    if !unknown.is_empty() {
        let known: Vec<&str> = merged.keys().map(String::as_str).collect();
        return Err(format!("unknown resin field(s): {} – known: {}", unknown.join(", "), known.join(", ")));
    }
    let defaulted: Vec<String> = merged.keys().filter(|k| !given.contains_key(*k)).cloned().collect();
    for (k, v) in given {
        merged.insert(k.clone(), v.clone());
    }
    let mut resin: Resin = serde_json::from_value(serde_json::Value::Object(merged)).map_err(|e| format!("invalid resin profile: {e}"))?;
    resin.name = resin.name.trim().to_owned();
    resin.source = resin.source.trim().to_owned();
    Ok((resin, defaulted))
}

/// Plausible Werte (sonst Fehlertext mit allen Verstößen).
pub fn validate(r: &Resin) -> std::result::Result<(), String> {
    let mut errors = Vec::new();
    if r.name.chars().count() > 120 || r.name.chars().any(char::is_control) {
        errors.push("name: at most 120 characters, no control characters".to_owned());
    }
    if r.source.chars().count() > 2000 {
        errors.push("source: at most 2000 characters".to_owned());
    }
    let checks: [(&str, f32, f32, f32); 15] = [
        ("exposure_s", r.exposure_s, 0.1, 60.0),
        ("bottom_exposure_s", r.bottom_exposure_s, 1.0, 300.0),
        ("layer_height_mm", r.layer_height_mm, 0.01, 0.3),
        ("density_g_ml", r.density_g_ml, 0.5, 3.0),
        ("price_per_l", r.price_per_l, 0.0, 10000.0),
        ("exposure_delay_s", r.exposure_delay_s, 0.0, 60.0),
        ("pwm_percent", r.pwm_percent, 1.0, 100.0),
        ("lift_distance_mm", r.lift_distance_mm, 0.0, 50.0),
        ("lift_speed_mm_min", r.lift_speed_mm_min, 1.0, 2000.0),
        ("retract_speed_mm_min", r.retract_speed_mm_min, 1.0, 2000.0),
        ("bottom_lift_distance_mm", r.bottom_lift_distance_mm, 0.0, 50.0),
        ("bottom_lift_speed_mm_min", r.bottom_lift_speed_mm_min, 1.0, 2000.0),
        ("bottom_retract_speed_mm_min", r.bottom_retract_speed_mm_min, 1.0, 2000.0),
        ("bottom_layers", r.bottom_layers as f32, 1.0, 100.0),
        ("transition_layers", r.transition_layers as f32, 0.0, 100.0),
    ];
    for (key, v, lo, hi) in checks {
        if !v.is_finite() || v < lo || v > hi {
            errors.push(format!("{key} = {v} is outside {lo}–{hi}"));
        }
    }
    if errors.is_empty() { Ok(()) } else { Err(format!("implausible resin values: {}", errors.join("; "))) }
}

pub fn write_current(config_dir: &Path, current: &Current) -> Result<()> {
    let path = current_file(config_dir);
    fs::create_dir_all(path.parent().unwrap())?;
    fs::write(path, toml::to_string_pretty(current)?)?;
    Ok(())
}

/// Dateiname aus einem Anzeigenamen („Elegoo Grau 8K“ → „elegoo-grau-8k“).
pub fn slug(name: &str) -> String {
    let mut s = String::new();
    for c in name.to_lowercase().chars() {
        let c = match c {
            'ä' => "ae".to_owned(),
            'ö' => "oe".to_owned(),
            'ü' => "ue".to_owned(),
            'ß' => "ss".to_owned(),
            c if c.is_ascii_alphanumeric() => c.to_string(),
            _ => "-".to_owned(),
        };
        s.push_str(&c);
    }
    let s = s.split('-').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-");
    if s.is_empty() { "harz".into() } else { s }
}

fn exposure(t: f32, delay: f32, pwm: f32, lift: f32, lift_speed: f32, retract: f32) -> ExposureConfig {
    ExposureConfig {
        exposure_time: Seconds::new(t),
        exposure_delay: Seconds::new(delay),
        pwm: (pwm.clamp(0.0, 100.0) * 2.55).round() as u8,
        lift_distance: Milimeters::new(lift),
        lift_speed: MilimetersPerMinute::new(lift_speed).convert(),
        retract_speed: MilimetersPerMinute::new(retract).convert(),
    }
}

fn r3(x: f32) -> f32 {
    (x * 1000.0).round() / 1000.0
}

impl Resin {
    /// Überträgt die Harzwerte auf Projekt (Belichtung, Schichten) und App (Dichte, Preis).
    pub fn apply(&self, cfg: &mut SliceConfig, sliced: &mut SlicedConfig) {
        cfg.slice_height = Milimeters::new(self.layer_height_mm);
        cfg.first_layers = Height::Layers(self.bottom_layers);
        cfg.transition_layers = Height::Layers(self.transition_layers);
        cfg.exposure_config = exposure(
            self.exposure_s,
            self.exposure_delay_s,
            self.pwm_percent,
            self.lift_distance_mm,
            self.lift_speed_mm_min,
            self.retract_speed_mm_min,
        );
        cfg.first_exposure_config = exposure(
            self.bottom_exposure_s,
            self.exposure_delay_s,
            self.pwm_percent,
            self.bottom_lift_distance_mm,
            self.bottom_lift_speed_mm_min,
            self.bottom_retract_speed_mm_min,
        );
        sliced.resin_density = self.density_g_ml;
        sliced.resin_cost = self.price_per_l;
    }

    /// Profil aus den aktuellen Projektwerten (Name/Herkunft/Kalibrierstatus von `base`).
    pub fn from_current(base: &Resin, cfg: &SliceConfig, sliced: &SlicedConfig) -> Resin {
        let h = cfg.slice_height;
        let e = &cfg.exposure_config;
        let b = &cfg.first_exposure_config;
        let mm_min = |v: &common::units::CentimetersPerSecond| r3(v.get::<Milimeter, Minute>());
        Resin {
            name: base.name.clone(),
            source: base.source.clone(),
            calibrated: base.calibrated,
            density_g_ml: r3(sliced.resin_density),
            price_per_l: r3(sliced.resin_cost),
            layer_height_mm: r3(h.get::<Milimeter>()),
            bottom_layers: cfg.first_layers.layers(h),
            transition_layers: cfg.transition_layers.layers(h),
            exposure_s: r3(e.exposure_time.get::<Second>()),
            bottom_exposure_s: r3(b.exposure_time.get::<Second>()),
            exposure_delay_s: r3(e.exposure_delay.get::<Second>()),
            pwm_percent: r3(e.pwm as f32 / 2.55).round(),
            lift_distance_mm: r3(e.lift_distance.get::<Milimeter>()),
            lift_speed_mm_min: mm_min(&e.lift_speed),
            retract_speed_mm_min: mm_min(&e.retract_speed),
            bottom_lift_distance_mm: r3(b.lift_distance.get::<Milimeter>()),
            bottom_lift_speed_mm_min: mm_min(&b.lift_speed),
            bottom_retract_speed_mm_min: mm_min(&b.retract_speed),
        }
    }

    /// Stimmen die Projektwerte mit diesem Profil überein (gerundet)?
    pub fn matches(&self, cfg: &SliceConfig, sliced: &SlicedConfig) -> bool {
        let mut a = self.clone();
        let b = Resin::from_current(self, cfg, sliced);
        for v in [
            &mut a.density_g_ml,
            &mut a.price_per_l,
            &mut a.layer_height_mm,
            &mut a.exposure_s,
            &mut a.bottom_exposure_s,
            &mut a.exposure_delay_s,
            &mut a.lift_distance_mm,
            &mut a.lift_speed_mm_min,
            &mut a.retract_speed_mm_min,
            &mut a.bottom_lift_distance_mm,
            &mut a.bottom_lift_speed_mm_min,
            &mut a.bottom_retract_speed_mm_min,
        ] {
            *v = r3(*v);
        }
        a.pwm_percent = a.pwm_percent.round();
        (a.lift_speed_mm_min - b.lift_speed_mm_min).abs() < 0.05
            && (a.retract_speed_mm_min - b.retract_speed_mm_min).abs() < 0.05
            && (a.bottom_lift_speed_mm_min - b.bottom_lift_speed_mm_min).abs() < 0.05
            && (a.bottom_retract_speed_mm_min - b.bottom_retract_speed_mm_min).abs() < 0.05
            && Resin {
                lift_speed_mm_min: 0.0,
                retract_speed_mm_min: 0.0,
                bottom_lift_speed_mm_min: 0.0,
                bottom_retract_speed_mm_min: 0.0,
                ..a
            } == Resin {
                lift_speed_mm_min: 0.0,
                retract_speed_mm_min: 0.0,
                bottom_lift_speed_mm_min: 0.0,
                bottom_retract_speed_mm_min: 0.0,
                ..b
            }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholder_roundtrip() {
        let r: Resin = toml::from_str(PLACEHOLDER).unwrap();
        let mut cfg = SliceConfig::default();
        let mut sliced = SlicedConfig::default();
        assert!(!r.matches(&cfg, &sliced) || r.exposure_s == 3.0);
        r.apply(&mut cfg, &mut sliced);
        assert!(r.matches(&cfg, &sliced), "{:?}", Resin::from_current(&r, &cfg, &sliced));
        cfg.exposure_config.exposure_time = Seconds::new(r.exposure_s + 0.5);
        assert!(!r.matches(&cfg, &sliced));
    }

    fn temp_config(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("orsa-resins-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(resin_dir(&dir)).unwrap();
        dir
    }

    fn grey() -> serde_json::Value {
        serde_json::json!({"name": "Test Grau 8K", "source": "Datenblatt", "exposure_s": 2.4, "bottom_exposure_s": 28.0})
    }

    #[test]
    fn save_resin_creates_profile() {
        let dir = temp_config("create");
        let saved = save_user_profile(&dir, &grey(), None, false).unwrap();
        assert_eq!(saved.id, "test-grau-8k");
        assert!(saved.created);
        assert_eq!(saved.path, resin_dir(&dir).join("test-grau-8k.toml"));
        assert!(saved.defaulted.contains(&"density_g_ml".to_owned()));
        assert!(!saved.defaulted.contains(&"exposure_s".to_owned()));
        let all = load_all(&dir);
        let (_, r) = all.iter().find(|(k, _)| k == "test-grau-8k").unwrap();
        assert_eq!(r.exposure_s, 2.4);
        assert_eq!(r.bottom_exposure_s, 28.0);
        // keine temporären Dateien übrig
        let names: Vec<String> = fs::read_dir(resin_dir(&dir)).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        assert!(names.iter().all(|n| !n.contains(".tmp-")), "{names:?}");
        // eigene Kennung
        let saved = save_user_profile(&dir, &grey(), Some("mein-grau"), false).unwrap();
        assert_eq!(saved.id, "mein-grau");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_resin_refuses_overwrite_then_backs_up() {
        let dir = temp_config("overwrite");
        save_user_profile(&dir, &grey(), None, false).unwrap();
        let err = save_user_profile(&dir, &grey(), None, false).unwrap_err();
        assert!(err.contains("already exists") && err.contains("overwrite"), "{err}");
        let mut changed = grey();
        changed["exposure_s"] = serde_json::json!(3.1);
        let saved = save_user_profile(&dir, &changed, None, true).unwrap();
        assert!(!saved.created);
        let backup = saved.backup.clone().unwrap();
        assert!(backup.file_name().unwrap().to_string_lossy().starts_with("test-grau-8k.toml.bak-"));
        let old: Resin = toml::from_str(&fs::read_to_string(&backup).unwrap()).unwrap();
        assert_eq!(old.exposure_s, 2.4);
        let all = load_all(&dir);
        assert_eq!(all.iter().filter(|(k, _)| k == "test-grau-8k").count(), 1, "backup must not be listed");
        assert_eq!(all.iter().find(|(k, _)| k == "test-grau-8k").unwrap().1.exposure_s, 3.1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_resin_validation_errors() {
        let dir = temp_config("validate");
        let bad = |patch: serde_json::Value| {
            let mut v = grey();
            for (k, x) in patch.as_object().unwrap() {
                v[k] = x.clone();
            }
            save_user_profile(&dir, &v, None, false).unwrap_err()
        };
        assert!(bad(serde_json::json!({"exposure_s": 0.05})).contains("exposure_s"));
        assert!(bad(serde_json::json!({"exposure_s": 61.0})).contains("exposure_s"));
        assert!(bad(serde_json::json!({"bottom_exposure_s": 400.0})).contains("bottom_exposure_s"));
        assert!(bad(serde_json::json!({"layer_height_mm": 0.5})).contains("layer_height_mm"));
        assert!(bad(serde_json::json!({"name": " "})).contains("name"));
        assert!(bad(serde_json::json!({"source": ""})).contains("source"));
        assert!(bad(serde_json::json!({"exposure": 2.0})).contains("unknown"));
        assert!(bad(serde_json::json!({"exposure_s": "2,5"})).contains("invalid"));
        let no_name = serde_json::json!({"source": "x", "exposure_s": 2.0});
        assert!(save_user_profile(&dir, &no_name, None, false).unwrap_err().contains("name"));
        for id in ["", "Gross", "a/b", "../x", "-x", "a--b", "x y"] {
            assert!(save_user_profile(&dir, &grey(), Some(id), false).unwrap_err().contains("invalid id"), "{id}");
        }
        assert!(load_all(&dir).iter().all(|(k, _)| k == PLACEHOLDER_STEM), "nothing written");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_resin_refuses_builtin_ids() {
        let dir = temp_config("builtin");
        let official = "elegoo-official/saturn-4-ultra-16k/standard-1-0-grey";
        assert!(official_resins::get(official).is_some());
        let err = save_user_profile(&dir, &grey(), Some(official), true).unwrap_err();
        assert!(err.contains("built-in"), "{err}");
        let err = save_user_profile(&dir, &grey(), Some(PLACEHOLDER_STEM), true).unwrap_err();
        assert!(err.contains("placeholder"), "{err}");
        assert!(!resin_dir(&dir).join("elegoo-official").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn official_profiles_for_selected_printer_and_mirror() {
        let dir = temp_config("official");
        save_user_profile(&dir, &grey(), None, false).unwrap();
        let all = load_with_official(&dir, Some("Saturn 4 Ultra 16K"), None);
        assert!(all.iter().any(|(k, _)| k == "test-grau-8k"));
        let first_official = all.iter().position(|(k, _)| official_resins::is_official(k)).unwrap();
        assert!(all[first_official..].iter().all(|(k, _)| official_resins::is_official(k)), "own profiles first");
        // gewählte eingebaute Kennung eines anderen Druckers bleibt auffindbar
        let other = "elegoo-official/jupiter/standard-1-0-grey";
        let all = load_with_official(&dir, None, Some(other));
        assert!(all.iter().any(|(k, _)| k == other));
        // Kopie für den MCP-Server, nicht als eigenes Profil gelistet
        mirror_official(&dir, other).unwrap();
        let text = fs::read_to_string(resin_dir(&dir).join(format!("{other}.toml"))).unwrap();
        let back: Resin = toml::from_str(&text).unwrap();
        assert_eq!(Some(back), official_resins::get(other));
        assert!(load_all(&dir).iter().all(|(k, _)| !official_resins::is_official(k)));
        assert!(mirror_official(&dir, "elegoo-official/../../x").is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn slugs() {
        assert_eq!(slug("Elegoo Grau 8K"), "elegoo-grau-8k");
        assert_eq!(slug("Wäschefest – Größe"), "waeschefest-groesse");
    }
}
