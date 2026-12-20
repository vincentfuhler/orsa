use std::{path::PathBuf, sync::Arc};

use bitflags::bitflags;
use common::{
    color::{LinearRgb, SRgb},
    id_type,
    serde::{Deserializer, Serializer},
    units::{CubicMilimeters, Milimeters},
};
use nalgebra::Vector3;
use wgpu::Device;

use slicer::geometry::{
    bounds::Bounds3D,
    mesh::{HalfEdgeMesh, Mesh},
    partitioning::Bvh,
};

use crate::{
    core::project::{CollectionId, RenameState, holes::Holes, supports::Supports},
    render::util::MeshBuffers,
};

pub struct Model {
    pub name: String,
    pub id: ModelId,
    pub collection: Option<CollectionId>,

    pub mesh: Mesh,
    pub bounds: Bounds3D,
    pub bvh: Option<Arc<Bvh>>,
    pub half_edge: Option<Arc<HalfEdgeMesh>>,
    pub supports: Supports,
    /// ORSA: Ablauf-/Belüftungslöcher; `mesh` ist dann das gebohrte Netz (siehe [`Holes`])
    pub holes: Holes,
    base_volume: Option<CubicMilimeters>,

    pub unit: MeshUnit,
    pub color: LinearRgb<f32>,
    pub exposure: u8,
    pub hidden: bool,
    pub ui: ModelUi,
    /// mslicer-ai: Sichtflächen als Regionen sortierter Dreiecks-Indizes (siehe
    /// [`crate::core::visible_faces`]).
    pub visible_faces: Vec<Vec<u32>>,
    /// ORSA: von ORSA erzeugtes Werkzeugteil (Kalibrier-Testkörper, Tankreinigungs-Griff): steht
    /// ohne Stützen auf der Platte – „Stützen generieren“, Risikoprüfung und Löcher-Werkzeuge
    /// lassen es aus (siehe [`ToolPart`]).
    pub tool_part: Option<ToolPart>,

    // Not serialized
    pub warnings: MeshWarnings,
    buffers: Option<MeshBuffers>,
    pub file: Option<PathBuf>,
}

/// ORSA: Art eines von ORSA erzeugten Werkzeugteils ([`Model::tool_part`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolPart {
    /// Kalibrier-Testkörper ([`crate::core::calibration`])
    CalibrationBody,
    /// Griff für die Tankreinigung ([`crate::core::tank_cleaning`])
    TankGrip,
}

impl ToolPart {
    /// Kennung in Projektdatei und Live-Kanal (`list_models`).
    pub fn key(self) -> &'static str {
        match self {
            Self::CalibrationBody => "calibration_body",
            Self::TankGrip => "tank_grip",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        [Self::CalibrationBody, Self::TankGrip].into_iter().find(|t| t.key() == key)
    }
}

impl Model {
    /// ORSA: Werkzeugteil (ohne Stützen, Risikoprüfung und Löcher)?
    pub fn is_tool_part(&self) -> bool {
        self.tool_part.is_some()
    }

    pub fn with_tool_part(mut self, tool_part: ToolPart) -> Self {
        self.tool_part = Some(tool_part);
        self
    }
}

#[derive(Clone)]
pub struct ModelUi {
    pub rename: RenameState,
    pub locked_scale: bool,
}

