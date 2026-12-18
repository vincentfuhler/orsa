//! 3MF (3D Manufacturing Format) – Lesen nach der Core-Spezifikation, Schreiben minimal.
//!
//! Gelesen wird: das ZIP-Paket, das Wurzelmodell (über `_rels/.rels`, sonst
//! `3D/3dmodel.model`), `<resources><object><mesh>` mit `<vertices>`/`<triangles>`,
//! `<components>` (auch per `p:path` aus der Production-Erweiterung in andere Modelldateien des
//! Pakets) und `<build><item objectid transform>`. Transformationen (3×4-Matrizen) und die
//! Einheit des Wurzelmodells werden angewendet, das Ergebnis ist immer in Millimetern.
//! Materialien, Farben und alle anderen Erweiterungen werden ignoriert.
//!
//! Element- und Attributnamen werden über ihren Namensraum erkannt, nicht über das Präfix:
//! Kern-Elemente sind die im Core-Namensraum (oder ganz ohne Namensraum, wie es manche
//! Exporter schreiben); Elemente anderer Erweiterungen (z. B. `s:vertex` der Slice-Erweiterung)
//! werden übersprungen.

use std::{
    collections::{HashMap, HashSet, VecDeque},
    io::{Cursor, Read, Write},
};

use anyhow::{Context, Result, bail};
use common::{
    progress::Progress,
    serde::{Deserializer, Serializer},
};
use nalgebra::{Matrix4, Vector3, Vector4};
use quick_xml::{
    events::{BytesStart, Event},
    name::{Namespace, ResolveResult},
    reader::NsReader,
};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

use crate::{Mesh, NamedMesh};

const CORE_NS: &[u8] = b"http://schemas.microsoft.com/3dmanufacturing/core/2015/02";
const MODEL_REL_TYPE: &str = "http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel";
const DEFAULT_MODEL: &str = "3D/3dmodel.model";
/// Schutz gegen zyklische oder absurd tiefe Komponenten-Verschachtelung.
const MAX_DEPTH: usize = 64;

/// Alle Bauteile (`<build><item>`) zu einem Netz zusammengeführt.
pub fn parse<T: Deserializer>(des: &mut T, progress: &Progress) -> Result<Mesh> {
    Ok(merge(parse_parts(des, progress)?))
}

/// Jedes `<build><item>` als eigenes Netz (in Millimetern, Transformationen angewendet).
pub fn parse_parts<T: Deserializer>(des: &mut T, progress: &Progress) -> Result<Vec<NamedMesh>> {
    let bytes = read_all(des, progress);
    parse_package(&bytes)
}

pub fn merge(parts: Vec<NamedMesh>) -> Mesh {
    if parts.len() == 1 {
        return parts.into_iter().next().unwrap().mesh;
    }
    let (mut verts, mut faces) = (Vec::new(), Vec::new());
    for part in parts {
        let offset = verts.len() as u32;
        verts.extend_from_slice(&part.mesh.verts);
        faces.extend(part.mesh.faces.iter().map(|f| f.map(|i| i + offset)));
    }
    Mesh {
        verts: verts.into_boxed_slice(),
        faces: faces.into_boxed_slice(),
    }
}

fn read_all<T: Deserializer>(des: &mut T, progress: &Progress) -> Vec<u8> {
    let size = des.size();
    progress.set_total(size as u64);
    des.jump_to(0);
    let mut bytes = Vec::with_capacity(size);
    while bytes.len() < size {
        let chunk = des.read_bytes((size - bytes.len()).min(1 << 20));
        if chunk.is_empty() {
            break;
        }
        bytes.extend_from_slice(&chunk);
        progress.set_complete(bytes.len() as u64);
    }
    bytes
}

