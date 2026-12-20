use std::{sync::Arc, time::Duration};

use common::{
    misc::human_duration,
    progress::Progress,
    slice::{
        DynSlicedFile, Layer, SliceConfig, VectorLayer,
        format::{Format, RasterFormat},
    },
    units::{Milimeters, Miliseconds, Milliliters, Seconds},
};
use image::RgbaImage;
use rayon::iter::IntoParallelRefIterator;
use slicer::{slicer::vector::SvgFile, util};

use crate::core::{config::printers::GooTarget, slice::annotations::Annotations};

pub struct SliceResult {
    pub config: SliceConfig,
    pub elapsed: Duration,
    pub fresh: bool,
    pub sliced: bool,
    pub triangles: Option<u64>,

    pub variable_layer_thickness: Option<[Milimeters; 2]>, // min, max thickness
    pub inner: GenericSliceResult,
}

#[derive(Clone)]
pub enum GenericSliceData {
    Raster { data: Vec<Layer>, voxels: u64 },
    Vector { data: Arc<Vec<VectorLayer>> },
}

pub enum GenericSliceResult {
    Raster(RasterSliceResult),
    Vector(VectorSliceResult),
}

pub struct RasterSliceResult {
    pub layers: Vec<Layer>,
    pub annotations: Arc<Annotations>,
    pub detected_islands: bool,

    pub voxels: u64,
    pub volume: Milliliters,
    pub print_time: Seconds,
}

pub struct VectorSliceResult {
    pub layers: Arc<Vec<VectorLayer>>,
}

impl SliceResult {
    pub fn completion(&self) -> String {
        let time = self.elapsed.as_millis() as f32;
        human_duration(Miliseconds::new(time))
    }

    pub fn layers(&self) -> usize {
        match self.slice_data() {
            GenericSliceData::Raster { data, .. } => data.len(),
            GenericSliceData::Vector { data } => data.len(),
        }
    }

    /// Assumes result is not None
    pub fn slice_data(&self) -> GenericSliceData {
        match &self.inner {
            GenericSliceResult::Raster(result) => GenericSliceData::Raster {
                data: result.layers.clone(),
                voxels: result.voxels,
            },
            GenericSliceResult::Vector(result) => GenericSliceData::Vector {
                data: result.layers.clone(),
            },
        }
    }
}

impl GenericSliceResult {
    pub fn as_raster(&self) -> Option<&RasterSliceResult> {
        match self {
            GenericSliceResult::Raster(raster) => Some(raster),
            _ => None,
        }
    }

    pub fn as_raster_mut(&mut self) -> Option<&mut RasterSliceResult> {
        match self {
            GenericSliceResult::Raster(raster) => Some(raster),
            _ => None,
        }
    }

    pub fn layers(&self) -> usize {
        match self {
            GenericSliceResult::Raster(raster) => raster.layers.len(),
            GenericSliceResult::Vector(vector) => vector.layers.len(),
        }
    }
}

impl GenericSliceData {
    pub fn file(
        &self,
        progress: &Progress,
        config: &SliceConfig,
        preview_image: &RgbaImage,
        format: Format,
    ) -> DynSlicedFile {
        self.file_for(progress, config, preview_image, format, &GooTarget::default())
    }

    /// ORSA: wie [`Self::file`], .goo mit dem Kopf für den gewählten Drucker ([`GooTarget`]).
    pub fn file_for(
        &self,
        progress: &Progress,
        config: &SliceConfig,
        preview_image: &RgbaImage,
        format: Format,
        goo: &GooTarget,
    ) -> DynSlicedFile {
        match &self {
            GenericSliceData::Raster { data, voxels } => {
                progress.set_total(data.len() as u64);
                let format = format.as_raster().unwrap();
                let mut file: DynSlicedFile = if matches!(format, RasterFormat::Goo) {
                    let layers = util::encode_raster_layers::<goo_format::LayerEncoder, _, _>(
                        progress,
                        config,
                        data.par_iter(),
                    );
                    let mut file = goo_format::File::from_layers(config, layers);
                    goo.apply(&mut file.header);
                    Box::new(file)
                } else {
                    util::export_raster(progress, config, data.par_iter(), *voxels, format)
                };
                file.set_preview(preview_image);
                progress.set_finished();
                file
            }
            GenericSliceData::Vector { data } => {
                progress.set_total(1);
                progress.set_finished();

                let platform = config.platform_resolution.xy();
                let file = SvgFile::new(platform, data.clone());
                Box::new(file)
            }
        }
    }
}

impl From<RasterSliceResult> for GenericSliceResult {
    fn from(value: RasterSliceResult) -> Self {
        Self::Raster(value)
    }
}

impl From<VectorSliceResult> for GenericSliceResult {
    fn from(value: VectorSliceResult) -> Self {
        Self::Vector(value)
    }
}

#[cfg(test)]
mod tests {
    use common::{
        progress::Progress,
        serde::{DynamicSerializer, SliceDeserializer},
        slice::{SliceConfig, format::RasterFormat},
        units::{Milimeter, Milimeters},
    };
    use image::RgbaImage;
    use nalgebra::Vector3;
    use slicer::{
        geometry::{bounds::Bounds3D, mesh::Mesh},
        slicer::{Slicer, SlicerModel},
    };

