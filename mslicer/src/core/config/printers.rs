use std::borrow::Cow;

use asset_data::{DEFAULT_PRINTERS, PrinterPreset};
use common::{
    slice::{
        SliceConfig,
        format::{CtbFormat, RasterFormat},
    },
    units::Milimeters,
};
use nalgebra::{Vector2, Vector3};
use serde::{Deserialize, Serialize};

use crate::core::{
    config::Config,
    history::{Action, History, ModelAction, SliceConfigAction},
    project::{
        Project,
        model::{MeshWarnings, ModelId},
    },
    selected::SelectedPrinter,
};

#[derive(Clone, Serialize, Deserialize)]
pub struct Printer {
    pub name: Cow<'static, str>,
    pub resolution: Vector2<u32>,
    pub volume: Vector3<Milimeters>,
    #[serde(default)]
    pub validated: bool,
    /// ORSA: Ausgabeformat dieses Druckers; `None` = unbekannt (dann .goo wie bisher)
    #[serde(default)]
    pub format: Option<RasterFormat>,
}

impl Printer {
    pub const fn new(name: &'static str, [rx, ry]: [u32; 2], [sx, sy, sz]: [f32; 3]) -> Self {
        Self {
            name: Cow::Borrowed(name),
            resolution: Vector2::new(rx, ry),
            volume: Vector3::new(
                Milimeters::new(sx),
                Milimeters::new(sy),
                Milimeters::new(sz),
            ),
            validated: false,
            format: None,
        }
    }

    /// ORSA: Pixelgröße in µm (X, Y).
    pub fn pixel_um(&self) -> [f32; 2] {
        [
            self.volume.x.raw() * 1000.0 / self.resolution.x.max(1) as f32,
            self.volume.y.raw() * 1000.0 / self.resolution.y.max(1) as f32,
        ]
    }

    /// ORSA: Gleiche Plattform (Auflösung und Bauraum) wie `slice_config`?
    pub fn same_platform(&self, slice_config: &SliceConfig) -> bool {
        self.resolution == slice_config.platform_resolution && self.volume == slice_config.platform_size
    }
}

impl Default for Printer {
    fn default() -> Self {
        Self {
            name: Cow::Owned(tr!("New Printer").into()),
            resolution: Vector2::new(10_000, 5_000),
            volume: Vector3::repeat(100.0).map(Milimeters::new),
            validated: false,
            format: None,
        }
    }
}

impl From<&PrinterPreset> for Printer {
    fn from(value: &PrinterPreset) -> Self {
        Self {
            name: Cow::Borrowed(value.name),
            resolution: value.resolution.into(),
            volume: Vector3::from(value.volume).map(Milimeters::new),
            validated: value.validated,
            format: value.format.and_then(format_from_key),
        }
    }
}

/// ORSA: Name des Platzhalters, den ältere Konfigurationen als „eigenen Drucker“ mitbrachten.
pub const SEEDED_NAME: &str = "Custom Printer";

/// ORSA: Platzhalter-Drucker früherer Standardkonfigurationen (mslicer und ORSA bis Revision 3):
/// Name „Custom Printer“ mit unveränderten Standardwerten. Kein echter Drucker des Nutzers.
pub fn seeded_placeholder() -> Printer {
    Printer::new(SEEDED_NAME, [11_520, 5_120], [218.88, 122.904, 260.0])
}

/// ORSA: Ist `p` der unveränderte Platzhalter ([`seeded_placeholder`])?
pub fn is_seeded_placeholder(p: &Printer) -> bool {
    let seed = seeded_placeholder();
    p.name == seed.name && p.resolution == seed.resolution && p.volume == seed.volume && p.format.is_none()
}

/// ORSA: Hat `slice_config` die Standardplatte (neue Installation ohne Druckerwahl)?
pub fn is_default_platform(slice_config: &SliceConfig) -> bool {
    let default = SliceConfig::default();
    slice_config.platform_resolution == default.platform_resolution && slice_config.platform_size == default.platform_size
}

// ---------------------------------------------------------------- Bestätigung (D1, D2, D4)

/// ORSA: Wie bewusst der Drucker gewählt ist.
///
/// - `Fresh`: neue Konfiguration, noch nie gewählt → Schritt „Drucker“ im Begrüßungsdialog (D1)
/// - `Inherited`: vorhandene bzw. aus mslicer übernommene Konfiguration, noch nicht bestätigt →
///   einmalige Rückfrage „Aus mslicer übernommen: … – stimmt das?“ (D4)
/// - `Later`: „Später“ gewählt → Chip gelb, vor dem ersten Slicen einmal „Slicen für …?“ (D2)
/// - `Confirmed`: bewusst gewählt bzw. bestätigt
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PrinterConfirmation {
    #[default]
    Fresh,
    Inherited,
    Later,
    Confirmed,
}