pub fn parse_package(bytes: &[u8]) -> Result<Vec<NamedMesh>> {
    let mut package = Package::open(bytes)?;
    let root = package.root_model_path()?;

    // Alle referenzierten Modelldateien vorab laden (Breitensuche über p:path).
    let mut models: HashMap<String, Model> = HashMap::new();
    let mut queue = VecDeque::from([root.clone()]);
    let mut seen = HashSet::from([root.clone()]);
    while let Some(path) = queue.pop_front() {
        let data = package
            .read(&path)
            .with_context(|| format!("3MF: model part {path} missing"))?;
        let model = Model::parse(&data).with_context(|| format!("3MF: reading {path}"))?;
        let refs = (model.objects.values().flat_map(|o| &o.components))
            .chain(&model.build)
            .filter_map(|r| r.path.clone());
        for path in refs {
            if seen.insert(path.clone()) {
                queue.push_back(path);
            }
        }
        models.insert(path, model);
    }

    let root_model = &models[&root];
    let scale = root_model.unit_scale;
    let unit = Matrix4::new_scaling(scale);

    let mut parts = Vec::new();
    for item in &root_model.build {
        let file = item.path.as_deref().unwrap_or(&root);
        let mut builder = Builder::default();
        instantiate(
            &models,
            file,
            item.object,
            unit * item.transform,
            0,
            &mut builder,
        )?;
        if builder.faces.is_empty() {
            continue;
        }
        let name = models
            .get(file)
            .and_then(|m| m.objects.get(&item.object))
            .and_then(|o| o.name.clone());
        parts.push(NamedMesh {
            name,
            mesh: builder.finish(),
        });
    }

    if parts.is_empty() {
        bail!("3MF: no printable geometry found (empty build or only support objects)");
    }
    Ok(parts)
}

#[derive(Default)]
struct Builder {
    verts: Vec<Vector3<f32>>,
    faces: Vec<[u32; 3]>,
}

impl Builder {
    fn finish(self) -> Mesh {
        Mesh {
            verts: self.verts.into_boxed_slice(),
            faces: self.faces.into_boxed_slice(),
        }
    }
}

