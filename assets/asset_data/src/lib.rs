/// Many of these constants were taken from ChituBox v2.3.0 with
/// `scripts/scrape-chitu-profiles.ysh`. Validated printers are known to work
/// with mslicer.
#[asset_macro::source("../printers.toml")]
pub const DEFAULT_PRINTERS: PrinterPresets;

#[asset_macro::source("../teapot.stl")]
pub const TEAPOT: Stl;

pub struct PrinterPreset {
    pub name: &'static str,
    pub resolution: [u32; 2],
    pub volume: [f32; 3],
    pub validated: bool,
    /// ORSA: Ausgabeformat (`goo`, `ctb`, `ctb-legacy`, `nanodlp`); `None` = unbekannt, dann gilt
    /// der bisherige Standard (.goo).
    pub format: Option<&'static str>,
    /// ORSA: `per_layer_settings` im .goo-Kopf. `false` für Firmware, die damit die Z-Höhe nie
    /// ändert (Saturn 4 Ultra 16K, V1.5.7); ohne Eintrag in printers.toml `true`.
    pub goo_per_layer: bool,
}

pub struct Mesh {
    pub verts: &'static [[f32; 3]],
    pub faces: &'static [[u32; 3]],
}