impl PrinterConfirmation {
    pub fn is_confirmed(self) -> bool {
        self == Self::Confirmed
    }

    /// Zeigt der Begrüßungsdialog den Schritt „Drucker“?
    pub fn wants_welcome_step(self) -> bool {
        matches!(self, Self::Fresh | Self::Inherited)
    }

    /// Einmalige Rückfrage für übernommene Konfigurationen (D4), wenn kein Begrüßungsdialog offen ist.
    pub fn wants_inherited_prompt(self) -> bool {
        self == Self::Inherited
    }

    /// Vor dem Slicen einmal nachfragen (D2)?
    pub fn asks_before_slice(self) -> bool {
        !self.is_confirmed()
    }

    /// Übernehmen, „Stimmt“, „Ja“ (Slicen für …) oder eine Wahl über Claude.
    pub fn confirm(self) -> Self {
        Self::Confirmed
    }

    /// „Später“ bzw. Esc: eine bestätigte Wahl bleibt bestätigt.
    pub fn later(self) -> Self {
        if self.is_confirmed() { self } else { Self::Later }
    }
}

/// ORSA: Druckerwahl in der Konfiguration.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PrinterChoice {
    pub confirmation: PrinterConfirmation,
    /// Hersteller und Modell der zuletzt gewählten Vorlage. Mehrere Vorlagen haben dieselben
    /// Maße (z. B. Saturn 4 Ultra 16K und Whale4 16K); so bleibt die Wahl über einen Neustart.
    pub preset: Option<(String, String)>,
    /// Vom Nutzer gewähltes Dateiformat für Vorlagen ohne bekanntes Format: „Hersteller Modell“ →
    /// Schlüssel wie in printers.toml (`goo`, `ctb`, `ctb-legacy`, `nanodlp`).
    pub formats: std::collections::BTreeMap<String, String>,
}

// ---------------------------------------------------------------- Dateiformat

/// ORSA: Format aus dem Schlüssel in printers.toml (`goo`, `ctb`, `ctb-legacy`, `nanodlp`).
pub fn format_from_key(key: &str) -> Option<RasterFormat> {
    Some(match key {
        "goo" => RasterFormat::Goo,
        "ctb" => RasterFormat::Ctb(CtbFormat::Encrypted),
        "ctb-legacy" => RasterFormat::Ctb(CtbFormat::Legacy),
        "nanodlp" => RasterFormat::NanoDLP,
        _ => return None,
    })
}

/// ORSA: Schlüssel eines Formats wie in printers.toml – Gegenstück zu [`format_from_key`]. So
/// geht er auch nach außen (`current.toml`, Live-Kanal): „ctb“ allein ließe offen, ob v4 oder v5.
pub fn format_key(format: RasterFormat) -> &'static str {
    match format {
        RasterFormat::Goo => "goo",
        RasterFormat::Ctb(CtbFormat::Legacy) => "ctb-legacy",
        RasterFormat::Ctb(_) => "ctb",
        RasterFormat::NanoDLP => "nanodlp",
    }
}

/// ORSA: Formate, die ORSA schreiben kann, in der Reihenfolge für die Rückfrage bei einem Drucker
/// ohne bekanntes Format: Elegoo zuerst .goo (eigenes Format), sonst zuerst .ctb (Chitu-Platinen).
pub fn format_order(brand: &str) -> [RasterFormat; 4] {
    use RasterFormat::*;
    if brand.eq_ignore_ascii_case("elegoo") {
        [Goo, Ctb(CtbFormat::Encrypted), Ctb(CtbFormat::Legacy), NanoDLP]
    } else {
        [Ctb(CtbFormat::Encrypted), Ctb(CtbFormat::Legacy), Goo, NanoDLP]
    }
}

/// ORSA: Schlüssel einer Vorlage für [`PrinterChoice::formats`] („Phrozen Sonic Mini 8K“).
pub fn preset_key(brand: usize, model: usize) -> Option<String> {
    preset_names(brand, model).map(|(b, m)| format!("{b} {m}"))
}

/// ORSA: Format, wenn ein Drucker keines angibt (bisheriges Verhalten: „Speichern als .goo“).
pub const FALLBACK_FORMAT: RasterFormat = RasterFormat::Goo;