bitflags! {
    #[derive(Clone, Copy, PartialEq, Eq)]
    pub struct MeshWarnings: u8 {
        const Defective = 1 << 0;
        const OutOfBounds = 1 << 1;
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum MeshUnit {
    Millimeters,
    Centimeters,
    Meters,
    Inches,
    Custom(f32),
}

impl Model {
    pub fn from_mesh(mesh: Mesh) -> Self {
        Self {
            name: String::new(),
            id: ModelId::new(),
            collection: None,

            base_volume: None,
            bvh: None,
            half_edge: None,
            supports: Supports::default(),
            holes: Holes::default(),
            bounds: Bounds3D::from_mesh(&mesh),
            mesh,

            unit: MeshUnit::Millimeters,
            color: LinearRgb::splat(1.0),
            hidden: false,
            exposure: 255,
            ui: ModelUi::default(),
            visible_faces: Vec::new(),
            tool_part: None,

            warnings: MeshWarnings::empty(),
            buffers: None,
            file: None,
        }
    }

    pub fn volume(&self) -> Option<CubicMilimeters> {
        let scale = self.mesh.scale();
        self.base_volume.map(|v| v * scale.x * scale.y * scale.z)
    }

    pub fn with_name(mut self, name: String) -> Self {
        self.name = name;
        self
    }

    pub fn with_color(mut self, color: LinearRgb<f32>) -> Self {
        self.color = color;
        self
    }

    pub fn with_exposure(mut self, exposure: u8) -> Self {
        self.exposure = exposure;
        self
    }

    pub fn with_hidden(mut self, hidden: bool) -> Self {
        self.hidden = hidden;
        self
    }

    pub fn with_collection(mut self, collection: Option<CollectionId>) -> Self {
        self.collection = collection;
        self
    }

    pub fn with_unit(mut self, unit: MeshUnit) -> Self {
        self.unit = unit;
        self
    }

    pub fn width_file(mut self, path: Option<PathBuf>) -> Self {
        self.file = path;
        self
    }

    pub fn with_random_color(mut self) -> Self {
        self.randomize_color();
        self
    }

    pub fn randomize_color(&mut self) -> &mut Self {
        self.color = next_model_color();
        self
    }

    pub fn has_acceleration_structures(&self) -> bool {
        self.bvh.is_some() && self.half_edge.is_some()
    }

    pub fn try_get_buffers(&self) -> Option<&MeshBuffers> {
        self.buffers.as_ref()
    }

    pub fn get_buffers(&mut self, device: &Device) -> &MeshBuffers {
        (self.buffers.is_none())
            .then(|| self.buffers = Some(MeshBuffers::get_for(device, &self.mesh)));
        self.buffers.as_ref().unwrap()
    }

    pub fn replace_mesh(
        &mut self,
        mesh: Mesh,
        file: Option<PathBuf>,
        platform: &Vector3<Milimeters>,
    ) {
        let (position, scale, rotation) = (
            self.mesh.position(),
            self.mesh.scale(),
            self.mesh.rotation(),
        );
        self.mesh = mesh;
        self.mesh.set_position_unchecked(position);
        self.mesh.set_scale_unchecked(scale);
        self.mesh.set_rotation_unchecked(rotation);
        self.mesh.update_transformation_matrix();

        self.file = file;
        // anderes Netz: Dreiecks-Indizes passen nicht mehr, Löcher gehören zum alten
        self.visible_faces.clear();
        self.holes.clear();
        // ORSA: ein anderes Netz ist kein von ORSA erzeugtes Werkzeugteil mehr
        self.tool_part = None;
        self.warnings = MeshWarnings::empty();
        self.bvh = None;
        self.half_edge = None;
        self.buffers = None;
        self.update_oob(platform);
    }

    /// ORSA: Netzdaten tauschen (Löcher bohren/entfernen, ⌘Z), Lage bleibt. Beschleuniger,
    /// Puffer und Volumen werden neu berechnet; Stützen behalten ihren Satz, ihre Risikokarte
    /// gilt nicht mehr.
    pub fn set_inner(&mut self, inner: std::sync::Arc<slicer::geometry::mesh::MeshInner>, platform: &Vector3<Milimeters>) {
        let (position, scale, rotation) = (self.mesh.position(), self.mesh.scale(), self.mesh.rotation());
        self.mesh = Mesh::from_inner(inner);
        self.mesh.set_position_unchecked(position);
        self.mesh.set_scale_unchecked(scale);
        self.mesh.set_rotation_unchecked(rotation);
        self.mesh.update_transformation_matrix();
        self.bvh = None;
        self.half_edge = None;
        self.buffers = None;
        self.base_volume = None;
        self.warnings.remove(MeshWarnings::Defective);
        self.supports.mesh_changed();
        self.update_oob(platform);
    }

    pub fn set_base_volume(&mut self, volume: CubicMilimeters) {
        self.base_volume.get_or_insert(volume);
    }

    pub fn mesh_memory_size(&self) -> usize {
        self.mesh.memory_size()
            + (self.bvh.as_ref().map(|x| x.memory_size())).unwrap_or_default()
            + (self.half_edge.as_ref().map(|x| x.memory_size())).unwrap_or_default()
    }
}

impl Model {
    pub fn align_to_bed(&mut self) {
        let Bounds3D { min, .. } = self.bounds;

        let pos = self.mesh.position() - Vector3::z() * min.z;
        self.mesh.set_position(pos);
    }

    pub fn update_oob(&mut self, platform: &Vector3<Milimeters>) {
        self.supports.set_transform(
            self.mesh.position(),
            self.mesh.scale(),
            self.mesh.rotation(),
        );

        let bounds @ Bounds3D { min, max } = Bounds3D::from_mesh(&self.mesh);
        let half = platform.map(|x| x.raw()) / 2.0;
        self.bounds = bounds;

        let oob = (min.x < -half.x || min.y < -half.y || min.z < 0.0)
            || (max.x > half.x || max.y > half.y || max.z > platform.z.raw());
        self.warnings.set(MeshWarnings::OutOfBounds, oob);
    }

    pub fn set_bounds_center(&mut self, platform: &Vector3<Milimeters>, center: Vector3<f32>) {
        let current = self.bounds.center();
        self.set_position(platform, self.mesh.position() + center - current);
    }

    pub fn set_position(&mut self, platform: &Vector3<Milimeters>, pos: Vector3<f32>) {
        self.mesh.set_position(pos);
        self.update_oob(platform);
    }

    pub fn set_scale(&mut self, platform: &Vector3<Milimeters>, scale: Vector3<f32>) {
        self.mesh.set_scale(scale);
        self.update_oob(platform);
    }

    pub fn set_rotation(&mut self, platform: &Vector3<Milimeters>, rotation: Vector3<f32>) {
        self.mesh.set_rotation(rotation);
        self.update_oob(platform);
    }
}

impl MeshUnit {
    pub const ALL: [Self; 5] = [
        Self::Millimeters,
        Self::Centimeters,
        Self::Meters,
        Self::Inches,
        Self::Custom(1.0),
    ];

    pub fn name(&self) -> &str {
        match self {
            Self::Millimeters => tr!("Millimeters"),
            Self::Centimeters => tr!("Centimeters"),
            Self::Meters => tr!("Meters"),
            Self::Inches => tr!("Inches"),
            Self::Custom(_) => tr!("Custom"),
        }
    }

    /// Conversion factor from self to millimeters
    pub fn conversion(&self) -> f32 {
        match self {
            Self::Millimeters => 1.0,
            Self::Centimeters => 10.0,
            Self::Meters => 1000.0,
            Self::Inches => 2.54,
            Self::Custom(x) => *x,
        }
    }

    pub fn ordinal(&self) -> u8 {
        match self {
            Self::Custom(_) => 0,
            Self::Millimeters => 1,
            Self::Centimeters => 2,
            Self::Meters => 3,
            Self::Inches => 4,
        }
    }

    pub fn from_ordinal(ordinal: u8) -> Option<Self> {
        Some(match ordinal {
            1 => Self::Millimeters,
            2 => Self::Centimeters,
            3 => Self::Meters,
            4 => Self::Inches,
            _ => return None,
        })
    }

    pub fn serialize<T: Serializer>(&self, ser: &mut T) {
        ser.write_u8(self.ordinal());
        if let MeshUnit::Custom(factor) = self {
            ser.write_f32_be(*factor);
        }
    }

    pub fn deserialize<T: Deserializer>(des: &mut T) -> Self {
        let ordinal = des.read_u8();
        if ordinal == 0 {
            Self::Custom(des.read_f32_be())
        } else {
            Self::from_ordinal(ordinal).unwrap_or(Self::Millimeters)
        }
    }
}

impl Clone for Model {
    fn clone(&self) -> Self {
        Self {
            name: self.name.clone(),
            id: ModelId::new(),
            collection: self.collection,

            mesh: self.mesh.clone(),
            bounds: self.bounds.clone(),
            bvh: self.bvh.clone(),
            half_edge: self.half_edge.clone(),
            supports: Supports::default(),
            holes: self.holes.clone(),
            base_volume: self.base_volume,

            unit: self.unit,
            color: self.color,
            hidden: self.hidden,
            ui: self.ui.clone(),
            visible_faces: self.visible_faces.clone(),
            tool_part: self.tool_part,

            exposure: self.exposure,

            warnings: self.warnings,
            buffers: None,
            file: None,
        }
    }
}

impl Default for ModelUi {
    fn default() -> Self {
        Self {
            rename: RenameState::None,
            locked_scale: true,
        }
    }
}

impl PartialEq for Model {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

id_type!(ModelId, u32);

/// ORSA: Farbtonbereich der Modellfarben (HSV, Grad): Blau bis Violett. Die übrigen Töne sind
/// belegt – Rot/Orange (Überhänge, Fehler), Bernstein um 50–90° (Risiken), Grün um 90–170°
/// (Stützen, `SUPPORT_COLOR`), Cyan um 170–200° (Löcher), Magenta/Rot ab 330°.
pub const MODEL_HUES: std::ops::RangeInclusive<f32> = 200.0..=320.0;
/// Sättigung und Helligkeit (HSV) der Modellfarben: mittlere Sättigung, hell genug für die
/// Schattierung.
const MODEL_SATURATION: f32 = 0.5;
const MODEL_VALUE: f32 = 0.85;

/// ORSA: Farbe des `n`-ten Modells: Farbton im Bereich [`MODEL_HUES`], nach dem goldenen Schnitt
/// verteilt (ab `start` in [0, 1)) – aufeinanderfolgende Modelle bekommen paarweise
/// verschiedene, gut gestreute Töne.
pub fn model_color(n: u32, start: f32) -> LinearRgb<f32> {
    const GOLDEN: f64 = 0.618_033_988_749_895; // (√5 − 1) / 2
    let t = (start as f64 + n as f64 * GOLDEN).rem_euclid(1.0) as f32;
    let hue = MODEL_HUES.start() + t * (MODEL_HUES.end() - MODEL_HUES.start());
    hsv_to_srgb(hue, MODEL_SATURATION, MODEL_VALUE).to_linear_rgb()
}

/// ORSA: Nächste Modellfarbe dieses Programmlaufs ([`model_color`] mit fortlaufender Nummer und
/// zufälligem Anfang).
pub fn next_model_color() -> LinearRgb<f32> {
    use std::sync::{
        OnceLock,
        atomic::{AtomicU32, Ordering},
    };
    static NEXT: AtomicU32 = AtomicU32::new(0);
    static START: OnceLock<f32> = OnceLock::new();
    let start = *START.get_or_init(rand::random::<f32>);
    model_color(NEXT.fetch_add(1, Ordering::Relaxed), start)
}

fn hsv_to_srgb(hue: f32, s: f32, v: f32) -> SRgb<f32> {
    let c = v * s;
    let h = hue.rem_euclid(360.0) / 60.0;
    let x = c * (1.0 - (h.rem_euclid(2.0) - 1.0).abs());
    let (r, g, b) = match h as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = v - c;
    SRgb::new(r + m, g + m, b + m)
}

#[cfg(test)]
mod color_tests {
    use super::*;

    /// Farbton (Grad), Sättigung und Helligkeit (HSV) einer Farbe.
    fn hsv(color: &LinearRgb<f32>) -> (f32, f32, f32) {
        let c = color.to_srgb();
        let (r, g, b) = (c.r.clamp(0.0, 1.0), c.g.clamp(0.0, 1.0), c.b.clamp(0.0, 1.0));
        let (max, min) = (r.max(g).max(b), r.min(g).min(b));
        let d = max - min;
        let h = if d <= 1e-6 {
            0.0
        } else if max == r {
            60.0 * ((g - b) / d).rem_euclid(6.0)
        } else if max == g {
            60.0 * ((b - r) / d + 2.0)
        } else {
            60.0 * ((r - g) / d + 4.0)
        };
        (h, if max > 0.0 { d / max } else { 0.0 }, max)
    }

    /// Modellfarben nur Blau bis Violett (200–320°) mit mittlerer Sättigung – weg von Rot/Orange,
    /// Bernstein, Grün (Stützen) und Cyan (Löcher); n Modelle bekommen paarweise verschiedene Töne.
    #[test]
    fn model_colors_stay_blue_to_violet_and_differ() {
        for start in [0.0, 0.13, 0.5, 0.77, 0.999] {
            let hues: Vec<f32> = (0..12)
                .map(|n| {
                    let (h, s, v) = hsv(&model_color(n, start));
                    assert!((199.5..=320.5).contains(&h), "Modell {n} ab {start}: {h}°");
                    assert!((0.4..=0.6).contains(&s), "Sättigung {s}");
                    assert!((0.75..=0.95).contains(&v), "Helligkeit {v}");
                    h
                })
                .collect();
            for (i, a) in hues.iter().enumerate() {
                for b in &hues[i + 1..] {
                    assert!((a - b).abs() > 1.0, "gleicher Ton {a}° ab {start}: {hues:?}");
                }
            }
            // die ersten drei liegen weit auseinander
            for (i, a) in hues[..3].iter().enumerate() {
                for b in &hues[i + 1..3] {
                    assert!((a - b).abs() > 25.0, "zu nah: {:?}", &hues[..3]);
                }
            }
        }
        let (a, b) = (next_model_color(), next_model_color());
        assert_ne!(a, b);
        assert!(MODEL_HUES.contains(&hsv(&a).0.round()));
    }
}