/// `transform` bildet Objektkoordinaten auf Weltkoordinaten (Spaltenvektor-Konvention) ab.
fn instantiate(
    models: &HashMap<String, Model>,
    file: &str,
    id: u32,
    transform: Matrix4<f64>,
    depth: usize,
    out: &mut Builder,
) -> Result<()> {
    if depth > MAX_DEPTH {
        bail!("3MF: components nested deeper than {MAX_DEPTH} levels (cycle?)");
    }
    let model = models
        .get(file)
        .with_context(|| format!("3MF: model part {file} missing"))?;
    let object = (model.objects.get(&id))
        .with_context(|| format!("3MF: object {id} not found in {file}"))?;
    if !object.kind.printable() {
        return Ok(());
    }

    if !object.faces.is_empty() {
        let offset = out.verts.len() as u32;
        let vcount = object.verts.len() as u32;
        out.verts.extend(object.verts.iter().map(|v| {
            let p = transform * Vector4::new(v.x as f64, v.y as f64, v.z as f64, 1.0);
            Vector3::new(p.x as f32, p.y as f32, p.z as f32)
        }));
        // Spiegelnde Transformation: Umlaufsinn umdrehen, damit Normalen außen bleiben.
        let mirrored = transform.fixed_view::<3, 3>(0, 0).determinant() < 0.0;
        for &[a, b, c] in &object.faces {
            if a >= vcount || b >= vcount || c >= vcount {
                bail!("3MF: triangle references missing vertex in object {id} ({file})");
            }
            out.faces.push(match mirrored {
                true => [a + offset, c + offset, b + offset],
                false => [a + offset, b + offset, c + offset],
            });
        }
    }

    for component in &object.components {
        let child_file = component.path.as_deref().unwrap_or(file);
        let child = transform * component.transform;
        instantiate(models, child_file, component.object, child, depth + 1, out)?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Paket (ZIP + OPC-Beziehungen)
// ---------------------------------------------------------------------------------------------

struct Package<'a> {
    zip: ZipArchive<Cursor<&'a [u8]>>,
}

impl<'a> Package<'a> {
    fn open(bytes: &'a [u8]) -> Result<Self> {
        let zip = ZipArchive::new(Cursor::new(bytes)).context("3MF: not a valid ZIP package")?;
        Ok(Self { zip })
    }

    /// Findet den Teil per exaktem Namen, prozent-dekodiert oder ohne Groß-/Kleinschreibung
    /// (OPC-Teilnamen sind nicht case-sensitiv).
    fn resolve(&self, path: &str) -> Option<String> {
        let path = path.trim_start_matches('/');
        let decoded = percent_decode(path);
        let names: Vec<&str> = self.zip.file_names().collect();
        for candidate in [path, decoded.as_str()] {
            if let Some(name) = names
                .iter()
                .find(|n| n.trim_start_matches('/') == candidate)
            {
                return Some(name.to_string());
            }
        }
        names
            .iter()
            .find(|n| {
                let n = n.trim_start_matches('/');
                n.eq_ignore_ascii_case(path) || n.eq_ignore_ascii_case(&decoded)
            })
            .map(|n| n.to_string())
    }

    fn read(&mut self, path: &str) -> Option<Vec<u8>> {
        let name = self.resolve(path)?;
        let mut file = self.zip.by_name(&name).ok()?;
        let mut data = Vec::with_capacity(file.size() as usize);
        file.read_to_end(&mut data).ok()?;
        Some(data)
    }

    /// Pfad (ohne führenden `/`) des Wurzelmodells – als Schlüssel für alle weiteren Verweise
    /// normalisiert wie `p:path`-Werte.
    fn root_model_path(&mut self) -> Result<String> {
        if let Some(rels) = self.read("_rels/.rels")
            && let Some(target) = model_relationship(&rels)
            && self.resolve(&target).is_some()
        {
            return Ok(normalize_part(&target));
        }
        if self.resolve(DEFAULT_MODEL).is_some() {
            return Ok(DEFAULT_MODEL.into());
        }
        // Letzter Ausweg: irgendeine .model-Datei, bevorzugt unter 3D/
        let mut models: Vec<String> = (self.zip.file_names())
            .filter(|n| n.to_ascii_lowercase().ends_with(".model"))
            .map(normalize_part)
            .collect();
        models.sort_by_key(|n| (!n.to_ascii_lowercase().starts_with("3d/"), n.len()));
        models
            .into_iter()
            .next()
            .context("3MF: package contains no 3D model")
    }
}

fn normalize_part(path: &str) -> String {
    percent_decode(path.trim().trim_start_matches('/'))
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3])
            && let Ok(byte) = u8::from_str_radix(hex, 16)
        {
            out.push(byte);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_owned())
}

fn model_relationship(rels: &[u8]) -> Option<String> {
    let mut reader = NsReader::from_reader(rels);
    reader.config_mut().trim_text(true);
    loop {
        match reader.read_event().ok()? {
            Event::Start(e) | Event::Empty(e) if e.local_name().as_ref() == b"Relationship" => {
                let target = attr(&e, b"Target");
                let kind = attr(&e, b"Type");
                if let (Some(target), Some(kind)) = (target, kind)
                    && kind.trim() == MODEL_REL_TYPE
                {
                    return Some(target);
                }
            }
            Event::Eof => return None,
            _ => {}
        }
    }
}

fn attr(e: &BytesStart, local: &[u8]) -> Option<String> {
    e.attributes()
        .flatten()
        .find(|a| a.key.local_name().as_ref() == local)
        .and_then(|a| a.unescape_value().ok().map(|v| v.into_owned()))
}

// ---------------------------------------------------------------------------------------------
// Modelldatei
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ObjectKind {
    Model,
    SolidSupport,
    Support,
    Surface,
    Other,
}