/// ORSA: Kurzform für die Anzeige („.goo“, „.ctb (v4)“).
pub fn format_label(format: RasterFormat) -> String {
    match format {
        RasterFormat::Ctb(CtbFormat::Legacy) => ".ctb (v4)".into(),
        f => format!(".{}", f.extension()),
    }
}

// ---------------------------------------------------------------- .goo-Kopf

/// ORSA: Angaben des gewählten Druckers für den Kopf einer .goo-Datei.
///
/// Vorläufig, bis mslicer das selbst regelt: Die Firmware des Saturn 4 Ultra 16K (V1.5.7) ändert
/// bei `per_layer_settings = true` die Z-Höhe nie (bleibt 0.0); ELEGOO SatelLite schreibt dort
/// `false` und den Druckernamen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GooTarget {
    /// `per_layer_settings` im Kopf (`goo_per_layer` in printers.toml, Standard `true`).
    pub per_layer_settings: bool,
    /// `printer_name`/`printer_type` („ELEGOO Saturn 4 Ultra 16K“); `None` = mslicer-Standard.
    pub printer_name: Option<String>,
}

impl Default for GooTarget {
    fn default() -> Self {
        Self { per_layer_settings: true, printer_name: None }
    }
}

impl GooTarget {
    /// Längstmöglicher Name im 32-Byte-Feld (an einer Zeichengrenze gekürzt).
    fn name_bytes(name: &str) -> &[u8] {
        let mut end = name.len().min(32);
        while !name.is_char_boundary(end) {
            end -= 1;
        }
        &name.as_bytes()[..end]
    }

    pub fn apply(&self, header: &mut goo_format::Header) {
        header.per_layer_settings = self.per_layer_settings;
        if let Some(name) = &self.printer_name {
            use common::serde::SizedString;
            header.printer_name = SizedString::new(Self::name_bytes(name));
            header.printer_type = SizedString::new(Self::name_bytes(name));
        }
    }
}

/// ORSA: [`GooTarget`] der Auswahl. Nur Vorlagen tragen Angaben; eigene Drucker und Projektwerte
/// behalten den mslicer-Standard.
pub fn goo_target(selected: SelectedPrinter) -> GooTarget {
    let SelectedPrinter::Preset(brand, model) = selected else { return GooTarget::default() };
    let Some((name, preset)) = DEFAULT_PRINTERS.get(brand).and_then(|(b, list)| Some((*b, list.get(model)?))) else {
        return GooTarget::default();
    };
    GooTarget {
        per_layer_settings: preset.goo_per_layer,
        // Elegoo-Namen wie in SatelLite („ELEGOO Saturn 4 Ultra 16K“)
        printer_name: name.eq_ignore_ascii_case("elegoo").then(|| format!("ELEGOO {}", preset.name)),
    }
}

// ---------------------------------------------------------------- Auswahl

/// ORSA: Drucker zu einer Auswahl (`Project` = eigene Werte im Projekt → `None`).
pub fn resolve(config: &Config, selected: SelectedPrinter) -> Option<Printer> {
    match selected {
        SelectedPrinter::Project => None,
        SelectedPrinter::Custom(i) => config.printers.get(i).cloned(),
        SelectedPrinter::Preset(brand, model) => {
            let mut printer = DEFAULT_PRINTERS.get(brand)?.1.get(model).map(Printer::from)?;
            // ohne bekanntes Format: das vom Nutzer gewählte
            if printer.format.is_none() {
                printer.format = (preset_key(brand, model))
                    .and_then(|key| config.printer.formats.get(&key).and_then(|f| format_from_key(f)));
            }
            Some(printer)
        }
    }
}

/// ORSA: Hersteller und Modell einer Vorlage.
pub fn preset_names(brand: usize, model: usize) -> Option<(&'static str, &'static str)> {
    let (b, list) = DEFAULT_PRINTERS.get(brand)?;
    Some((b, list.get(model)?.name))
}

/// ORSA: Index einer Vorlage aus Hersteller und Modell.
pub fn find_preset(brand: &str, model: &str) -> Option<(usize, usize)> {
    DEFAULT_PRINTERS.iter().enumerate().find_map(|(i, (b, list))| {
        (*b == brand).then(|| list.iter().position(|p| p.name == model).map(|j| (i, j)))?
    })
}

/// ORSA: Ausgabeformat der Auswahl (`None` = unbekannt).
pub fn selected_format(config: &Config, selected: SelectedPrinter) -> Option<RasterFormat> {
    resolve(config, selected).and_then(|p| p.format)
}

