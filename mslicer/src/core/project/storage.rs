use std::{collections::HashMap, sync::Arc};

use anyhow::{Result, ensure};
use const_format::concatcp;
use nalgebra::Vector3;

use crate::core::project::{
    Collection, CollectionId, PostProcessing, Project, RenameState,
    model::{MeshUnit, Model},
};
use common::{
    progress::Progress,
    serde::{Deserializer, SerdeExt, Serializer},
    slice::SliceConfig,
};
use slicer::{
    geometry::mesh::{Mesh, MeshInner},
    post_process::{
        elephant_foot_fixer::ElephantFootFixer, variable_layer_height::VariableLayerHeight,
    },
};

/// Project format version. Value should be incremented whenever the save format
/// changes, even in development so anyone using the dev/prerelease versions
/// don't ruin their projects.
///
/// - v16 (v0.10.0) — Added project notes and an ignored section with info about
///   the format in ASCII.
/// - v15 (v0.10.0) — Store first layers and transition layers as either a layer
///   count or a united distance.
/// - v14 (v0.10.0) — Separate XY and Z supersample antialiasing parameters. You
///   might not always want 3DAA or the (honestly slight) performance impact.
/// - v13 (v0.10.0) — Merge exposure config lift and retract distances. Since
///   these values really should always be the same.
/// - v12 (v0.9.0) — Store mesh units.
/// - v11 (v0.9.0) — Customizable variable layer height similarity threshold.
/// - v10 (v0.9.0) — Added variable layer height post processor.
/// - v9 (v0.8.0) — Added collections.
/// - v8 (v0.8.0) — Added exposure remapping curve to slice config.
/// - v7 (v0.7.0) — Added exposure delay option to exposure config.
/// - v6 (v0.7.0) — Store SliceMode (raster / vector) instead of the specific
///   Format to save to. Since slicing and encoding are now separated.
/// - v5 (v0.7.0) — Replaced the (inaccurate and incredibly slow) blur based
///   anti aliasing with a super sampling approach.
/// - v4 (v0.6.0) — Added relative exposure value to models.
/// - v3 (v0.6.0) — Added the PWM value to SliceConfig -> ExposureConfig.
/// - v2 (v0.5.0) — A complete rewrite using a custom serilizer/deserilizer
///   because of the bincode drama...
const VERSION: u16 = 16;
/// mslicer-ai: Kennung des optionalen Abschnitts (gewähltes Harzprofil) am Dateiende.
const MSAI_MAGIC: &[u8] = b"MSAI-RESIN";
/// mslicer-ai: Kennung des optionalen Abschnitts mit der Session-ID des Claude-Chats
/// (gleiche Länge wie [`MSAI_MAGIC`], damit ältere Builds ihn sauber überspringen).
const MSAI_CHAT_MAGIC: &[u8] = b"MSAI-CHATS";
/// mslicer-ai: Abschnitt mit den Sichtflächen der Modelle (Regionen aus Dreiecks-Indizes, siehe
/// [`crate::core::visible_faces::encode`]). Steht als letzter Abschnitt in der Datei, damit
/// ältere Builds (die bei unbekannter Kennung aufhören zu lesen) die anderen noch finden.
const MSAI_VISIBLE_MAGIC: &[u8] = b"MSAI-VISFC";
/// ORSA: Abschnitt mit den Stützen der Modelle (`SupportSet` der Engine samt Rahmen, JSON, siehe
/// [`crate::core::project::supports::encode`]). Steht hinter den Sichtflächen als letzter
/// Abschnitt: ältere Builds hören dort auf zu lesen und laden alles andere wie bisher.
const MSAI_SUPPORTS_MAGIC: &[u8] = b"MSAI-SUPRT";
/// ORSA: Abschnitt mit den Löchern der Modelle (Liste, ungebohrtes Original, Herkunft der
/// Dreiecke; siehe [`crate::core::project::holes::encode`]). Das Netz im Hauptteil ist das
/// gebohrte – ältere Builds zeigen und slicen die Löcher also weiter, nur entfernen können sie
/// sie nicht. Steht als letzter Abschnitt (ältere Builds hören dort auf zu lesen).
const MSAI_HOLES_MAGIC: &[u8] = b"MSAI-HOLES";
/// ORSA: Abschnitt mit den Werkzeugteilen (Kalibrier-Testkörper, Tankreinigungs-Griff; JSON
/// `[{"model":0,"kind":"tank_grip"}]`, siehe [`encode_tool_parts`]). Steht als letzter Abschnitt
/// (ältere Builds hören dort auf zu lesen und laden die Teile als gewöhnliche Modelle).
const MSAI_TOOLS_MAGIC: &[u8] = b"MSAI-TOOLS";
const DESCRIPTION: &str = concatcp!(
    "Saved by mslicer v",
    crate::VERSION,
    " (https://mslicer.com)"
);