impl ObjectKind {
    fn parse(s: &str) -> Self {
        match s.trim() {
            "solidsupport" => Self::SolidSupport,
            "support" => Self::Support,
            "surface" => Self::Surface,
            "other" => Self::Other,
            _ => Self::Model,
        }
    }

    /// Stützen anderer Slicer und `other` (laut Spezifikation nicht zu drucken) fallen weg;
    /// ORSA erzeugt eigene Stützen.
    fn printable(self) -> bool {
        matches!(self, Self::Model | Self::SolidSupport | Self::Surface)
    }
}

struct Reference {
    /// Modelldatei (normalisiert, ohne führenden `/`); `None` = dieselbe Datei.
    path: Option<String>,
    object: u32,
    /// 3MF-Matrix als Spaltenvektor-Transformation.
    transform: Matrix4<f64>,
}

struct Object {
    kind: ObjectKind,
    name: Option<String>,
    verts: Vec<Vector3<f32>>,
    faces: Vec<[u32; 3]>,
    components: Vec<Reference>,
}

struct Model {
    unit_scale: f64,
    objects: HashMap<u32, Object>,
    build: Vec<Reference>,
}

#[derive(PartialEq, Eq)]
enum Section {
    None,
    Resources,
    Build,
}

impl Model {
    fn parse(data: &[u8]) -> Result<Self> {
        let mut reader = NsReader::from_reader(data);
        reader.config_mut().trim_text(true);

        let mut model = Model {
            unit_scale: 1.0,
            objects: HashMap::new(),
            build: Vec::new(),
        };
        let mut section = Section::None;
        let mut current: Option<(u32, Object)> = None;

        loop {
            let (ns, event) = reader.read_resolved_event()?;
            let is_core = match ns {
                ResolveResult::Bound(Namespace(ns)) => ns == CORE_NS,
                ResolveResult::Unbound => true,
                ResolveResult::Unknown(_) => false,
            };
            match event {
                Event::Start(e) | Event::Empty(e) if is_core => match e.local_name().as_ref() {
                    b"model" => {
                        if let Some(unit) = attr(&e, b"unit") {
                            model.unit_scale = unit_scale(&unit)?;
                        }
                    }
                    b"resources" => section = Section::Resources,
                    b"build" => section = Section::Build,
                    b"object" if section == Section::Resources => {
                        let id = attr_u32(&e, b"id").context("3MF: object without id")?;
                        let object = Object {
                            kind: ObjectKind::parse(&attr(&e, b"type").unwrap_or_default()),
                            name: attr(&e, b"name").filter(|n| !n.trim().is_empty()),
                            verts: Vec::new(),
                            faces: Vec::new(),
                            components: Vec::new(),
                        };
                        if let Some((id, obj)) = current.replace((id, object)) {
                            model.objects.insert(id, obj);
                        }
                    }
                    b"vertex" => {
                        if let Some((_, object)) = &mut current {
                            object.verts.push(Vector3::new(
                                attr_f32(&e, b"x")?,
                                attr_f32(&e, b"y")?,
                                attr_f32(&e, b"z")?,
                            ));
                        }
                    }
                    b"triangle" => {
                        if let Some((_, object)) = &mut current {
                            let v = |k| attr_u32(&e, k).context("3MF: triangle index");
                            object.faces.push([v(b"v1")?, v(b"v2")?, v(b"v3")?]);
                        }
                    }
                    b"component" => {
                        if let Some((_, object)) = &mut current {
                            object.components.push(reference(&e)?);
                        }
                    }
                    b"item" if section == Section::Build => model.build.push(reference(&e)?),
                    _ => {}
                },
                Event::End(e) if is_core => match e.local_name().as_ref() {
                    b"object" => {
                        if let Some((id, obj)) = current.take() {
                            model.objects.insert(id, obj);
                        }
                    }
                    b"resources" | b"build" => section = Section::None,
                    _ => {}
                },
                Event::Eof => break,
                _ => {}
            }
        }
        if let Some((id, obj)) = current.take() {
            model.objects.insert(id, obj);
        }
        Ok(model)
    }
}