pub fn selected_printer(config: &Config, slice_config: &SliceConfig) -> SelectedPrinter {
    // ORSA: zuerst die zuletzt gewählte Vorlage (gleiche Maße wie andere Vorlagen möglich)
    if let Some((brand, model)) = &config.printer.preset
        && let Some((i, j)) = find_preset(brand, model)
        && Printer::from(&DEFAULT_PRINTERS[i].1[j]).same_platform(slice_config)
    {
        return SelectedPrinter::Preset(i, j);
    }

    for (i, printer) in config.printers.iter().enumerate() {
        if printer.same_platform(slice_config) {
            return SelectedPrinter::Custom(i);
        }
    }

    for (i, brand) in DEFAULT_PRINTERS.iter().enumerate() {
        for (j, printer) in brand.1.iter().enumerate() {
            if Printer::from(printer).same_platform(slice_config) {
                return SelectedPrinter::Preset(i, j);
            }
        }
    }

    SelectedPrinter::Project
}

// ---------------------------------------------------------------- Suche (D1)

/// Kleinbuchstaben, ohne Leerzeichen, Binde- und Unterstriche („Saturn 4“ → „saturn4“).
fn compact(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_whitespace() && !matches!(c, '-' | '_' | '.'))
        .flat_map(char::to_lowercase)
        .collect()
}

/// ORSA: Passt `query` auf Hersteller + Modell? Jedes Wort der Suche muss (ohne Groß-/
/// Kleinschreibung, auch ohne Leerzeichen) darin vorkommen: „16k“, „Saturn 4“, „saturn4“,
/// „elegoo 16k“. Leere Suche passt immer.
pub fn matches(query: &str, brand: &str, model: &str) -> bool {
    let hay = format!("{brand} {model}").to_lowercase();
    let hay_compact = compact(&hay);
    query.split_whitespace().all(|word| {
        let word = word.to_lowercase();
        hay.contains(&word) || hay_compact.contains(&compact(&word))
    }) || {
        // ganze Suche ohne Leerzeichen („saturn4ultra“)
        let q = compact(query);
        !q.is_empty() && hay_compact.contains(&q)
    }
}

/// ORSA: Vorlagen, die auf `query` passen: geprüfte zuerst, sonst in der Reihenfolge der Liste
/// (Hersteller alphabetisch). Bei einer Suche stehen innerhalb beider Gruppen Treffer vorn, deren
/// Modellname mit dem ersten Suchwort beginnt.
pub fn search_presets(query: &str) -> Vec<(usize, usize)> {
    let first = query.split_whitespace().next().map(str::to_lowercase);
    let mut hits: Vec<(bool, bool, usize, usize)> = Vec::new();
    for (i, (brand, list)) in DEFAULT_PRINTERS.iter().enumerate() {
        for (j, p) in list.iter().enumerate() {
            if matches(query, brand, p.name) {
                let prefix = first.as_ref().is_some_and(|f| p.name.to_lowercase().starts_with(f.as_str()));
                hits.push((p.validated, prefix, i, j));
            }
        }
    }
    // stabil: Listenreihenfolge innerhalb gleicher Schlüssel
    hits.sort_by_key(|&(validated, prefix, _, _)| (!validated, !prefix));
    hits.into_iter().map(|(_, _, i, j)| (i, j)).collect()
}

// ---------------------------------------------------------------- Eigener Drucker (D1)

/// ORSA: Pixel größer als das gelten als Tippfehler (rot).
pub const MAX_PIXEL_UM: f32 = 200.0;

/// ORSA: Plausibilität der Werte für „Eigener Drucker …“ (rot markiert, was nicht passt).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CustomCheck {
    pub resolution: [bool; 2],
    pub size: [bool; 3],
    /// Pixelgröße in µm, wenn Auflösung und Bauraum gültig sind
    pub pixel_um: Option<[f32; 2]>,
    pub pixel: bool,
}

impl CustomCheck {
    pub fn ok(&self) -> bool {
        self.resolution.iter().chain(&self.size).all(|x| *x) && self.pixel
    }
}

/// ORSA: Prüft Auflösung (px) und Bauraum (mm): größer 0, endlich, Pixel höchstens
/// [`MAX_PIXEL_UM`].
pub fn check_custom(resolution: [i64; 2], size: [f32; 3]) -> CustomCheck {
    let res_ok = resolution.map(|r| r > 0 && r <= u32::MAX as i64);
    let size_ok = size.map(|s| s.is_finite() && s > 0.0);
    let pixel_um = (res_ok[0] && res_ok[1] && size_ok[0] && size_ok[1])
        .then(|| [size[0] * 1000.0 / resolution[0] as f32, size[1] * 1000.0 / resolution[1] as f32]);
    let pixel = pixel_um.is_some_and(|p| p.iter().all(|&um| um > 0.0 && um <= MAX_PIXEL_UM));
    CustomCheck { resolution: res_ok, size: size_ok, pixel_um, pixel }
}