struct ModelInfo {
    mesh: u32,
    collection: Option<CollectionId>,

    name: String,
    unit: MeshUnit,
    color: Vector3<f32>,
    exposure: u8,
    hidden: bool,

    position: Vector3<f32>,
    scale: Vector3<f32>,
    rotation: Vector3<f32>,
}

impl ModelInfo {
    pub fn new(mesh: u32, model: &Model) -> Self {
        Self {
            mesh,
            collection: model.collection,
            name: model.name.to_owned(),
            unit: model.unit,
            color: model.color.into(),
            exposure: model.exposure,
            hidden: model.hidden,
            position: model.mesh.position(),
            scale: model.mesh.scale(),
            rotation: model.mesh.rotation(),
        }
    }

    pub fn into_model(self, inner: Arc<MeshInner>) -> Model {
        let mut mesh = Mesh::from_inner(inner);
        mesh.set_position_unchecked(self.position);
        mesh.set_scale_unchecked(self.scale);
        mesh.set_rotation_unchecked(self.rotation);
        mesh.update_transformation_matrix();

        Model::from_mesh(mesh)
            .with_name(self.name)
            .with_color(self.color.into())
            .with_exposure(self.exposure)
            .with_hidden(self.hidden)
            .with_collection(self.collection)
            .with_unit(self.unit)
    }

    pub fn serialize<T: Serializer>(&self, ser: &mut T) {
        // Mesh reference
        ser.write_u32_be(self.mesh);

        // Model properties
        if let Some(collection) = self.collection {
            ser.write_bool(true);
            ser.write_u32_be(collection.raw());
        } else {
            ser.write_bool(false);
        }

        ser.write_u32_be(self.name.len() as u32);
        ser.write_bytes(self.name.as_bytes());
        self.unit.serialize(ser);
        Vector3::from(self.color).serialize(ser);
        ser.write_u8(self.exposure);
        ser.write_bool(self.hidden);

        // Mesh properties
        self.position.serialize(ser);
        self.scale.serialize(ser);
        self.rotation.serialize(ser);
    }

    pub fn deserialize<T: Deserializer>(des: &mut T, version: u16) -> Self {
        Self {
            mesh: des.read_u32_be(),
            collection: if version < 9 {
                None
            } else {
                des.read_bool()
                    .then(|| CollectionId::from_raw(des.read_u32_be()))
            },
            name: {
                let name_len = des.read_u32_be();
                let data = des.read_bytes(name_len as usize);
                String::from_utf8_lossy(&data).into_owned()
            },
            unit: if version < 12 {
                MeshUnit::Millimeters
            } else {
                MeshUnit::deserialize(des)
            },
            color: Vector3::<f32>::deserialize(des),
            exposure: if version < 4 { 255 } else { des.read_u8() },
            hidden: des.read_bool(),
            position: Vector3::<f32>::deserialize(des),
            scale: Vector3::<f32>::deserialize(des),
            rotation: Vector3::<f32>::deserialize(des),
        }
    }
}