fn reference(e: &BytesStart) -> Result<Reference> {
    let object = attr_u32(e, b"objectid").context("3MF: reference without objectid")?;
    // `p:path` (Production-Erweiterung); Präfix egal, nur der lokale Name zählt.
    let path = attr(e, b"path")
        .filter(|p| !p.trim().is_empty())
        .map(|p| normalize_part(&p));
    let transform = match attr(e, b"transform") {
        Some(t) => parse_transform(&t)?,
        None => Matrix4::identity(),
    };
    Ok(Reference {
        path,
        object,
        transform,
    })
}

fn attr_u32(e: &BytesStart, key: &[u8]) -> Option<u32> {
    attr_raw(e, key)?.trim().parse().ok()
}

fn attr_f32(e: &BytesStart, key: &[u8]) -> Result<f32> {
    let value = attr_raw(e, key)
        .with_context(|| format!("3MF: vertex without {}", String::from_utf8_lossy(key)))?;
    value
        .trim()
        .parse()
        .with_context(|| format!("3MF: invalid number {value:?}"))
}

/// Attributwert ohne Entity-Auflösung (Zahlen enthalten keine Entities) – schneller.
fn attr_raw(e: &BytesStart, key: &[u8]) -> Option<String> {
    e.attributes()
        .flatten()
        .find(|a| a.key.local_name().as_ref() == key)
        .map(|a| String::from_utf8_lossy(&a.value).into_owned())
}

/// `m00 m01 m02 m10 m11 m12 m20 m21 m22 m30 m31 m32` (Zeilenvektor-Konvention, letzte Zeile
/// = Verschiebung) → Spaltenvektor-Matrix.
fn parse_transform(s: &str) -> Result<Matrix4<f64>> {
    let m: Vec<f64> = s
        .split_whitespace()
        .map(|x| x.parse::<f64>())
        .collect::<Result<_, _>>()
        .with_context(|| format!("3MF: invalid transform {s:?}"))?;
    if m.len() != 12 {
        bail!("3MF: transform needs 12 numbers, got {}", m.len());
    }
    #[rustfmt::skip]
    let matrix = Matrix4::new(
        m[0], m[3], m[6], m[9],
        m[1], m[4], m[7], m[10],
        m[2], m[5], m[8], m[11],
        0.0,  0.0,  0.0,  1.0,
    );
    Ok(matrix)
}

fn unit_scale(unit: &str) -> Result<f64> {
    Ok(match unit.trim() {
        "micron" => 0.001,
        "millimeter" | "" => 1.0,
        "centimeter" => 10.0,
        "inch" => 25.4,
        "foot" => 304.8,
        "meter" => 1000.0,
        other => bail!("3MF: unknown unit {other:?}"),
    })
}

// ---------------------------------------------------------------------------------------------
// Schreiben
// ---------------------------------------------------------------------------------------------

const CONTENT_TYPES: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="model" ContentType="application/vnd.ms-package.3dmanufacturing-3dmodel+xml"/></Types>
"#;

const RELS: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Target="/3D/3dmodel.model" Id="rel0" Type="http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel"/></Relationships>
"#;

pub fn serialize<T: Serializer>(ser: &mut T, progress: &Progress, mesh: &Mesh) {
    ser.write_bytes(&to_bytes(progress, mesh));
}