// ---------------------------------------------------------------- Wechsel (D3, D5)

/// ORSA: Plattform von `printer` ins Projekt übernehmen – ein Verlaufsschritt (⌘Z nimmt den
/// Wechsel ganz zurück). `false`, wenn sich nichts ändert.
pub fn apply_platform(project: &mut Project, history: &mut History, printer: &Printer) -> bool {
    let cfg = &mut project.slice_config;
    let (old_resolution, old_size) = (cfg.platform_resolution, cfg.platform_size);
    if old_resolution == printer.resolution && old_size == printer.volume {
        return false;
    }
    cfg.platform_resolution = printer.resolution;
    cfg.platform_size = printer.volume;
    history.track(Action::SliceConfig(SliceConfigAction::Platform(old_resolution, old_size)));
    project.models.iter_mut().for_each(|m| m.update_oob(&printer.volume));
    true
}

/// ORSA: Modelle, die nicht auf die Platte passen (sichtbare, wie beim Slicen).
pub fn out_of_bounds(project: &Project) -> Vec<ModelId> {
    (project.models.iter())
        .filter(|m| !m.hidden && m.warnings.contains(MeshWarnings::OutOfBounds))
        .map(|m| m.id)
        .collect()
}

/// ORSA: Verschiebung (X, Y), die ein Modell mit Hülle `min`..`max` auf eine Platte mit halber
/// Breite/Tiefe `half` (Ursprung Plattformmitte) legt – nur verschieben, nie skalieren. Ist es
/// breiter als die Platte, wird es mittig ausgerichtet.
pub fn fit_shift(min: [f32; 2], max: [f32; 2], half: [f32; 2]) -> [f32; 2] {
    std::array::from_fn(|k| {
        if max[k] - min[k] > 2.0 * half[k] {
            -(min[k] + max[k]) / 2.0
        } else if min[k] < -half[k] {
            -half[k] - min[k]
        } else if max[k] > half[k] {
            half[k] - max[k]
        } else {
            0.0
        }
    })
}

/// Abstand zum Plattenrand beim Einpassen (mm).
const FIT_MARGIN: f32 = 0.1;