impl Project {
    pub fn serialize<T: Serializer>(&self, ser: &mut T, progress: Progress) {
        ser.write_u16_be(VERSION);

        ser.write_u32_be(DESCRIPTION.len() as u32);
        ser.write_bytes(DESCRIPTION.as_bytes());

        ser.write_u32_be(self.notes.len() as u32);
        ser.write_bytes(self.notes.as_bytes());

        self.slice_config.serialize(ser);
        self.post_processing.serialize(ser);

        let mut total = 0;
        let mut map = HashMap::new();
        let mut meshes = Vec::new();

        ser.write_u32_be(self.models.len() as u32);
        for model in self.models.iter() {
            let id = model.mesh.mesh_id();
            let mesh = match map.get(&id) {
                Some(mesh) => *mesh,
                None => {
                    let mesh = map.len() as u32;
                    meshes.push(model.mesh.inner().clone());
                    total += model.mesh.vertex_count() + model.mesh.face_count();
                    map.insert(id, mesh);
                    mesh
                }
            };

            let info = ModelInfo::new(mesh, model);
            info.serialize(ser);
        }

        progress.set_total(total as u64);
        ser.write_u32_be(meshes.len() as u32);
        (meshes.iter()).for_each(|mesh| serialize_mesh_inner(ser, mesh, &progress));

        ser.write_u32_be(self.collections.len() as u32);
        self.collections.iter().for_each(|c| c.serialize(ser));

        // mslicer-ai: optionaler Abschnitt am Ende (ohne Versionssprung; ältere mslicer ignorieren ihn)
        if let Some(resin) = &self.resin {
            ser.write_bytes(MSAI_MAGIC);
            ser.write_u32_be(resin.len() as u32);
            ser.write_bytes(resin.as_bytes());
        }
        if let Some(session) = &self.assistant.session_id {
            ser.write_bytes(MSAI_CHAT_MAGIC);
            ser.write_u32_be(session.len() as u32);
            ser.write_bytes(session.as_bytes());
        }
        let visible: Vec<(u32, &[Vec<u32>])> = (self.models.iter().enumerate())
            .filter(|(_, m)| !m.visible_faces.is_empty())
            .map(|(i, m)| (i as u32, m.visible_faces.as_slice()))
            .collect();
        if !visible.is_empty() {
            let bytes = crate::core::visible_faces::encode(&visible);
            ser.write_bytes(MSAI_VISIBLE_MAGIC);
            ser.write_u32_be(bytes.len() as u32);
            ser.write_bytes(&bytes);
        }
        if let Some(bytes) = crate::core::project::supports::encode(&self.models) {
            ser.write_bytes(MSAI_SUPPORTS_MAGIC);
            ser.write_u32_be(bytes.len() as u32);
            ser.write_bytes(&bytes);
        }
        if let Some(bytes) = crate::core::project::holes::encode(&self.models) {
            ser.write_bytes(MSAI_HOLES_MAGIC);
            ser.write_u32_be(bytes.len() as u32);
            ser.write_bytes(&bytes);
        }
        if let Some(bytes) = encode_tool_parts(&self.models) {
            ser.write_bytes(MSAI_TOOLS_MAGIC);
            ser.write_u32_be(bytes.len() as u32);
            ser.write_bytes(&bytes);
        }
        progress.set_finished();
    }