pub fn to_bytes(progress: &Progress, mesh: &Mesh) -> Vec<u8> {
    progress.set_total((mesh.verts.len() + mesh.faces.len()) as u64);
    let mut model = String::with_capacity(64 * (mesh.verts.len() + mesh.faces.len()) + 512);
    model.push_str(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<model unit=\"millimeter\" xml:lang=\"en-US\" \
         xmlns=\"http://schemas.microsoft.com/3dmanufacturing/core/2015/02\">\n \
         <metadata name=\"Application\">mslicer</metadata>\n <resources>\n  \
         <object id=\"1\" type=\"model\">\n   <mesh>\n    <vertices>\n",
    );
    for v in mesh.verts.iter() {
        model.push_str(&format!(
            "     <vertex x=\"{}\" y=\"{}\" z=\"{}\"/>\n",
            v.x, v.y, v.z
        ));
        progress.add_complete(1);
    }
    model.push_str("    </vertices>\n    <triangles>\n");
    for [a, b, c] in mesh.faces.iter() {
        model.push_str(&format!(
            "     <triangle v1=\"{a}\" v2=\"{b}\" v3=\"{c}\"/>\n"
        ));
        progress.add_complete(1);
    }
    model.push_str(
        "    </triangles>\n   </mesh>\n  </object>\n </resources>\n <build>\n  \
         <item objectid=\"1\"/>\n </build>\n</model>\n",
    );

    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    let files = [
        ("[Content_Types].xml", CONTENT_TYPES.as_bytes()),
        ("_rels/.rels", RELS.as_bytes()),
        ("3D/3dmodel.model", model.as_bytes()),
    ];
    for (name, data) in files {
        zip.start_file(name, options).expect("in-memory zip");
        zip.write_all(data).expect("in-memory zip");
    }
    zip.finish().expect("in-memory zip").into_inner()
}

#[cfg(test)]
mod tests {
    use super::*;
    use common::serde::SliceDeserializer;