/// ORSA: „Einpassen“ (D5): Modelle außerhalb der Platte auf die Platte schieben (je ein
/// Verlaufsschritt). Liefert, wie viele danach noch nicht passen (zu groß).
pub fn fit_models(project: &mut Project, history: &mut History) -> usize {
    let platform = project.slice_config.platform_size;
    // etwas Abstand zum Rand: nach dem Verschieben liegt die Hülle sonst durch Rundung knapp darüber
    let half = [platform.x.raw() / 2.0 - FIT_MARGIN, platform.y.raw() / 2.0 - FIT_MARGIN];
    for id in out_of_bounds(project) {
        let Some(model) = project.models.iter_mut().find(|m| m.id == id) else { continue };
        let (min, max) = (model.bounds.min, model.bounds.max);
        let [dx, dy] = fit_shift([min.x, min.y], [max.x, max.y], half);
        if dx == 0.0 && dy == 0.0 {
            continue;
        }
        let old = model.mesh.position();
        model.set_position(&platform, old + Vector3::new(dx, dy, 0.0));
        history.track_model(id, ModelAction::Position(old));
    }
    out_of_bounds(project).len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn saturn() -> (usize, usize) {
        find_preset("Elegoo", "Saturn 4 Ultra 16K").expect("Saturn 4 Ultra 16K")
    }

    #[test]
    fn saturn_16k_acceptance_values() {
        let (i, j) = saturn();
        let p = Printer::from(&DEFAULT_PRINTERS[i].1[j]);
        assert_eq!(p.resolution, Vector2::new(15120, 6230));
        let v = p.volume.map(|x| x.raw());
        assert_eq!(format!("{:.1} × {:.1} × {:.0}", v.x, v.y, v.z), "211.7 × 118.4 × 220");
        assert_eq!(p.pixel_um().map(|x| x.round()), [14.0, 19.0]);
        assert_eq!(p.format, Some(RasterFormat::Goo));
        assert_eq!(format_label(p.format.unwrap()), ".goo");
        assert!(p.validated);
    }

    /// .goo-Kopf: Saturn 4 Ultra 16K ohne `per_layer_settings`; zu lange Namen passen gekürzt
    /// ins 32-Byte-Feld.
    #[test]
    fn goo_target_per_printer() {
        let (i, j) = saturn();
        let target = goo_target(SelectedPrinter::Preset(i, j));
        assert_eq!(target, GooTarget { per_layer_settings: false, printer_name: Some("ELEGOO Saturn 4 Ultra 16K".into()) });
        assert_eq!(goo_target(SelectedPrinter::Custom(0)), GooTarget::default());

        let mut header = goo_format::Header::default();
        let long = GooTarget { per_layer_settings: true, printer_name: Some("ELEGOO ".to_owned() + &"x".repeat(40)) };
        long.apply(&mut header);
        let expected = "ELEGOO ".to_owned() + &"x".repeat(25);
        assert_eq!(header.printer_name.to_string(), expected);
        assert_eq!(header.printer_type.to_string(), expected);
        assert!(header.per_layer_settings);
    }

    #[test]
    fn search_finds_partial_terms() {
        let (i, j) = saturn();
        // „16k“: Saturn 4 Ultra 16K (geprüft) steht oben
        let hits = search_presets("16k");
        assert_eq!(hits.first(), Some(&(i, j)));
        assert!(hits.len() > 1, "auch Whale4 16K");
        for q in ["16K", "Saturn 4", "saturn4", "elegoo 16k", "ELEGOO", "4 ultra 16"] {
            assert!(search_presets(q).contains(&(i, j)), "{q}");
        }
        // Hersteller allein
        let nova = search_presets("nova3d");
        assert!(!nova.is_empty());
        assert!(nova.iter().all(|&(b, _)| DEFAULT_PRINTERS[b].0 == "NOVA3D"));
        // nichts Passendes
        assert!(search_presets("xyz123").is_empty());
        // leere Suche: alle, geprüfte zuerst
        let all = search_presets("");
        let total: usize = DEFAULT_PRINTERS.iter().map(|b| b.1.len()).sum();
        assert_eq!(all.len(), total);
        let validated = all.iter().take_while(|&&(b, m)| DEFAULT_PRINTERS[b].1[m].validated).count();
        assert!(validated >= 1);
        assert!(all[validated..].iter().all(|&(b, m)| !DEFAULT_PRINTERS[b].1[m].validated));
    }

    #[test]
    fn matches_needs_every_word() {
        assert!(matches("saturn 16k", "Elegoo", "Saturn 4 Ultra 16K"));
        assert!(!matches("saturn mars", "Elegoo", "Saturn 4 Ultra 16K"));
        assert!(matches("", "Elegoo", "Mars"));
        assert!(matches("dx10 pro 8k", "EPAX", "DX10 PRO 8K/8KW"));
    }

    #[test]
    fn plausibility_checks() {
        let ok = check_custom([15120, 6230], [211.68, 118.37, 220.0]);
        assert!(ok.ok());
        assert_eq!(ok.pixel_um.map(|p| p.map(f32::round)), Some([14.0, 19.0]));

        let zero = check_custom([0, 6230], [211.68, 118.37, 220.0]);
        assert_eq!(zero.resolution, [false, true]);
        assert!(zero.pixel_um.is_none() && !zero.ok());

        let negative = check_custom([15120, 6230], [-10.0, 118.37, 0.0]);
        assert_eq!(negative.size, [false, true, false]);
        assert!(!negative.ok());

        // 100 mm auf 400 px = 250 µm: zu grob
        let coarse = check_custom([400, 6230], [100.0, 118.37, 200.0]);
        assert!(coarse.resolution.iter().chain(&coarse.size).all(|x| *x));
        assert!(!coarse.pixel && !coarse.ok());
        // genau 200 µm ist noch plausibel
        assert!(check_custom([500, 500], [100.0, 100.0, 100.0]).ok());
        assert!(!check_custom([10, 10], [f32::NAN, 1.0, 1.0]).ok());
    }

    #[test]
    fn confirmation_state_machine() {
        use PrinterConfirmation::*;
        // neue Installation: Schritt im Begrüßungsdialog, keine D4-Rückfrage
        assert!(Fresh.wants_welcome_step() && !Fresh.wants_inherited_prompt());
        assert!(Fresh.asks_before_slice());
        // übernommen: einmal bestätigen
        assert!(Inherited.wants_inherited_prompt() && Inherited.asks_before_slice());
        assert_eq!(Inherited.confirm(), Confirmed);
        // Später: nichts blockiert, aber vor dem Slicen fragen; kein Dialog beim Start
        for s in [Fresh, Inherited] {
            let later = s.later();
            assert_eq!(later, Later);
            assert!(!later.wants_welcome_step() && !later.wants_inherited_prompt());
            assert!(later.asks_before_slice());
            assert_eq!(later.confirm(), Confirmed);
        }
        // bestätigt: nie wieder fragen, auch nicht nach „Später“
        assert!(!Confirmed.asks_before_slice() && !Confirmed.wants_welcome_step());
        assert_eq!(Confirmed.later(), Confirmed);
        // übersteht das Speichern
        let choice = PrinterChoice { confirmation: Later, preset: Some(("Elegoo".into(), "Mars".into())), ..Default::default() };
        let text = toml::to_string(&choice).unwrap();
        let back: PrinterChoice = toml::from_str(&text).unwrap();
        assert_eq!(back.confirmation, Later);
        assert_eq!(back.preset, choice.preset);
    }

    #[test]
    fn format_mapping() {
        assert_eq!(format_from_key("goo"), Some(RasterFormat::Goo));
        assert_eq!(format_from_key("ctb"), Some(RasterFormat::Ctb(CtbFormat::Encrypted)));
        assert_eq!(format_from_key("ctb-legacy"), Some(RasterFormat::Ctb(CtbFormat::Legacy)));
        assert_eq!(format_from_key("nanodlp"), Some(RasterFormat::NanoDLP));
        assert_eq!(format_from_key("svg"), None);
        assert_eq!(format_label(RasterFormat::Ctb(CtbFormat::Legacy)), ".ctb (v4)");
        // Vorlage ohne Format: unbekannt (Standard .goo greift beim Speichern)
        let (i, j) = find_preset("Elegoo", "Mars").unwrap();
        assert_eq!(Printer::from(&DEFAULT_PRINTERS[i].1[j]).format, None);
        let (i, j) = find_preset("Elegoo", "Mars 2 Pro").unwrap();
        assert_eq!(Printer::from(&DEFAULT_PRINTERS[i].1[j]).format, Some(RasterFormat::Ctb(CtbFormat::Legacy)));
        // Auswahl → Format
        let config = Config::default();
        let (i, j) = saturn();
        assert_eq!(selected_format(&config, SelectedPrinter::Preset(i, j)), Some(RasterFormat::Goo));
        assert_eq!(selected_format(&config, SelectedPrinter::Project), None);
        // eigener Drucker mit Format übersteht das Speichern
        let mut own = Printer::new("Eigener", [100, 100], [10.0, 10.0, 10.0]);
        own.format = Some(RasterFormat::Ctb(CtbFormat::Encrypted));
        let text = toml::to_string(&own).unwrap();
        assert_eq!(toml::from_str::<Printer>(&text).unwrap().format, own.format);
        // alte Einträge ohne `format`/`validated`
        let old = "name = \"Alt\"\nresolution = [100, 100]\nvolume = [10.0, 10.0, 10.0]\n";
        assert_eq!(toml::from_str::<Printer>(old).unwrap().format, None);
    }

    /// Schlüssel nach außen: ctb-legacy bleibt ctb-legacy (nicht nur die Endung „ctb“).
    #[test]
    fn format_keys_roundtrip() {
        for f in RasterFormat::ALL {
            assert_eq!(format_from_key(format_key(f)), Some(f), "{f:?}");
        }
        assert_eq!(format_key(RasterFormat::Ctb(CtbFormat::Legacy)), "ctb-legacy");
        // Reihenfolge der Rückfrage: Elegoo .goo zuerst, sonst .ctb; immer alle Formate
        assert_eq!(format_order("Elegoo")[0], RasterFormat::Goo);
        assert_eq!(format_order("Elegoo")[1], RasterFormat::Ctb(CtbFormat::Encrypted));
        assert_eq!(format_order("Phrozen")[0], RasterFormat::Ctb(CtbFormat::Encrypted));
        for brand in ["Elegoo", "Phrozen"] {
            let mut keys: Vec<_> = format_order(brand).map(format_key).to_vec();
            keys.sort();
            assert_eq!(keys, ["ctb", "ctb-legacy", "goo", "nanodlp"]);
        }
    }

    /// Ein vom Nutzer gewähltes Format gilt für die Vorlage (Skizze, Chip, Speichern) und übersteht
    /// das Speichern der Konfiguration.
    #[test]
    fn chosen_format_for_unknown_preset() {
        let (i, j) = find_preset("Phrozen", "Sonic Mini 8K").unwrap();
        let sel = SelectedPrinter::Preset(i, j);
        let mut config = Config::default();
        assert_eq!(selected_format(&config, sel), None, "Format unbekannt");
        config.printer.formats.insert(preset_key(i, j).unwrap(), "ctb-legacy".into());
        assert_eq!(selected_format(&config, sel), Some(RasterFormat::Ctb(CtbFormat::Legacy)));
        let text = toml::to_string(&config.printer).unwrap();
        let back: PrinterChoice = toml::from_str(&text).unwrap();
        assert_eq!(back.formats.get("Phrozen Sonic Mini 8K").map(String::as_str), Some("ctb-legacy"));
        // ein bekanntes Format wird nicht überschrieben
        let (si, sj) = saturn();
        config.printer.formats.insert(preset_key(si, sj).unwrap(), "ctb".into());
        assert_eq!(selected_format(&config, SelectedPrinter::Preset(si, sj)), Some(RasterFormat::Goo));
    }

    #[test]
    fn same_dims_keep_chosen_preset() {
        // Whale4 16K hat dieselben Maße wie der Saturn 4 Ultra 16K
        let whale = find_preset("NOVA3D", "Whale4 16K").unwrap();
        let mut config = Config::default();
        let mut slice = SliceConfig::default();
        let p = resolve(&config, SelectedPrinter::Preset(whale.0, whale.1)).unwrap();
        slice.platform_resolution = p.resolution;
        slice.platform_size = p.volume;
        assert_eq!(selected_printer(&config, &slice), SelectedPrinter::Preset(saturn().0, saturn().1));
        config.printer.preset = Some(("NOVA3D".into(), "Whale4 16K".into()));
        assert_eq!(selected_printer(&config, &slice), SelectedPrinter::Preset(whale.0, whale.1));
    }

    #[test]
    fn switch_is_one_undo_step() {
        let mut project = Project::default();
        let mut history = History::default();
        let before = (project.slice_config.platform_resolution, project.slice_config.platform_size);
        let (i, j) = find_preset("Elegoo", "Mars").unwrap();
        let mars = Printer::from(&DEFAULT_PRINTERS[i].1[j]);
        assert!(apply_platform(&mut project, &mut history, &mars));
        assert!(mars.same_platform(&project.slice_config));
        assert_eq!(history.history.len(), 1, "ein Schritt");
        assert!(!apply_platform(&mut project, &mut history, &mars), "gleiche Plattform: nichts");

        assert!(history.undo_in(&mut project));
        assert_eq!((project.slice_config.platform_resolution, project.slice_config.platform_size), before);
        assert!(history.redo_in(&mut project));
        assert!(mars.same_platform(&project.slice_config));
    }

    #[test]
    fn fit_shift_moves_onto_plate() {
        let half = [34.0, 60.0];
        // passt schon
        assert_eq!(fit_shift([-10.0, -10.0], [10.0, 10.0], half), [0.0, 0.0]);
        // rechts heraus: nach links schieben, bis der Rand passt
        assert_eq!(fit_shift([80.0, -10.0], [120.0, 10.0], half), [-86.0, 0.0]);
        // unten heraus
        assert_eq!(fit_shift([-10.0, -70.0], [10.0, -50.0], half), [0.0, 10.0]);
        // breiter als die Platte: mittig
        assert_eq!(fit_shift([10.0, 0.0], [90.0, 10.0], half), [-50.0, 0.0]);
    }

    #[test]
    fn fit_models_after_switch_to_small_plate() {
        use crate::core::project::model::Model;
        use slicer::geometry::mesh::Mesh;
        let mut project = Project::default();
        let mut history = History::default();
        let tm = testmodels::cup();
        let mut model = Model::from_mesh(Mesh::new(tm.vertices.clone(), tm.faces.clone()));
        let platform = project.slice_config.platform_size;
        model.set_position(&platform, Vector3::new(90.0, 0.0, 0.0));
        model.align_to_bed();
        model.update_oob(&platform);
        project.models.push(model);
        assert!(out_of_bounds(&project).is_empty(), "passt auf die große Platte");

        // Wechsel auf den kleinen Mars: Becher bei X = 90 liegt außerhalb
        let (i, j) = find_preset("Elegoo", "Mars").unwrap();
        let mars = Printer::from(&DEFAULT_PRINTERS[i].1[j]);
        apply_platform(&mut project, &mut history, &mars);
        assert_eq!(out_of_bounds(&project).len(), 1);

        // Einpassen: nur verschoben (Maßstab gleich), danach auf der Platte; ⌘Z holt die Lage zurück
        let scale = project.models[0].mesh.scale();
        let left = fit_models(&mut project, &mut history);
        assert_eq!(left, 0);
        assert!(out_of_bounds(&project).is_empty());
        assert_eq!(project.models[0].mesh.scale(), scale);
        assert!(history.undo_in(&mut project));
        assert_eq!(out_of_bounds(&project).len(), 1);
    }
}