    pub fn deserialize<T: Deserializer>(des: &mut T, progress: Progress) -> Result<Self> {
        let version = des.read_u16_be();
        ensure!(
            (2..=VERSION).contains(&version),
            tr!("Save version not supported.")
        );

        let notes = if version >= 16 {
            let description_len = des.read_u32_be() as usize;
            des.advance_by(description_len);

            let notes_len = des.read_u32_be() as usize;
            String::from_utf8_lossy(&des.read_bytes(notes_len)).into_owned()
        } else {
            String::new()
        };

        let slice_config = SliceConfig::deserialize(des, version)?;
        let post_processing = PostProcessing::deserialize(des, version);

        let models = des.read_u32_be();
        let models = (0..models)
            .map(|_| ModelInfo::deserialize(des, version))
            .collect::<Vec<_>>();

        let meshes = des.read_u32_be();
        progress.set_total((des.size() - des.pos()) as u64);
        let meshes = (0..meshes)
            .map(|_| Arc::new(deserialize_mesh_inner(des, &progress)))
            .collect::<Vec<_>>();

        let mut models: Vec<Model> = (models.into_iter())
            .map(|x| {
                let mesh = meshes[x.mesh as usize].clone();
                x.into_model(mesh)
            })
            .collect();

        let collections = (0..des.read_u32_be())
            .map(|_| Collection::deserialize(des))
            .collect::<Vec<_>>();

        // kinda jank but it's whatever
        if let Some(max_id) = collections.iter().map(|x| x.id.raw()).max() {
            CollectionId::bump_past(max_id);
        }

        // mslicer-ai: optionale Abschnitte am Dateiende (Harzprofil, Chat-Session)
        let mut resin = None;
        let mut session_id = None;
        while des.size().saturating_sub(des.pos()) >= MSAI_MAGIC.len() + 4 {
            let magic = des.read_bytes(MSAI_MAGIC.len()).into_owned();
            if magic == MSAI_VISIBLE_MAGIC {
                let len = des.read_u32_be() as usize;
                let bytes = des.read_bytes(len).into_owned();
                for (index, regions) in crate::core::visible_faces::decode(&bytes) {
                    if let Some(model) = models.get_mut(index as usize) {
                        let count = model.mesh.face_count();
                        model.visible_faces = crate::core::visible_faces::sanitize(regions, count);
                    }
                }
                continue;
            }
            if magic == MSAI_SUPPORTS_MAGIC {
                let len = des.read_u32_be() as usize;
                let bytes = des.read_bytes(len).into_owned();
                for entry in crate::core::project::supports::decode(&bytes) {
                    if let Some(model) = models.get_mut(entry.model as usize) {
                        model.supports.replace(entry.set, entry.frame, entry.origin, &model.mesh);
                    }
                }
                continue;
            }
            if magic == MSAI_TOOLS_MAGIC {
                let len = des.read_u32_be() as usize;
                let bytes = des.read_bytes(len).into_owned();
                decode_tool_parts(&bytes, &mut models);
                continue;
            }
            if magic == MSAI_HOLES_MAGIC {
                let len = des.read_u32_be() as usize;
                let bytes = des.read_bytes(len).into_owned();
                crate::core::project::holes::decode(&bytes, &mut models);
                continue;
            }
            let target = if magic == MSAI_MAGIC {
                &mut resin
            } else if magic == MSAI_CHAT_MAGIC {
                &mut session_id
            } else {
                break;
            };
            let len = des.read_u32_be() as usize;
            *target = Some(String::from_utf8_lossy(&des.read_bytes(len)).into_owned());
        }

        progress.set_finished();
        Ok(Self {
            path: None,
            notes,
            resin,
            assistant: super::AssistantSession::with_session_id(session_id),
            slice_config,
            support_config: Default::default(),
            post_processing,
            models,
            collections,
        })
    }
}

/// ORSA: Werkzeugteile als JSON (`None`: keine).
fn encode_tool_parts(models: &[Model]) -> Option<Vec<u8>> {
    let list: Vec<serde_json::Value> = (models.iter().enumerate())
        .filter_map(|(i, m)| Some(serde_json::json!({"model": i, "kind": m.tool_part?.key()})))
        .collect();
    (!list.is_empty()).then(|| serde_json::to_vec(&list).unwrap_or_default())
}

