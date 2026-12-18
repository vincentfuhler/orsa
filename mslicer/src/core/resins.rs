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

use crate::core::config::sliced::SlicedConfig;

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
    fs::write(dir.join(format!("{stem}.toml")), text).context("Saving resin profile")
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

    #[test]
    fn slugs() {
        assert_eq!(slug("Elegoo Grau 8K"), "elegoo-grau-8k");
        assert_eq!(slug("Wäschefest – Größe"), "waeschefest-groesse");
    }
}