    fn package(files: &[(&str, &str)]) -> Vec<u8> {
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        let options =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        for (name, data) in files {
            zip.start_file(*name, options).unwrap();
            zip.write_all(data.as_bytes()).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    const CUBE_MESH: &str = r#"<mesh><vertices>
        <vertex x="0" y="0" z="0"/><vertex x="1" y="0" z="0"/><vertex x="1" y="1" z="0"/>
        <vertex x="0" y="1" z="0"/><vertex x="0" y="0" z="1"/><vertex x="1" y="0" z="1"/>
        <vertex x="1" y="1" z="1"/><vertex x="0" y="1" z="1"/></vertices><triangles>
        <triangle v1="0" v2="2" v3="1"/><triangle v1="0" v2="3" v3="2"/>
        <triangle v1="4" v2="5" v3="6"/><triangle v1="4" v2="6" v3="7"/>
        <triangle v1="0" v2="1" v3="5"/><triangle v1="0" v2="5" v3="4"/>
        <triangle v1="1" v2="2" v3="6"/><triangle v1="1" v2="6" v3="5"/>
        <triangle v1="2" v2="3" v3="7"/><triangle v1="2" v2="7" v3="6"/>
        <triangle v1="3" v2="0" v3="4"/><triangle v1="3" v2="4" v3="7"/>
        </triangles></mesh>"#;

    fn cube_model(unit: &str, extra_resources: &str, build: &str) -> String {
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<model unit="{unit}" xml:lang="en-US" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02">
<resources><object id="1" type="model" name="Cube">{CUBE_MESH}</object>{extra_resources}</resources>
<build>{build}</build></model>"#
        )
    }

    const RELS_DEFAULT: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Target="/3D/3dmodel.model" Id="rel0" Type="http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel"/></Relationships>"#;

    fn bounds(mesh: &Mesh) -> (Vector3<f32>, Vector3<f32>) {
        let mut min = Vector3::repeat(f32::MAX);
        let mut max = Vector3::repeat(f32::MIN);
        for v in mesh.verts.iter() {
            min = min.inf(v);
            max = max.sup(v);
        }
        (min, max)
    }

    fn approx(a: Vector3<f32>, b: [f32; 3]) -> bool {
        (a - Vector3::from(b)).abs().max() < 1e-4
    }

    fn signed_volume(mesh: &Mesh) -> f32 {
        mesh.faces
            .iter()
            .map(|f| {
                let [a, b, c] = f.map(|i| mesh.verts[i as usize]);
                a.dot(&b.cross(&c)) / 6.0
            })
            .sum()
    }

    fn load(bytes: &[u8]) -> Mesh {
        let mut des = SliceDeserializer::new(bytes);
        parse(&mut des, &Progress::new()).unwrap()
    }

    #[test]
    fn cube() {
        let model = cube_model("millimeter", "", r#"<item objectid="1"/>"#);
        let bytes = package(&[("_rels/.rels", RELS_DEFAULT), ("3D/3dmodel.model", &model)]);
        let mesh = load(&bytes);
        assert_eq!(mesh.verts.len(), 8);
        assert_eq!(mesh.faces.len(), 12);
        let (min, max) = bounds(&mesh);
        assert!(approx(min, [0.0, 0.0, 0.0]) && approx(max, [1.0, 1.0, 1.0]));
        assert!((signed_volume(&mesh) - 1.0).abs() < 1e-5, "outward normals");
    }

    #[test]
    fn unit_centimeter_and_build_transform() {
        let build = r#"<item objectid="1" transform="2 0 0 0 1 0 0 0 1 5 0 0"/>"#;
        let model = cube_model("centimeter", "", build);
        let bytes = package(&[("_rels/.rels", RELS_DEFAULT), ("3D/3dmodel.model", &model)]);
        let (min, max) = bounds(&load(&bytes));
        // x: (0..2 + 5) cm = 50..70 mm
        assert!(approx(min, [50.0, 0.0, 0.0]), "{min:?}");
        assert!(approx(max, [70.0, 10.0, 10.0]), "{max:?}");
    }

    #[test]
    fn components_nested_transforms_and_mirror() {
        // Objekt 2 = zwei Würfel: einmal verschoben, einmal gespiegelt (x → -x).
        let extra = r#"<object id="2" type="model"><components>
            <component objectid="1" transform="1 0 0 0 1 0 0 0 1 10 0 0"/>
            <component objectid="1" transform="-1 0 0 0 1 0 0 0 1 0 0 0"/>
            </components></object>
            <object id="3" type="support">CUBE</object>"#
            .replace("CUBE", CUBE_MESH);
        let build =
            r#"<item objectid="2" transform="1 0 0 0 1 0 0 0 1 0 0 3"/><item objectid="3"/>"#;
        let model = cube_model("millimeter", &extra, build);
        let bytes = package(&[("_rels/.rels", RELS_DEFAULT), ("3D/3dmodel.model", &model)]);

        let mut des = SliceDeserializer::new(&bytes);
        let parts = parse_parts(&mut des, &Progress::new()).unwrap();
        assert_eq!(parts.len(), 1, "support object is skipped");
        let mesh = &parts[0].mesh;
        assert_eq!(mesh.faces.len(), 24);
        let (min, max) = bounds(mesh);
        assert!(approx(min, [-1.0, 0.0, 3.0]), "{min:?}");
        assert!(approx(max, [11.0, 1.0, 4.0]), "{max:?}");
        assert!(
            (signed_volume(mesh) - 2.0).abs() < 1e-4,
            "mirrored copy keeps outward normals"
        );
    }

    #[test]
    fn production_paths_prefixes_and_rels() {
        // Wurzelmodell unter anderem Namen (nur über .rels auffindbar), Kern-Namensraum mit
        // Präfix, Komponente in einer zweiten Modelldatei per p:path, Slice-Elemente ignoriert.
        let root = r#"<?xml version="1.0" encoding="UTF-8"?>
<c:model unit="millimeter" xmlns:c="http://schemas.microsoft.com/3dmanufacturing/core/2015/02"
  xmlns:p="http://schemas.microsoft.com/3dmanufacturing/production/2015/06"
  xmlns:s="http://schemas.microsoft.com/3dmanufacturing/slice/2015/07" requiredextensions="p">
 <c:resources>
  <s:slicestack id="9"><s:slice ztop="1"><s:vertices><s:vertex x="99" y="99"/></s:vertices></s:slice></s:slicestack>
  <c:object id="5" p:UUID="x"><c:components>
   <c:component p:path="/3D/Objects/part%201.model" objectid="1" transform="1 0 0 0 1 0 0 0 1 0 0 7"/>
  </c:components></c:object>
 </c:resources>
 <c:build><c:item objectid="5"/></c:build>
</c:model>"#;
        let part = cube_model("millimeter", "", "");
        let rels = RELS_DEFAULT.replace("/3D/3dmodel.model", "/3D/main.model");
        let bytes = package(&[
            ("_rels/.rels", &rels),
            ("3D/main.model", root),
            ("3D/Objects/part 1.model", &part),
        ]);
        let mesh = load(&bytes);
        assert_eq!(mesh.faces.len(), 12);
        let (min, max) = bounds(&mesh);
        assert!(
            approx(min, [0.0, 0.0, 7.0]) && approx(max, [1.0, 1.0, 8.0]),
            "{min:?} {max:?}"
        );
    }

    #[test]
    fn multiple_items_merge_and_parts() {
        let build =
            r#"<item objectid="1"/><item objectid="1" transform="1 0 0 0 1 0 0 0 1 3 0 0"/>"#;
        let model = cube_model("millimeter", "", build);
        let bytes = package(&[("_rels/.rels", RELS_DEFAULT), ("3D/3dmodel.model", &model)]);
        let mut des = SliceDeserializer::new(&bytes);
        let parts = parse_parts(&mut des, &Progress::new()).unwrap();
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].name.as_deref(), Some("Cube"));
        let merged = merge(parts);
        assert_eq!(merged.faces.len(), 24);
        assert_eq!(merged.verts.len(), 16);
        assert!(merged.faces.iter().flatten().all(|&i| i < 16));
    }