/// ORSA: Gegenstück zu [`encode_tool_parts`]; unbekannte Arten und Indizes werden übergangen.
fn decode_tool_parts(bytes: &[u8], models: &mut [Model]) {
    let Ok(list) = serde_json::from_slice::<Vec<serde_json::Value>>(bytes) else { return };
    for entry in list {
        let index = entry["model"].as_u64().map(|i| i as usize);
        let kind = entry["kind"].as_str().and_then(crate::core::project::model::ToolPart::from_key);
        if let (Some(index), Some(kind)) = (index, kind)
            && let Some(model) = models.get_mut(index)
        {
            model.tool_part = Some(kind);
        }
    }
}

impl Collection {
    pub fn serialize<T: Serializer>(&self, ser: &mut T) {
        ser.write_u32_be(self.id.raw());
        ser.write_u32_be(self.name.len() as u32);
        ser.write_bytes(self.name.as_bytes());
        ser.write_bool(self.collapsed);
    }

    pub fn deserialize<T: Deserializer>(des: &mut T) -> Self {
        Self {
            id: CollectionId::from_raw(des.read_u32_be()),
            name: {
                let len = des.read_u32_be();
                let data = des.read_bytes(len as usize);
                String::from_utf8_lossy(&data).into_owned()
            },
            collapsed: des.read_bool(),
            rename: RenameState::None,
        }
    }
}

impl PostProcessing {
    pub fn serialize<T: Serializer>(&self, ser: &mut T) {
        self.variable_layer_height.serialize(ser);
        self.elephant_foot_fixer.serialize(ser);
    }

    pub fn deserialize<T: Deserializer>(des: &mut T, version: u16) -> Self {
        (version < 5).then(|| des.advance_by(5));
        Self {
            variable_layer_height: if version < 10 {
                Default::default()
            } else {
                VariableLayerHeight::deserialize(des, version)
            },
            elephant_foot_fixer: ElephantFootFixer::deserialize(des),
        }
    }
}

fn serialize_mesh_inner<T: Serializer>(ser: &mut T, mesh: &Arc<MeshInner>, progress: &Progress) {
    ser.write_u32_be(mesh.vertices.len() as u32);
    for vert in mesh.vertices.iter() {
        vert.serialize(ser);
        progress.add_complete(1);
    }

    ser.write_u32_be(mesh.faces.len() as u32);
    for face in mesh.faces.iter() {
        ser.write_u32_be(face[0]);
        ser.write_u32_be(face[1]);
        ser.write_u32_be(face[2]);
        progress.add_complete(3);
    }
}

fn deserialize_mesh_inner<T: Deserializer>(des: &mut T, progress: &Progress) -> MeshInner {
    let verts = des.read_u32_be();
    let verts = (0..verts)
        .map(|_| Vector3::<f32>::deserialize(des))
        .inspect(|_| progress.add_complete(4 * 3))
        .collect::<Vec<_>>();

    let faces = des.read_u32_be();
    let faces = (0..faces)
        .map(|_| [des.read_u32_be(), des.read_u32_be(), des.read_u32_be()])
        .inspect(|_| progress.add_complete(4 * 3))
        .collect::<Vec<_>>();

    MeshInner {
        vertices: verts.into_boxed_slice(),
        faces: faces.into_boxed_slice(),
    }
}

#[cfg(test)]
mod msai_tests {
    use super::*;
    use common::serde::{DynamicSerializer, SliceDeserializer};

    #[test]
    fn resin_roundtrip_and_old_files() {
        for resin in [None, Some("elegoo-grey-standard-1-0".to_string())] {
            let project = Project { resin: resin.clone(), ..Default::default() };
            let mut ser = DynamicSerializer::new();
            project.serialize(&mut ser, Progress::new());
            let bytes = ser.into_inner();
            let mut des = SliceDeserializer::new(&bytes);
            let back = Project::deserialize(&mut des, Progress::new()).unwrap();
            assert_eq!(back.resin, resin);
        }
    }