    use super::GenericSliceData;
    use crate::core::{
        config::printers::{Printer, find_preset, goo_target},
        selected::SelectedPrinter,
    };

    /// Quader `size` (mm), XY mittig auf der Platte, unten z = 0.
    fn block(size: [f32; 3]) -> Mesh {
        let [x, y, z] = size;
        let vertices = [[0., 0., 0.], [1., 0., 0.], [1., 1., 0.], [0., 1., 0.], [0., 0., 1.], [1., 0., 1.], [1., 1., 1.], [0., 1., 1.]]
            .map(|[a, b, c]| Vector3::new((a - 0.5) * x, (b - 0.5) * y, c * z))
            .to_vec();
        let faces = vec![
            [0, 2, 1], [0, 3, 2], [4, 5, 6], [4, 6, 7], [0, 1, 5], [0, 5, 4],
            [2, 3, 7], [2, 7, 6], [0, 4, 7], [0, 7, 3], [1, 2, 6], [1, 6, 5],
        ];
        Mesh::new(vertices, faces)
    }

    /// Slicen für die Vorlage `brand`/`model` und als .goo schreiben und wieder einlesen.
    fn goo_for(brand: &str, model: &str) -> (goo_format::File, SliceConfig) {
        let (i, j) = find_preset(brand, model).unwrap();
        let printer = Printer::from(&asset_data::DEFAULT_PRINTERS[i].1[j]);
        let config = SliceConfig {
            platform_resolution: printer.resolution,
            platform_size: printer.volume,
            slice_height: Milimeters::new(0.05),
            ..Default::default()
        };
        let platform = config.platform_resolution.cast::<f32>();
        let size = config.platform_size.xy().map(|x| x.get::<Milimeter>());
        let mm_to_px = platform.component_div(&size).push(1.0);
        let offset = (platform / 2.0).push(-config.slice_height.get::<Milimeter>() / 2.0);
        let mut mesh = block([10.0, 8.0, 2.0]);
        crate::core::slice::runner::transform_mesh(&mut mesh, mm_to_px, offset);
        let bounds = Bounds3D::from_mesh(&mesh);
        let layers = Slicer::new(config.clone(), vec![SlicerModel { mesh, bounds, exposure: 255 }]).slice_raster();
        let voxels = layers.iter().map(|l| l.area).sum();

        let data = GenericSliceData::Raster { data: layers, voxels };
        let target = goo_target(SelectedPrinter::Preset(i, j));
        let file = data.file_for(&Progress::new(), &config, &RgbaImage::new(64, 64), RasterFormat::Goo.into(), &target);
        let mut ser = DynamicSerializer::new();
        file.serialize(&mut ser, &Progress::new());
        let bytes = ser.into_inner();
        let goo = goo_format::File::deserialize(&mut SliceDeserializer::new(&bytes)).unwrap();
        (goo, config)
    }

    fn printer_name(goo: &goo_format::File) -> (String, String) {
        let s = |x: &common::serde::SizedString<32>| x.to_string();
        (s(&goo.header.printer_name), s(&goo.header.printer_type))
    }

    /// Saturn 4 Ultra 16K: .goo ohne `per_layer_settings` (Firmware V1.5.7 bliebe sonst bei
    /// Z = 0.0), Druckername wie in SatelLite, Schicht-Z steigt bis Schichtzahl × Schichthöhe.
    #[test]
    fn saturn_16k_goo_without_per_layer_settings() {
        let (goo, config) = goo_for("Elegoo", "Saturn 4 Ultra 16K");
        assert!(!goo.header.per_layer_settings);
        let name = "ELEGOO Saturn 4 Ultra 16K".to_owned();
        assert_eq!(printer_name(&goo), (name.clone(), name));

        let n = goo.layers.len();
        assert_eq!(n, 40, "2 mm / 0,05 mm");
        assert_eq!(goo.header.layer_count as usize, n);
        let z: Vec<f32> = goo.layers.iter().map(|l| l.layer_position_z.raw()).collect();
        assert!(z.windows(2).all(|w| w[1] > w[0]), "{z:?}");
        assert!(z[0] > 0.0);
        let h = config.slice_height.raw();
        assert!((z[n - 1] - n as f32 * h).abs() < 1e-4, "{} != {}", z[n - 1], n as f32 * h);
    }

    /// Andere Drucker behalten den mslicer-Standard (`per_layer_settings = true`).
    #[test]
    fn other_printers_keep_per_layer_settings() {
        let (goo, _) = goo_for("Elegoo", "Mars 5 Ultra");
        assert!(goo.header.per_layer_settings);
        let name = "ELEGOO Mars 5 Ultra".to_owned();
        assert_eq!(printer_name(&goo), (name.clone(), name));

        // eigene Drucker und Projektwerte: ganz wie bisher
        let target = goo_target(SelectedPrinter::Project);
        assert!(target.per_layer_settings && target.printer_name.is_none());
        // Nicht-Elegoo-Vorlage: kein Name
        let (b, list) = asset_data::DEFAULT_PRINTERS.iter().enumerate().find(|(_, (b, _))| *b != "Elegoo").map(|(i, (b, l))| ((i, *b), l)).unwrap();
        assert!(!list.is_empty(), "{}", b.1);
        let target = goo_target(SelectedPrinter::Preset(b.0, 0));
        assert!(target.per_layer_settings && target.printer_name.is_none(), "{target:?}");
    }
}