    #[test]
    fn errors_are_reported() {
        let model = cube_model("millimeter", "", "");
        let bytes = package(&[("3D/3dmodel.model", &model)]);
        let mut des = SliceDeserializer::new(&bytes);
        assert!(parse(&mut des, &Progress::new()).is_err(), "empty build");

        let mut des = SliceDeserializer::new(b"not a zip");
        assert!(parse(&mut des, &Progress::new()).is_err());
    }

    #[test]
    fn roundtrip_writer() {
        let model = cube_model("inch", "", r#"<item objectid="1"/>"#);
        let bytes = package(&[("3D/3dmodel.model", &model)]); // ohne .rels → Standardpfad
        let mesh = load(&bytes);
        let written = to_bytes(&Progress::new(), &mesh);
        let again = load(&written);
        assert_eq!(again.faces, mesh.faces);
        let (_, max) = bounds(&again);
        assert!(approx(max, [25.4, 25.4, 25.4]), "{max:?}");
    }

    /// Echte Dateien (Fusion, Bambu Studio mit p:path, SolidCraft), falls vorhanden:
    /// `ORSA_3MF_SAMPLES=/pfad/a.3mf:/pfad/b.3mf cargo test -p mesh_format -- --nocapture`
    #[test]
    fn real_files_if_present() {
        let Ok(list) = std::env::var("ORSA_3MF_SAMPLES") else {
            return;
        };
        for path in list.split(':').filter(|p| !p.is_empty()) {
            let Ok(bytes) = std::fs::read(path) else {
                println!("skip (unreadable): {path}");
                continue;
            };
            let mut des = SliceDeserializer::new(&bytes);
            let parts =
                parse_parts(&mut des, &Progress::new()).unwrap_or_else(|e| panic!("{path}: {e:#}"));
            let count = parts.len();
            let mesh = merge(parts);
            let (min, max) = bounds(&mesh);
            println!(
                "{path}: {count} parts, {} verts, {} faces, bbox {min:?}..{max:?}",
                mesh.verts.len(),
                mesh.faces.len()
            );
            assert!(!mesh.faces.is_empty());
        }
    }
}