    /// Sichtflächen überstehen Speichern/Laden; Dateien ohne Abschnitt laden wie bisher.
    #[test]
    fn visible_faces_roundtrip() {
        let verts = vec![
            Vector3::new(0.0, 0.0, 0.0),
            Vector3::new(1.0, 0.0, 0.0),
            Vector3::new(0.0, 1.0, 0.0),
            Vector3::new(0.0, 0.0, 1.0),
        ];
        let faces = vec![[0, 2, 1], [0, 1, 3], [1, 2, 3], [0, 3, 2]];
        let mut a = Model::from_mesh(Mesh::new(verts.clone(), faces.clone())).with_name("A".into());
        a.visible_faces = vec![vec![1], vec![2, 3]];
        let b = Model::from_mesh(Mesh::new(verts, faces)).with_name("B".into());
        let project = Project {
            resin: Some("harz".into()),
            models: vec![b, a],
            ..Default::default()
        };
        let mut ser = DynamicSerializer::new();
        project.serialize(&mut ser, Progress::new());
        let bytes = ser.into_inner();
        let back = Project::deserialize(&mut SliceDeserializer::new(&bytes), Progress::new()).unwrap();
        assert!(back.models[0].visible_faces.is_empty());
        assert_eq!(back.models[1].visible_faces, vec![vec![1], vec![2, 3]]);
        assert_eq!(back.resin.as_deref(), Some("harz"));
    }

    /// Werkzeugteile überstehen Speichern/Laden (auch zusammen mit Sichtflächen davor);
    /// unbekannte Arten werden übergangen.
    #[test]
    fn tool_parts_roundtrip() {
        use crate::core::project::model::ToolPart;
        let verts = vec![
            Vector3::new(0.0, 0.0, 0.0),
            Vector3::new(1.0, 0.0, 0.0),
            Vector3::new(0.0, 1.0, 0.0),
            Vector3::new(0.0, 0.0, 1.0),
        ];
        let faces = vec![[0, 2, 1], [0, 1, 3], [1, 2, 3], [0, 3, 2]];
        let mesh = || Mesh::new(verts.clone(), faces.clone());
        let mut plain = Model::from_mesh(mesh());
        plain.visible_faces = vec![vec![1]];
        let models = vec![
            plain,
            Model::from_mesh(mesh()).with_tool_part(ToolPart::TankGrip),
            Model::from_mesh(mesh()).with_tool_part(ToolPart::CalibrationBody),
        ];
        let project = Project { models, ..Default::default() };
        let mut ser = DynamicSerializer::new();
        project.serialize(&mut ser, Progress::new());
        let bytes = ser.into_inner();
        let back = Project::deserialize(&mut SliceDeserializer::new(&bytes), Progress::new()).unwrap();
        let kinds: Vec<_> = back.models.iter().map(|m| m.tool_part).collect();
        assert_eq!(kinds, vec![None, Some(ToolPart::TankGrip), Some(ToolPart::CalibrationBody)]);
        assert_eq!(back.models[0].visible_faces, vec![vec![1]]);

        let mut models = vec![Model::from_mesh(mesh())];
        decode_tool_parts(br#"[{"model":0,"kind":"future_thing"},{"model":5,"kind":"tank_grip"}]"#, &mut models);
        assert_eq!(models[0].tool_part, None);
    }

    #[test]
    fn chat_session_roundtrip() {
        for (resin, session) in [
            (None, None),
            (None, Some("2f0c5a4e-session")),
            (Some("elegoo-grey-standard-1-0"), Some("2f0c5a4e-session")),
        ] {
            let project = Project {
                resin: resin.map(str::to_string),
                assistant: crate::core::project::AssistantSession::with_session_id(
                    session.map(str::to_string),
                ),
                ..Default::default()
            };
            let mut ser = DynamicSerializer::new();
            project.serialize(&mut ser, Progress::new());
            let bytes = ser.into_inner();
            let mut des = SliceDeserializer::new(&bytes);
            let back = Project::deserialize(&mut des, Progress::new()).unwrap();
            assert_eq!(back.resin.as_deref(), resin);
            assert_eq!(back.assistant.session_id.as_deref(), session);
            assert_ne!(back.assistant.token(), project.assistant.token());
        }
    }
}
