//! mslicer-ai: Anfragen des Live-Kanals an den Zustand der App.
//!
//! `list_models`, `export_model`, `list_resins` und `select_resin` brauchen die Daten der UI. Der
//! Listener-Thread ([`super::live`]) schickt sie als [`Query`] an die UI, die sie im nächsten
//! Frame beantwortet ([`answer`]); der Thread wartet darauf und antwortet `ok <json>`.
//!
//! ```json
//! {"cmd":"list_models"}
//! → ok {"models":[{"name":"Hook","triangles":1200,"selected":true,"hidden":false,"origin":"file",
//!        "file":"/x/hook.stl","size_mm":[20,10,30],"preview":"pending"}],"preview":"pending",…}
//!   (`preview` oben: `none|pending|applied|discarded`; am Modell nur, solange seine Vorschau offen ist)
//! {"cmd":"export_model","name":"Hook"}      (name optional)
//! → ok {"path":"/tmp/orsa-export/Hook.stl","name":"Hook","triangles":1200}
//! {"cmd":"supports","id":7}                 (id bzw. name optional, sonst wie export_model)
//! → ok {"model_id":7,"name":"Hook","triangles":1200,"rotation_deg":[0,0,0],"rev":3,"hash":"…",
//!        "count":44,"inactive":false,"frame":{…},"support_set":{"geometry":1,"set":{…}}}
//! {"cmd":"list_resins"}
//! → ok {"selected":"elegoo-grau","modified":false,"resins":[{"id":"elegoo-grau","name":"Elegoo Grau",…}]}
//! {"cmd":"select_resin","name":"Elegoo Grau"}
//! → ok {"id":"elegoo-grau","name":"Elegoo Grau","calibrated":false,…}
//! {"cmd":"save_resin","resin":{"name":"Elegoo Grau 8K","source":"Datenblatt",…},"id":"elegoo-grau-8k","overwrite":false}
//! → ok {"ok":true,"id":"elegoo-grau-8k","created":true,"path":"/…/resins/elegoo-grau-8k.toml","defaulted":[…]}
//! ```
//! `list_resins`: jedes Profil mit allen Feldern von [`Resin`] plus `id`, `selected` und
//! `official`; eingebaute Profile der Elegoo-Tabelle (Kennung `elegoo-official/…`, nur für den
//! gewählten Elegoo-Drucker bzw. das gewählte) zusätzlich mit `source_url`, `printer`,
//! `exposure_range_s` und `bottom_exposure_range_s` ([min, max]). `save_resin` schreibt ein eigenes
//! Profil (siehe [`resins::save_user_profile`]; `name` und `source` Pflicht, fehlende Werte aus dem
//! Platzhalter – stehen in `defaulted`), liest die Liste neu und wählt es nicht aus.
//! `origin`: `file` (aus Datei importiert), `project` (aus dem Projekt geladen), `unsaved`
//! (z. B. erzeugt oder eingefügt, ohne Datei) oder `assistant` (Live-Modell des Assistenten).
//! Stützen und Marker des Assistenten erscheinen nicht. `export_model` wählt: das benannte
//! Modell, sonst das einzige ausgewählte, sonst das einzige eigene Modell (sonst das Live-Modell);
//! bei mehreren ohne Auswahl `err` mit den Namen. Exportiert wird das Netz mit der aktuellen
//! Lage, Drehung und Skalierung (inkl. Einheit) als binäre STL; mit `id` genau dieses Modell.
//!
//! `supports`: die zur aktuellen Lage passenden Stützen (Menüband, eigene Änderungen oder vom
//! Assistenten übernommen) als `SupportSet` im Analyse-Rahmen der Lage, die `export_model` jetzt
//! schreiben würde (Netz in Weltlage, Drehung [0, 0, 0], XY-Mitte der Hülle = 0, Unterkante
//! z = 0) – eine seit dem Erzeugen erfolgte Drehung um Z oder Verschiebung ist eingerechnet
//! ([`in_export_frame`]). Ohne passende Stützen `support_set: null` (`inactive`: es gibt welche,
//! sie passen aber nicht zur Lage). `hash` kennzeichnet den Stand (ändert sich mit jeder
//! Änderung, nicht beim bloßen Verschieben), `rotation_deg` ist die Drehung seit dem letzten
//! `export_model` dieses Modells (R = Rz·Ry·Rx; `null`: nie exportiert oder Skalierung geändert).

use std::{
    fs::File,
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    sync::OnceLock,
};

use anyhow::{Context as _, Result};
use egui::Context;
use nalgebra::{Rotation3, Vector3};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use slicer::geometry::mesh::Mesh;

use super::live::{LiveRole, Placement};
use crate::core::{
    App,
    project::{model::ModelId, supports::Frame},
    official_resins,
    resins::{self, Resin},
    visible_faces,
};

/// Anfrage des Listener-Threads an die UI.
pub enum Query {
    ListModels,
    ExportModel { name: Option<String>, id: Option<u32> },
    /// Stützen eines Modells im Rahmen von `export_model`
    Supports { id: Option<u32>, name: Option<String> },
    ListResins,
    SelectResin { name: String },
    /// ORSA: eigenes Harzprofil schreiben (schreibend, nur der Besitzer)
    SaveResin { resin: Value, id: Option<String>, overwrite: bool },
    /// ORSA (D6): gewählter Drucker und Vorlagen
    ListPrinters,
    /// ORSA (D6): Drucker wählen (Name der Vorlage oder eines eigenen Druckers)
    SelectPrinter { name: String },
    /// Chat-Block „Sichtflächen wählen“ zeigen (Antwort sofort; das Ergebnis kommt mit „Fertig“
    /// als Chat-Nachricht bzw. über `visible_faces`)
    PickVisibleFaces { question: Option<String>, name: Option<String> },
    /// gespeicherte Sichtflächen eines Modells
    VisibleFaces { name: Option<String> },
    /// Lage-Vorschau übernehmen bzw. verwerfen ([`super::live::apply_preview`])
    ApplyPreview,
    DiscardPreview,
    /// Löcher setzen (volle Liste, Rahmen von `export_model`)
    SetHoles { id: u32, holes: Vec<holes::Hole>, regenerate_supports: bool, effects: Vec<holes::ZoneEffect> },
    /// Loch-Vorschau ablegen
    HolePreview { id: u32, holes: Vec<holes::Hole>, effects: Vec<holes::ZoneEffect>, regenerate_supports: bool },
    ApplyHolePreview { id: Option<u32> },
    DiscardHolePreview { id: Option<u32> },
    /// ORSA (Tankreinigung T5): Dialog „Tankreinigung“ öffnen (Reiter 1 oder 2)
    OpenTankCleaning { tab: Option<u8> },
    /// ORSA (Tankreinigung T5): Griff(e) als Werkzeugteil einfügen – nur nach Zustimmung des Nutzers
    InsertTankGrip(GripArgs),
}

/// ORSA (Tankreinigung T5): Werte für `insert_tank_grip` (fehlend: Breite aus dem Drucker, 1 Griff).
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct GripArgs {
    pub width_mm: Option<f32>,
    pub count: Option<u8>,
}

/// Antwort der UI. Das Schreiben der STL übernimmt der Listener-Thread ([`finish`]).
pub enum Reply {
    Json(Value),
    /// `id`: Modell-ID (für `replaces` in `scene`), `regions`: Sichtflächen
    Export { name: String, mesh: Mesh, id: u32, regions: Vec<Vec<u32>>, holes: Vec<holes::Hole>, holes_hash: String },
}

/// Aktion hinter einer Antwortoption eines `tip` (die App führt sie beim Klick selbst aus).
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TipAction {
    /// Harzprofil wählen (Dateiname ohne Endung oder Anzeigename)
    SelectResin(String),
    /// Sichtflächen in der 3D-Ansicht wählen (Modell-ID, sonst das gewählte Modell); die
    /// Antwort an Claude kommt mit „Fertig“
    PickVisibleFaces(Option<u32>),
    /// Lage-Vorschau übernehmen (`"action":"apply_preview"`)
    ApplyPreview,
    /// Lage-Vorschau verwerfen (`"action":"discard_preview"`)
    DiscardPreview,
    /// Loch-Vorschau bohren (`"action":"apply_hole_preview"`)
    ApplyHolePreview,
    /// Loch-Vorschau verwerfen (`"action":"discard_hole_preview"`)
    DiscardHolePreview,
    /// ORSA (D6): Drucker wählen (`"action":{"select_printer":"Elegoo Saturn 4 Ultra 16K"}`)
    SelectPrinter(String),
    /// ORSA (D6): Druckerauswahl öffnen („Anderer …“, `"action":"choose_printer"`)
    ChoosePrinter,
    /// ORSA (Tankreinigung T5): Dialog öffnen (`"action":"open_tank_cleaning"`)
    OpenTankCleaning,
    /// ORSA (Tankreinigung T5): Klick = Zustimmung, ORSA fügt den Griff ein
    /// (`"action":{"insert_tank_grip":{"width_mm":190,"count":1}}`)
    InsertTankGrip(GripArgs),
}

static CTX: OnceLock<Context> = OnceLock::new();

/// Merkt den egui-Kontext, damit der Listener-Thread ein Neuzeichnen anstoßen kann.
pub fn set_context(ctx: &Context) {
    let _ = CTX.set(ctx.clone());
}

/// Neuzeichnen anstoßen, damit die UI eine Anfrage beantwortet.
pub fn repaint() {
    if let Some(ctx) = CTX.get() {
        ctx.request_repaint();
    }
}

/// Ein Modell aus Sicht des Assistenten.
#[derive(Clone, Debug, Serialize)]
pub struct ModelEntry {
    #[serde(skip)]
    pub id: ModelId,
    pub name: String,
    pub triangles: usize,
    pub selected: bool,
    pub hidden: bool,
    /// `file` | `project` | `unsaved` | `assistant`
    pub origin: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    pub size_mm: [f32; 3],
    /// ORSA (T3): Werkzeugteil (`calibration_body` | `tank_grip`) – ohne Stützen, Risiken und
    /// Löcher; fehlt bei gewöhnlichen Modellen
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_part: Option<&'static str>,
    /// ORSA: `pending`, solange für dieses Modell eine Lage-Vorschau offen ist (sonst fehlt das
    /// Feld; der Stand der letzten Vorschau steht oben in `list_models` unter `preview`)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview: Option<&'static str>,
}

/// Modelle der Szene ohne Stützen/Marker des Assistenten.
pub fn models(app: &App) -> Vec<ModelEntry> {
    let mut out = Vec::new();
    for m in &app.project.models {
        let live = app.live.as_ref().and_then(|l| l.model_info(m.id));
        if live.is_some_and(|i| i.role != LiveRole::Model) {
            continue;
        }
        // ein vom Assistenten nur gedrehtes Original (`replaces`) bleibt ein eigenes Modell
        let origin = if live.is_some_and(|i| !i.linked) {
            "assistant"
        } else if m.file.is_some() {
            "file"
        } else if app.project.path.is_some() {
            "project"
        } else {
            "unsaved"
        };
        let size = m.bounds.max - m.bounds.min;
        let r2 = |x: f32| (x * 100.0).round() / 100.0;
        out.push(ModelEntry {
            id: m.id,
            name: m.name.clone(),
            triangles: m.mesh.face_count(),
            selected: app.state.selected.contains_model(m.id),
            hidden: m.hidden,
            origin,
            file: m.file.as_ref().map(|p| p.display().to_string()),
            size_mm: [r2(size.x), r2(size.y), r2(size.z)],
            tool_part: m.tool_part.map(|t| t.key()),
            preview: app.live.as_ref().and_then(|l| l.preview()).filter(|p| p.model == m.id).map(|_| "pending"),
        });
    }
    out
}

fn name_list(models: &[ModelEntry]) -> String {
    models.iter().map(|m| crate::i18n::quoted(&m.name)).collect::<Vec<_>>().join(", ")
}

/// Welches Modell `export_model` meint (Index in `models`), siehe Moduldoku.
pub fn pick(models: &[ModelEntry], name: Option<&str>) -> Result<usize, String> {
    if models.is_empty() {
        return Err(tr!("No model is open in ORSA – ask the user to import one").into());
    }
    if let Some(name) = name.map(str::trim).filter(|n| !n.is_empty()) {
        let lower = name.to_lowercase();
        let exact = models.iter().position(|m| m.name == name);
        let caseless = || models.iter().position(|m| m.name.to_lowercase() == lower);
        if let Some(i) = exact.or_else(caseless) {
            return Ok(i);
        }
        let hits: Vec<usize> = (0..models.len()).filter(|&i| models[i].name.to_lowercase().contains(&lower)).collect();
        if let [i] = hits[..] {
            return Ok(i);
        }
        return Err(tr!("No unique model {name} – open: {models}")
            .replace("{name}", &crate::i18n::quoted(name))
            .replace("{models}", &name_list(models)));
    }
    let selected: Vec<usize> = (0..models.len()).filter(|&i| models[i].selected).collect();
    if let [i] = selected[..] {
        return Ok(i);
    }
    let own: Vec<usize> = (0..models.len()).filter(|&i| models[i].origin != "assistant").collect();
    match own[..] {
        [i] => Ok(i),
        [] => Ok(0),
        _ => Err(tr!("Several models open, none selected – give the name (name): {models}")
            .replace("{models}", &name_list(models))),
    }
}

fn export(app: &mut App, name: Option<&str>, id: Option<u32>) -> Result<Reply, String> {
    let (name, index) = model_by(app, id, name)?;
    let model = &app.project.models[index];
    let entry_id = model.id;
    let reply = Reply::Export {
        name,
        mesh: model.mesh.clone(),
        id: model.id.raw(),
        regions: model.visible_faces.clone(),
        // Rahmen des Exports = Weltlage jetzt
        holes: crate::core::project::holes::to_world(&model.mesh, model.holes.list()),
        // Kennung in Netzkoordinaten: Verschieben ändert sie nicht
        holes_hash: model.holes.hash(),
    };
    // Lage beim Export merken: Szenen mit `replaces` drehen/verschieben dieses Modell relativ dazu
    let placement = Placement::of(&model.mesh);
    if let Some(live) = app.live.as_mut() {
        live.remember_export(entry_id, placement);
    }
    Ok(reply)
}

/// Modell per ID (Vorrang) oder wie `export_model` gewählt: Name und Index in `app.project.models`.
fn model_by(app: &App, id: Option<u32>, name: Option<&str>) -> Result<(String, usize), String> {
    match id {
        Some(raw) => {
            let index = (app.project.models.iter().position(|m| m.id.raw() == raw))
                .ok_or_else(|| model_gone(raw))?;
            Ok((app.project.models[index].name.clone(), index))
        }
        None => find_model(app, name),
    }
}

/// Stützen `set` (Rahmen `frame`, seither um `dz` um Z gedreht, Modellposition `position`) im
/// Analyse-Rahmen der aktuellen Weltlage: Ursprung `corner` = XY-Mitte und Unterkante der Hülle
/// des Modells (wie `export_model` + Drehung 0 bei Claude). Drehung des Satzes wird [0, 0, 0].
/// Ohne Drehung um Z und ohne messbaren Versatz bleiben die Zahlen unverändert (Abgleich ohne
/// Rundungsdrift).
pub fn in_export_frame(
    set: &supportgen::SupportSet,
    frame: &Frame,
    dz: f32,
    position: Vector3<f32>,
    corner: Vector3<f32>,
) -> supportgen::SupportSet {
    let mut out = set.clone();
    out.rotation_deg = [0.0; 3];
    let rz = Rotation3::from_euler_angles(0.0, 0.0, dz);
    // Welt = position + Rz·(anchor + a) ⇒ a' = Rz·a + (position + Rz·anchor − corner); Höhe
    // bleibt (Drehung um Z und Verschieben ändern die Unterkante relativ zum Modell nicht)
    let mut shift = position + rz * Vector3::from(frame.anchor) - corner;
    shift.z = 0.0;
    if dz.abs() <= 1e-6 && shift.norm() <= 1e-3 {
        return out;
    }
    let tf = |p: [f32; 3]| -> [f32; 3] { (rz * Vector3::from(p) + shift).into() };
    for s in &mut out.supports {
        s.contact = tf(s.contact);
        s.landing = tf(s.landing);
        s.normal = s.normal.map(|n| (rz * Vector3::from(n)).into());
    }
    out
}

/// Kennung eines Stützen-Stands (FNV-1a über das JSON): gleich, solange niemand ändert.
pub fn support_hash(set: Option<&supportgen::SupportSet>) -> String {
    let Some(set) = set else { return "none".into() };
    let bytes = serde_json::to_vec(set).unwrap_or_default();
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

/// Drehung seit dem Export `base` (R = Rz·Ry·Rx, Grad), `None` bei geänderter Skalierung.
pub fn turn_since(base: &Placement, rotation: Vector3<f32>, scale: Vector3<f32>) -> Option<[f32; 3]> {
    if (scale - base.scale).abs().max() > 1e-5 * base.scale.abs().max().max(1.0) {
        return None;
    }
    let r0 = Rotation3::from_euler_angles(base.rotation.x, base.rotation.y, base.rotation.z);
    let r1 = Rotation3::from_euler_angles(rotation.x, rotation.y, rotation.z);
    let (x, y, z) = (r1 * r0.inverse()).euler_angles();
    let deg = |a: f32| {
        let d = a.to_degrees();
        if d.abs() < 1e-4 { 0.0 } else { d }
    };
    Some([deg(x), deg(y), deg(z)])
}

/// `supports`: Stützen eines Modells für den Assistenten (siehe Moduldoku).
fn supports(app: &App, id: Option<u32>, name: Option<&str>) -> Result<Value, String> {
    let (name, index) = model_by(app, id, name)?;
    let model = &app.project.models[index];
    let b = &model.bounds;
    let corner = Vector3::new((b.min.x + b.max.x) * 0.5, (b.min.y + b.max.y) * 0.5, b.min.z);
    let current = model.supports.active().zip(model.supports.active_frame());
    let set = current.map(|(set, (frame, dz))| in_export_frame(set, &frame, dz, model.mesh.position(), corner));
    let rotation = (app.live.as_ref())
        .and_then(|l| l.export_placement(model.id))
        .and_then(|base| turn_since(&base, model.mesh.rotation(), model.mesh.scale()));
    Ok(json!({
        "model_id": model.id.raw(),
        "name": name,
        "triangles": model.mesh.face_count(),
        "rotation_deg": rotation,
        "rev": current.map(|(s, _)| s.rev),
        "hash": support_hash(current.map(|(s, _)| s)),
        "count": set.as_ref().map_or(0, |s| s.supports.len()),
        "inactive": current.is_none() && model.supports.stored().is_some(),
        "frame": model.supports.stored().map(|(f, _)| *f),
        "holes": model.holes.count(),
        "holes_hash": model.holes.hash(),
        "hole_preview": model.holes.preview.as_ref().map(|p| p.holes.len()),
        "support_set": set.map(|s| json!({"geometry": supportgen::GEOMETRY_VERSION, "set": s})),
    }))
}

/// Gewähltes Modell (wie `export_model`) samt Index in `app.project.models`.
fn find_model(app: &App, name: Option<&str>) -> Result<(String, usize), String> {
    let all = models(app);
    let entry = &all[pick(&all, name)?];
    let index = app.project.models.iter().position(|m| m.id == entry.id).ok_or(tr!("Model no longer exists"))?;
    Ok((entry.name.clone(), index))
}

/// Sichtflächen eines Modells: je Region Dreiecks-Indizes, Richtung (oben, vorne, …), mittlere
/// Normale und Fläche in der aktuellen Lage in mslicer. `picking`: Wahl läuft noch.
fn visible_faces(app: &App, name: Option<&str>) -> Result<Value, String> {
    let (name, index) = find_model(app, name)?;
    let model = &app.project.models[index];
    let r3 = |x: f32| (x * 1000.0).round() / 1000.0;
    let regions: Vec<Value> = model
        .visible_faces
        .iter()
        .map(|faces| {
            let (n, area) = visible_faces::mean_normal(&model.mesh, faces);
            json!({
                "side": visible_faces::Side::of(&n).label(),
                "normal": [r3(n.x), r3(n.y), r3(n.z)],
                "area_mm2": (area * 10.0).round() / 10.0,
                "faces": faces,
            })
        })
        .collect();
    let picking = app.state.face_pick.as_ref().is_some_and(|p| p.model == model.id);
    Ok(json!({
        "name": name,
        "id": model.id.raw(),
        "triangles": model.mesh.face_count(),
        "picking": picking,
        "regions": regions,
    }))
}

/// Chat-Block „Sichtflächen wählen“ mit „In der 3D-Ansicht wählen“ (startet den Wahlmodus) und
/// „Keine“ (geht als Antwort an Claude).
fn ask_visible_faces(app: &mut App, question: Option<&str>, name: Option<&str>) -> Result<Value, String> {
    let (name, index) = find_model(app, name)?;
    let model = &app.project.models[index];
    let (id, regions) = (model.id.raw(), model.visible_faces.len());
    let text = question
        .map(str::trim)
        .filter(|q| !q.is_empty())
        .unwrap_or(tr!("Click the faces that should look good – Claude keeps supports off them."));
    let options = vec![tr!("Choose in 3D View").to_owned(), tr!("None").to_owned()];
    let actions = vec![Some(TipAction::PickVisibleFaces(Some(id))), None];
    app.assistant_chat.push_tip("orient", tr!("Choose Visible Faces"), tr!("Question"), text, options, actions);
    app.config.ui.assistant_collapsed = false;
    Ok(json!({"model": name, "id": id, "regions": regions}))
}

/// Zielpfad der exportierten STL: Temp-Verzeichnis, Dateiname aus dem Modellnamen.
pub fn export_path(name: &str) -> PathBuf {
    // Live-Modell des Assistenten: „Hook.stl (ORSA)“ (früher „(mslicer-ai)“) → „Hook“
    let stem = name.trim();
    let stem = ["(ORSA)", "(mslicer-ai)"]
        .iter()
        .find_map(|s| stem.strip_suffix(s))
        .map_or(stem, str::trim_end);
    let stem = [".stl", ".STL", ".obj", ".OBJ"].iter().find_map(|e| stem.strip_suffix(e)).unwrap_or(stem);
    let mut safe: String = stem
        .chars()
        .map(|c| if c.is_alphanumeric() || " -_.()".contains(c) { c } else { '_' })
        .collect();
    safe = safe.trim_matches(['.', ' ']).to_owned();
    if safe.is_empty() {
        safe = "Model".into();
    }
    std::env::temp_dir().join("orsa-export").join(format!("{safe}.stl"))
}

/// Schreibt das Netz samt Transformation (Lage, Drehung, Skalierung) als binäre STL.
/// Liefert die Anzahl Dreiecke.
pub fn write_stl(path: &Path, mesh: &Mesh) -> Result<usize> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    // Spiegelung (negative Skalierung) kehrt den Umlaufsinn um
    let flip = mesh.transformation_matrix().fixed_view::<3, 3>(0, 0).determinant() < 0.0;
    let n = mesh.face_count();
    let mut w = BufWriter::new(File::create(path).with_context(|| format!("create {}", path.display()))?);
    let mut header = [0u8; 80];
    let text = b"mslicer export";
    header[..text.len()].copy_from_slice(text);
    w.write_all(&header)?;
    w.write_all(&(n as u32).to_le_bytes())?;
    for i in 0..n {
        let [a, mut b, mut c] = mesh.face_verts(i);
        if flip {
            std::mem::swap(&mut b, &mut c);
        }
        let normal = (b - a).cross(&(c - a)).try_normalize(0.0).unwrap_or_else(Vector3::zeros);
        for v in [normal, a, b, c] {
            for x in v.iter() {
                w.write_all(&x.to_le_bytes())?;
            }
        }
        w.write_all(&[0, 0])?;
    }
    w.flush()?;
    Ok(n)
}

/// Im Listener-Thread: Antwort in die JSON-Nutzlast verwandeln (schreibt ggf. die STL).
pub fn finish(reply: Reply) -> Result<Value> {
    match reply {
        Reply::Json(v) => Ok(v),
        Reply::Export { name, mesh, id, regions, holes, holes_hash: hash } => {
            let path = export_path(&name);
            let triangles = write_stl(&path, &mesh)?;
            Ok(json!({"path": path, "name": name, "triangles": triangles, "id": id, "visible_faces": regions,
                "holes": holes, "holes_hash": hash}))
        }
    }
}

/// Harzprofil zu einer Angabe: Dateiname, Anzeigename (ohne Groß-/Kleinschreibung) oder
/// eindeutig über alle Suchwörter (wie die Suche in der Harz-Auswahl).
pub fn find_resin(all: &[(String, Resin)], query: &str) -> Result<usize, String> {
    let q = query.trim();
    let lower = q.to_lowercase();
    if let Some(i) = all.iter().position(|(stem, _)| stem == q) {
        return Ok(i);
    }
    // ORSA: gespeicherter Name oder Anzeigename („Standardwerte (unkalibriert)“)
    if let Some(i) = all
        .iter()
        .position(|(stem, r)| r.name.to_lowercase() == lower || resins::display_name(stem, r).to_lowercase() == lower)
    {
        return Ok(i);
    }
    let words: Vec<&str> = lower.split_whitespace().collect();
    let hits: Vec<usize> = (0..all.len())
        .filter(|&i| {
            let (stem, r) = &all[i];
            let hay = format!("{stem} {} {}", r.name, resins::display_name(stem, r)).to_lowercase();
            !words.is_empty() && words.iter().all(|w| hay.contains(w))
        })
        .collect();
    if let [i] = hits[..] {
        return Ok(i);
    }
    // ORSA: mit der Elegoo-Tabelle kann die Liste lang sein – Treffer zuerst, höchstens 40
    let pool: Vec<usize> = if hits.is_empty() { (0..all.len()).collect() } else { hits };
    let mut names: Vec<String> =
        pool.iter().take(40).map(|&i| crate::i18n::quoted(resins::display_name(&all[i].0, &all[i].1))).collect();
    if pool.len() > 40 {
        names.push("…".into());
    }
    Err(tr!("No unique resin profile {query} – available: {names}")
        .replace("{query}", &crate::i18n::quoted(q))
        .replace("{names}", &names.join(", ")))
}

/// Profil als JSON: alle Felder von [`Resin`] plus `id` und `official` (eingebaute zusätzlich mit
/// Quelle, Drucker und Spannen der Elegoo-Tabelle).
pub(crate) fn resin_json(stem: &str, r: &Resin) -> Value {
    let mut v = serde_json::to_value(r).unwrap_or_else(|_| json!({}));
    // ORSA: Anzeigename wie in der Oberfläche (mitgeliefertes Platzhalter-Profil: „Standardwerte
    // (unkalibriert)“); Kennung und Datei bleiben
    v["name"] = json!(resins::display_name(stem, r));
    v["id"] = json!(stem);
    v["official"] = json!(official_resins::is_official(stem));
    if let Some(ranges) = official_resins::ranges(stem) {
        v["source_url"] = json!(official_resins::source_url());
        v["source_date"] = json!(official_resins::source_date());
        v["printer"] = json!(official_resins::printer_of(stem).map(|p| format!("Elegoo {p}")));
        v["exposure_range_s"] = json!(ranges.exposure_s);
        v["bottom_exposure_range_s"] = json!(ranges.bottom_exposure_s);
    }
    v
}

/// Eigene Profile plus die eingebauten für den gewählten Elegoo-Drucker (wie die Harz-Auswahl).
fn all_resins(app: &App) -> Vec<(String, Resin)> {
    let printer = resins::official_printer(app.state.selected_printer);
    resins::load_with_official(&app.config_dir, printer, app.project.resin.as_deref())
}

fn list_resins(app: &App) -> Value {
    let all = all_resins(app);
    let selected = app.project.resin.clone();
    let current = selected.as_ref().and_then(|s| all.iter().find(|(k, _)| k == s));
    let modified = current.is_none_or(|(_, r)| !r.matches(&app.project.slice_config, &app.config.sliced));
    let resins: Vec<Value> = all
        .iter()
        .map(|(k, r)| {
            let mut v = resin_json(k, r);
            v["selected"] = json!(selected.as_deref() == Some(k.as_str()));
            v
        })
        .collect();
    json!({"selected": selected, "modified": current.is_some() && modified, "resins": resins})
}

/// Setzt das Harzprofil wie die Auswahl im Menüband (Werte übernehmen, Vorgabe für neue Projekte).
pub fn select_resin(app: &mut App, query: &str) -> Result<(String, Resin), String> {
    let all = all_resins(app);
    let (stem, resin) = all[find_resin(&all, query)?].clone();
    resin.apply(&mut app.project.slice_config, &mut app.config.sliced);
    app.project.resin = Some(stem.clone());
    app.config.ui.resin = Some(stem.clone());
    if let Some(ctx) = CTX.get() {
        crate::interface::panels::resin::invalidate(ctx);
    }
    Ok((stem, resin))
}

/// In der UI: beantwortet eine Anfrage.
pub fn answer(app: &mut App, query: Query) -> Result<Reply, String> {
    match query {
        Query::ListModels => Ok(Reply::Json(json!({
            "models": models(app),
            // ORSA: Lage-Vorschau `none|pending|applied|discarded` – hat der Nutzer schon
            // übernommen, während Claude noch arbeitete?
            "preview": app.live.as_ref().map_or("none", |l| l.preview_state()),
            "printer": crate::interface::printer_select::printer_json(app),
            // Oberflächensprache („de“/„en“): in ihr schreibt der MCP-Server Karten und Texte
            "ui_language": app.config.ui.language.code(),
        }))),
        Query::ListPrinters => Ok(Reply::Json(list_printers(app))),
        Query::SelectPrinter { name } => select_printer(app, &name).map(Reply::Json),
        Query::ExportModel { name, id } => export(app, name.as_deref(), id),
        Query::Supports { id, name } => supports(app, id, name.as_deref()).map(Reply::Json),
        Query::ListResins => Ok(Reply::Json(list_resins(app))),
        Query::PickVisibleFaces { question, name } => {
            ask_visible_faces(app, question.as_deref(), name.as_deref()).map(Reply::Json)
        }
        Query::VisibleFaces { name } => visible_faces(app, name.as_deref()).map(Reply::Json),
        Query::ApplyPreview => super::live::apply_preview(app).map(Reply::Json),
        Query::DiscardPreview => super::live::discard_preview(app).map(Reply::Json),
        Query::SetHoles { id, holes, regenerate_supports, effects } => {
            set_holes(app, id, &holes, regenerate_supports, effects).map(Reply::Json)
        }
        Query::HolePreview { id, holes, effects, regenerate_supports } => {
            hole_preview(app, id, &holes, effects, regenerate_supports).map(Reply::Json)
        }
        Query::ApplyHolePreview { id } => {
            // synchron (Tests, Aufrufer ohne Antwortkanal): im aufrufenden Thread bohren
            let index = preview_model(app, id)?;
            let model_id = app.project.models[index].id;
            let done = crate::core::project::holes::apply_preview(&mut app.project, &mut app.history, model_id, true)
                .map_err(|e| format!("{e:#}"))?;
            app.tasks.extend_boxed(done.tasks);
            Ok(Reply::Json(done.reply))
        }
        Query::DiscardHolePreview { id } => discard_hole_preview(app, id).map(Reply::Json),
        Query::OpenTankCleaning { tab } => open_tank_cleaning(app, tab).map(Reply::Json),
        Query::InsertTankGrip(args) => insert_tank_grip(app, &args).map(Reply::Json),
        Query::SaveResin { resin, id, overwrite } => save_resin(app, &resin, id.as_deref(), overwrite).map(Reply::Json),
        Query::SelectResin { name } => {
            let (stem, resin) = select_resin(app, &name)?;
            let text = format!("{} {}", tr!("Resin selected:"), resins::display_name(&stem, &resin));
            app.assistant_chat.push_system(text.clone());
            if let Some(live) = app.live.as_mut() {
                live.note(text);
            }
            Ok(Reply::Json(resin_json(&stem, &resin)))
        }
    }
}

/// ORSA: `save_resin` – eigenes Profil schreiben, Liste neu lesen, Systemzeile im Chat; die
/// Auswahl bleibt unverändert.
pub fn save_resin(app: &mut App, resin: &Value, id: Option<&str>, overwrite: bool) -> Result<Value, String> {
    let saved = resins::save_user_profile(&app.config_dir, resin, id, overwrite)?;
    if let Some(ctx) = CTX.get() {
        crate::interface::panels::resin::invalidate(ctx);
    }
    let text = format!("{} {}", tr!("Resin profile saved:"), saved.resin.name);
    app.assistant_chat.push_system(text.clone());
    if let Some(live) = app.live.as_mut() {
        live.note(text);
    }
    Ok(json!({
        "ok": true,
        "id": saved.id,
        "created": saved.created,
        "path": saved.path,
        "backup": saved.backup,
        "defaulted": saved.defaulted,
    }))
}

/// Führt die Aktion einer angeklickten Antwortoption aus (z. B. Harz wählen).
pub fn run_action(app: &mut App, action: TipAction) {
    match action {
        TipAction::SelectResin(name) => match select_resin(app, &name) {
            Ok((stem, resin)) => {
                let text = format!("{} {}", tr!("Resin selected:"), resins::display_name(&stem, &resin));
                app.assistant_chat.push_system(text);
            }
            Err(err) => {
                tracing::warn!("Select resin: {err}");
                app.assistant_chat.push_system(err);
            }
        },
        TipAction::PickVisibleFaces(model) => {
            crate::interface::face_pick::start(app, model.map(ModelId::from_raw), None);
        }
        // Fehler (keine Vorschau mehr offen) nur ins Protokoll – die Antwort ging schon an Claude
        TipAction::ApplyPreview => {
            if let Err(err) = super::live::apply_preview(app) {
                tracing::warn!("Apply preview: {err}");
            }
        }
        TipAction::DiscardPreview => {
            if let Err(err) = super::live::discard_preview(app) {
                tracing::warn!("Discard preview: {err}");
            }
        }
        // Klick des Nutzers = Zustimmung: ORSA bohrt selbst (kein Assistenten-Schritt)
        TipAction::ApplyHolePreview => {
            if let Err(err) = apply_hole_preview(app, None, false, None) {
                app.assistant_chat.push_system(err);
            }
        }
        TipAction::DiscardHolePreview => {
            if let Err(err) = discard_hole_preview(app, None) {
                tracing::warn!("Discard hole preview: {err}");
            }
        }
        // Klick des Nutzers = bewusste Wahl (Chip danach neutral, Systemzeile im Chat)
        TipAction::SelectPrinter(name) => {
            if let Err(err) = select_printer(app, &name) {
                app.assistant_chat.push_system(err);
            }
        }
        TipAction::ChoosePrinter => crate::interface::printer_select::open_chooser(app, false),
        TipAction::OpenTankCleaning => crate::interface::tank_cleaning::open(app, None),
        // Klick des Nutzers = Zustimmung: ORSA fügt selbst ein
        TipAction::InsertTankGrip(args) => {
            if let Err(err) = insert_tank_grip(app, &args) {
                app.assistant_chat.push_system(err);
            }
        }
    }
}

/// ORSA (Tankreinigung T5): `tank_cleaning` – Dialog öffnen; Antwort mit den Schritten von
/// Reiter 2 (Oberflächensprache), damit Claude dieselben Worte nutzt und keine
/// Belichtungszeiten erfindet.
pub fn open_tank_cleaning(app: &mut App, tab: Option<u8>) -> Result<Value, String> {
    use crate::interface::tank_cleaning::{self as dialog, Tab};
    let tab = match tab {
        None => None,
        Some(1) => Some(Tab::Print),
        Some(2) => Some(Tab::Clean),
        Some(n) => return Err(format!("tab must be 1 or 2, not {n}")),
    };
    dialog::open(app, tab);
    Ok(json!({
        "opened": true,
        "grip_on_plate": crate::core::tank_cleaning::grip_in(&app.project),
        "grip_pending": app.config.ui.tank_grip_pending,
        "steps": dialog::steps(),
        "warning": dialog::metal_warning(),
        "hint": dialog::tear_hint(),
        "printer_menu_path": dialog::printer_menu_path(),
    }))
}

/// ORSA (Tankreinigung T5): `insert_tank_grip` – Griff(e) als Werkzeugteil an freie Plätze,
/// EIN ⌘Z-Schritt, Systemzeile im Chat. Breite ohne Angabe aus dem Drucker (sonst 80 mm).
pub fn insert_tank_grip(app: &mut App, args: &GripArgs) -> Result<Value, String> {
    use crate::core::tank_cleaning as grip;
    let cfg = &app.project.slice_config;
    let screen = (!crate::core::config::printers::is_default_platform(cfg)).then(|| cfg.platform_size.x.raw());
    let width = args.width_mm.unwrap_or_else(|| grip::default_width(screen));
    let count = args.count.unwrap_or(1);
    if !(1..=grip::MAX_COUNT).contains(&count) {
        return Err(format!("count must be 1 to {}, not {count}", grip::MAX_COUNT));
    }
    let out = grip::insert((&mut app.project, &mut app.history, &mut app.state), width, count)?;
    app.tasks.extend_boxed(out.tasks);
    app.config.ui.tank_grip_pending = true;
    app.save_config();
    let width_text = crate::i18n::format_number(width as f64, 0..=1);
    let note = tr!("Tank cleaning grip added: {count} × {width} mm")
        .replace("{count}", &out.ids.len().to_string())
        .replace("{width}", &width_text);
    app.state.chat_notes.push((note, app.history.last_step()));
    let ml = grip::resin_ml(width) * out.ids.len() as f32;
    Ok(json!({
        "ids": out.ids.iter().map(|id| id.raw()).collect::<Vec<_>>(),
        "names": out.names,
        "width_mm": width,
        "count": out.ids.len(),
        "foot_mm": [width, grip::DEPTH],
        "tab_height_mm": grip::HEIGHT,
        "resin_ml": (ml * 10.0).round() / 10.0,
        "printer_known": screen.is_some(),
        "tool_part": "tank_grip",
    }))
}

/// ORSA (D6): gewählter Drucker und alle Vorlagen (geprüfte zuerst).
fn list_printers(app: &App) -> Value {
    use crate::core::{config::printers::{format_key, resolve, search_presets}, selected::SelectedPrinter};
    // Format als Schlüssel wie in printers.toml (`ctb-legacy` bleibt v4); `null` = unbekannt
    let presets: Vec<Value> = search_presets("")
        .into_iter()
        .filter_map(|(i, j)| {
            let brand = asset_data::DEFAULT_PRINTERS[i].0;
            let p = resolve(&app.config, SelectedPrinter::Preset(i, j))?;
            Some(json!({
                "name": format!("{brand} {}", p.name),
                "validated": p.validated,
                "resolution_px": [p.resolution.x, p.resolution.y],
                "size_mm": [p.volume.x.raw(), p.volume.y.raw(), p.volume.z.raw()],
                "format": p.format.map(format_key),
                "extension": p.format.map(|f| f.extension().to_owned()),
            }))
        })
        .collect();
    let own: Vec<Value> = (app.config.printers.iter())
        .map(|p| json!({
            "name": p.name,
            "own": true,
            "resolution_px": [p.resolution.x, p.resolution.y],
            "format": p.format.map(format_key),
        }))
        .collect();
    json!({
        "printer": crate::interface::printer_select::printer_json(app),
        "own": own,
        "presets": presets,
    })
}

/// ORSA (D6): Drucker nach Namen wählen (wie Übernehmen in der Auswahl).
fn select_printer(app: &mut App, name: &str) -> Result<Value, String> {
    let selected = crate::interface::printer_select::find_by_name(&app.config, name)
        .ok_or_else(|| tr!("Unknown printer: {name}").replace("{name}", name))?;
    crate::interface::printer_select::switch_printer(app, selected);
    Ok(crate::interface::printer_select::printer_json(app))
}

/// Lage beim letzten Export (Rahmen von Claudes Koordinaten), sonst die aktuelle.
fn export_frame(app: &App, index: usize) -> (nalgebra::Matrix4<f32>, Vector3<f32>) {
    let model = &app.project.models[index];
    match app.live.as_ref().and_then(|l| l.export_placement(model.id)) {
        Some(p) => (crate::core::project::holes::placement_matrix(p.position, p.rotation, p.scale), p.scale),
        None => (*model.mesh.transformation_matrix(), model.mesh.scale()),
    }
}

/// Fehlertext „Modell <id> ist in ORSA nicht mehr geöffnet“.
fn model_gone(id: u32) -> String {
    tr!("Model {id} is no longer open in ORSA").replace("{id}", &id.to_string())
}

fn model_index(app: &App, id: u32) -> Result<usize, String> {
    (app.project.models.iter().position(|m| m.id.raw() == id))
        .ok_or_else(|| model_gone(id))
}

/// ORSA (T3): wie [`model_index`], Werkzeugteile (Griff, Kalibrier-Testkörper) abgelehnt.
fn hole_model_index(app: &App, id: u32) -> Result<usize, String> {
    let index = model_index(app, id)?;
    match tool_part_hole_error(&app.project.models[index]) {
        Some(err) => Err(err),
        None => Ok(index),
    }
}

/// ORSA (T3): Fehlertext, wenn `model` ein Werkzeugteil ist (keine Löcher).
pub(crate) fn tool_part_hole_error(model: &crate::core::project::model::Model) -> Option<String> {
    model.is_tool_part().then(|| tr!("{name} is a tool part and gets no holes").replace("{name}", &crate::i18n::quoted(&model.name)))
}

/// `set_holes`: volle Lochliste (Rahmen von `export_model`) bohren – ein ⌘Z-Schritt.
pub fn set_holes(
    app: &mut App,
    id: u32,
    holes: &[holes::Hole],
    regenerate: bool,
    effects: Vec<holes::ZoneEffect>,
) -> Result<Value, String> {
    let index = hole_model_index(app, id)?;
    let (world, scale) = export_frame(app, index);
    let local = crate::core::project::holes::to_local(&world, scale, holes).map_err(|e| format!("{e:#}"))?;
    let model_id = app.project.models[index].id;
    let done = crate::core::project::holes::drill_holes(&mut app.project, &mut app.history, model_id, local, regenerate, effects, true)
        .map_err(|e| format!("{e:#}"))?;
    app.tasks.extend_boxed(done.tasks);
    Ok(done.reply)
}

/// `hole_preview`: Vorschläge als Vorschau am Modell (Netz unverändert).
pub fn hole_preview(
    app: &mut App,
    id: u32,
    holes: &[holes::Hole],
    effects: Vec<holes::ZoneEffect>,
    regenerate: bool,
) -> Result<Value, String> {
    let index = hole_model_index(app, id)?;
    let (world, scale) = export_frame(app, index);
    let local = crate::core::project::holes::to_local(&world, scale, holes).map_err(|e| format!("{e:#}"))?;
    let n = local.len();
    crate::core::project::holes::set_preview(&mut app.project.models[index], local, effects, regenerate);
    Ok(json!({"preview": n}))
}

/// Modell mit offener Loch-Vorschau (`id` oder das einzige).
fn preview_model(app: &App, id: Option<u32>) -> Result<usize, String> {
    match id {
        Some(id) => model_index(app, id),
        None => (app.project.models.iter().position(|m| m.holes.preview.is_some()))
            .ok_or_else(|| tr!("No hole preview open").to_owned()),
    }
}

/// „Bohren“ einer Loch-Vorschau (`assistant`: über den Live-Kanal statt Klick). Gebohrt wird im
/// Hintergrund ([`crate::task::DrillHoles`]); `done` bekommt die Antwort danach.
pub fn apply_hole_preview(app: &mut App, id: Option<u32>, assistant: bool, done: Option<crate::task::DrillDone>) -> Result<(), String> {
    let index = preview_model(app, id)?;
    let task = crate::task::DrillHoles::from_preview(&mut app.project.models[index], assistant, done)?;
    app.tasks.add(task);
    Ok(())
}

/// `set_holes` im Hintergrund: wie [`set_holes`], die Antwort geht über `done`.
pub fn set_holes_async(
    app: &mut App,
    id: u32,
    holes: &[holes::Hole],
    regenerate: bool,
    effects: Vec<holes::ZoneEffect>,
    done: crate::task::DrillDone,
) -> Result<(), String> {
    let index = hole_model_index(app, id)?;
    let (world, scale) = export_frame(app, index);
    let local = crate::core::project::holes::to_local(&world, scale, holes).map_err(|e| format!("{e:#}"))?;
    if local.len() > 64 {
        return Err(crate::core::project::holes::too_many_holes(local.len()));
    }
    let model = &mut app.project.models[index];
    if model.holes.busy == Some(crate::core::project::holes::HoleBusy::Drilling) {
        return Err(tr!("Holes are already being drilled").to_owned());
    }
    let task = crate::task::DrillHoles::start(model, local, regenerate, effects, true, Some(done));
    app.tasks.add(task);
    Ok(())
}

/// Anfrage beantworten; Bohren (`set_holes`, `apply_hole_preview`) läuft im Hintergrund und
/// antwortet erst danach – der UI-Thread wartet nicht auf das Mesh-Boolean.
pub fn answer_to(app: &mut App, query: Query, reply: std::sync::mpsc::Sender<Result<Reply, String>>) {
    let deferred = |reply: std::sync::mpsc::Sender<Result<Reply, String>>| -> crate::task::DrillDone {
        Box::new(move |r: Result<Value, String>| {
            let _ = reply.send(r.map(Reply::Json));
        })
    };
    let started = match query {
        Query::SetHoles { id, holes, regenerate_supports, effects } => {
            set_holes_async(app, id, &holes, regenerate_supports, effects, deferred(reply.clone()))
        }
        Query::ApplyHolePreview { id } => apply_hole_preview(app, id, true, Some(deferred(reply.clone()))),
        query => {
            let _ = reply.send(answer(app, query));
            return;
        }
    };
    if let Err(e) = started {
        let _ = reply.send(Err(e));
    }
}

/// „Verwerfen“ einer Loch-Vorschau.
pub fn discard_hole_preview(app: &mut App, id: Option<u32>) -> Result<Value, String> {
    let index = preview_model(app, id)?;
    let model = &mut app.project.models[index];
    if model.holes.busy == Some(crate::core::project::holes::HoleBusy::Drilling) {
        return Err(tr!("Holes are already being drilled").to_owned());
    }
    if model.holes.preview.take().is_none() {
        return Err(tr!("No hole preview open").to_owned());
    }
    Ok(json!({"discarded": true}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, selected: bool, origin: &'static str) -> ModelEntry {
        ModelEntry {
            id: ModelId::new(),
            name: name.into(),
            triangles: 12,
            selected,
            hidden: false,
            origin,
            file: None,
            size_mm: [1.0; 3],
            tool_part: None,
            preview: None,
        }
    }

    /// ORSA: `list_models` meldet den Stand der Lage-Vorschau – am Modell nur, solange sie offen
    /// ist; oben `none|pending|applied|discarded`, damit Claude sieht, dass der Nutzer schon
    /// übernommen hat.
    #[test]
    fn list_models_reports_preview_state() {
        use crate::system::live::preview_state;
        let mut m = entry("Hook", true, "file");
        assert!(serde_json::to_value(&m).unwrap().get("preview").is_none(), "ohne Vorschau kein Feld");
        m.preview = Some("pending");
        assert_eq!(serde_json::to_value(&m).unwrap()["preview"], "pending");

        assert_eq!(preview_state(false, None), "none");
        assert_eq!(preview_state(true, None), "pending");
        assert_eq!(preview_state(true, Some(true)), "pending", "neue Vorschau offen");
        assert_eq!(preview_state(false, Some(true)), "applied");
        assert_eq!(preview_state(false, Some(false)), "discarded");
    }

    #[test]
    fn pick_model() {
        assert!(pick(&[], None).unwrap_err().contains("kein Modell"));
        // einziges eigenes Modell, auch ungespeichert; Live-Modell zählt dann nicht
        let one = [entry("Hook", false, "unsaved"), entry("Hook.stl (ORSA)", false, "assistant")];
        assert_eq!(pick(&one, None), Ok(0));
        // nur ein Live-Modell
        assert_eq!(pick(&one[1..], None), Ok(0));
        // mehrere ohne Auswahl → Fehler mit Namen
        let many = [entry("A", false, "file"), entry("Bracket", false, "project")];
        let err = pick(&many, None).unwrap_err();
        assert!(err.contains("„A“") && err.contains("„Bracket“"), "{err}");
        // Auswahl entscheidet
        let sel = [entry("A", false, "file"), entry("B", true, "file")];
        assert_eq!(pick(&sel, None), Ok(1));
        // Name: exakt, ohne Groß-/Kleinschreibung, eindeutiger Teil
        assert_eq!(pick(&many, Some("Bracket")), Ok(1));
        assert_eq!(pick(&many, Some("bracket")), Ok(1));
        assert_eq!(pick(&many, Some("rack")), Ok(1));
        assert!(pick(&many, Some("x")).is_err());
        // Live-Modell per Name
        assert_eq!(pick(&one, Some("Hook.stl (ORSA)")), Ok(1));
    }

    #[test]
    fn export_path_from_name() {
        let p = export_path("Hook.stl");
        assert_eq!(p.file_name().unwrap(), "Hook.stl");
        assert!(p.starts_with(std::env::temp_dir()));
        assert_eq!(export_path("a/b:c").file_name().unwrap(), "a_b_c.stl");
        assert_eq!(export_path("  ").file_name().unwrap(), "Model.stl");
        assert_eq!(export_path("Hook.stl (ORSA)").file_name().unwrap(), "Hook.stl");
        assert_eq!(export_path("Hook.stl (mslicer-ai)").file_name().unwrap(), "Hook.stl");
    }

    #[test]
    fn stl_with_transform() {
        // Würfel 2 mm, skaliert ×10 (z. B. Einheit cm) und verschoben
        let verts = vec![
            Vector3::new(-1.0, -1.0, -1.0),
            Vector3::new(1.0, -1.0, -1.0),
            Vector3::new(1.0, 1.0, -1.0),
            Vector3::new(-1.0, 1.0, -1.0),
            Vector3::new(-1.0, -1.0, 1.0),
            Vector3::new(1.0, -1.0, 1.0),
            Vector3::new(1.0, 1.0, 1.0),
            Vector3::new(-1.0, 1.0, 1.0),
        ];
        let faces = vec![
            [0, 2, 1], [0, 3, 2], [4, 5, 6], [4, 6, 7], [0, 1, 5], [0, 5, 4],
            [1, 2, 6], [1, 6, 5], [2, 3, 7], [2, 7, 6], [3, 0, 4], [3, 4, 7],
        ];
        let mut mesh = Mesh::new(verts, faces);
        mesh.set_scale(Vector3::repeat(10.0));
        mesh.set_position(Vector3::new(5.0, 0.0, 10.0));
        let dir = std::env::temp_dir().join(format!("mslicer-export-test-{}", std::process::id()));
        let path = dir.join("cube.stl");
        assert_eq!(write_stl(&path, &mesh).unwrap(), 12);
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(bytes.len(), 84 + 50 * 12);
        assert_eq!(u32::from_le_bytes(bytes[80..84].try_into().unwrap()), 12);
        let f = |o: usize| f32::from_le_bytes(bytes[o..o + 4].try_into().unwrap());
        let (mut min, mut max) = (f32::MAX, f32::MIN);
        for t in 0..12 {
            for v in 1..4 {
                let x = f(84 + t * 50 + v * 12);
                min = min.min(x);
                max = max.max(x);
            }
        }
        assert!((min - -5.0).abs() < 1e-4 && (max - 15.0).abs() < 1e-4, "{min} {max}");
        // Normale der ersten Fläche (Boden) zeigt nach unten
        assert!(f(84 + 8) < -0.99, "{}", f(84 + 8));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `list_resins` trägt jedes Profil vollständig (alle Felder von `Resin`), damit der
    /// MCP-Server auch eingebaute Profile ohne Datei verwenden kann.
    #[test]
    fn resin_json_has_all_fields() {
        let fields = |r: &Resin| serde_json::to_value(r).unwrap().as_object().unwrap().keys().cloned().collect::<Vec<_>>();
        let strip = |v: &Value| {
            let mut v = v.clone();
            for k in ["id", "official", "source_url", "source_date", "printer", "exposure_range_s", "bottom_exposure_range_s"] {
                v.as_object_mut().unwrap().remove(k);
            }
            serde_json::from_value::<Resin>(v).unwrap()
        };
        let own: Resin = toml::from_str(resins::PLACEHOLDER).unwrap();
        let v = resin_json("platzhalter", &own);
        for k in fields(&own) {
            assert!(v.get(&k).is_some(), "own profile lacks {k}");
        }
        assert_eq!(v["id"], "platzhalter");
        assert_eq!(v["official"], false);
        assert!(v.get("source_url").is_none());
        // mitgeliefertes Platzhalter-Profil: Anzeigename wie in der Oberfläche (Sprache je nach
        // Oberfläche, andere Tests schalten sie um), sonst alle Felder wie gespeichert
        let name = v["name"].as_str().unwrap().to_owned();
        assert!(["Default values (uncalibrated)", "Standardwerte (unkalibriert)"].contains(&name.as_str()), "{name}");
        assert_ne!(name, own.name);
        assert_eq!(strip(&v), Resin { name, ..own.clone() });
        // umbenannt: eigener Name bleibt; gleicher Name unter anderer Kennung ebenso
        let renamed = Resin { name: "Mein Grau".into(), ..own.clone() };
        assert_eq!(strip(&resin_json("platzhalter", &renamed)), renamed);
        assert_eq!(strip(&resin_json("kopie", &own)), own);

        let id = "elegoo-official/saturn-4-ultra-16k/standard-1-0-grey";
        let official = official_resins::get(id).unwrap();
        let v = resin_json(id, &official);
        for k in fields(&official) {
            assert!(v.get(&k).is_some(), "official profile lacks {k}");
        }
        assert_eq!(v["official"], true);
        assert_eq!(v["source_url"], official_resins::source_url());
        assert_eq!(v["printer"], "Elegoo Saturn 4 Ultra 16K");
        let range = v["exposure_range_s"].as_array().unwrap();
        assert_eq!(range.len(), 2);
        assert!(range[0].as_f64().unwrap() <= v["exposure_s"].as_f64().unwrap());
        assert!(v["bottom_exposure_range_s"].as_array().is_some());
        assert_eq!(strip(&v), official);
    }

    #[test]
    fn find_resin_profile() {
        let r = |name: &str| -> Resin {
            let mut r: Resin = toml::from_str(resins::PLACEHOLDER).unwrap();
            r.name = name.into();
            r
        };
        let all = vec![
            ("elegoo-grau-8k".to_owned(), r("Elegoo Grau 8K")),
            ("elegoo-weiss".to_owned(), r("Elegoo Weiß")),
            ("anycubic-abs-like".to_owned(), r("Anycubic ABS-like")),
        ];
        assert_eq!(find_resin(&all, "elegoo-weiss"), Ok(1));
        assert_eq!(find_resin(&all, "elegoo grau 8k"), Ok(0));
        assert_eq!(find_resin(&all, "abs"), Ok(2));
        assert_eq!(find_resin(&all, "grau elegoo"), Ok(0));
        let err = find_resin(&all, "elegoo").unwrap_err();
        assert!(err.contains("„Elegoo Weiß“"), "{err}");
        assert!(find_resin(&all, "").is_err());
    }

    /// `supports`: Stützen im Rahmen von `export_model`. Unverändert ohne Drehung/Versatz;
    /// nach Drehen um Z und Verschieben dieselben Weltpunkte; der Rahmen ist der, den Claude aus
    /// der exportierten STL berechnet; zurück übernommen (`adopt_supports`) wieder dieselben
    /// Weltpunkte.
    #[test]
    fn supports_in_export_frame() {
        use crate::core::project::{model::Model, supports::EngineInput};
        let platform = Vector3::repeat(common::units::Milimeters::new(500.0));
        let tm = testmodels::island_hook();
        let mut model = Model::from_mesh(Mesh::new(tm.vertices.clone(), tm.faces.clone()));
        model.set_position(&platform, Vector3::new(30.0, -10.0, 5.0));
        let input = EngineInput::new(&model.mesh, &[], None);
        let (set, _) = supportgen::generate(&input.mesh, [0.0; 3], &Default::default(), &Default::default());
        assert!(!set.supports.is_empty());
        model.supports.replace(set.clone(), input.frame, crate::core::project::supports::Origin::Ribbon, &model.mesh);
        let corner = |m: &Model| Vector3::new(m.bounds.center().x, m.bounds.center().y, m.bounds.min.z);
        let world = |m: &Model| -> Vec<Vector3<f32>> {
            let (frame, dz) = m.supports.active_frame().unwrap();
            let set = m.supports.active().unwrap();
            let off = Vector3::z() * set.model_z_offset();
            set.supports.iter().map(|s| frame.to_world(set, Vector3::from(s.contact) + off, m.mesh.position(), dz)).collect()
        };
        let (frame, dz) = model.supports.active_frame().unwrap();
        let out = in_export_frame(&set, &frame, dz, model.mesh.position(), corner(&model));
        assert_eq!(out.supports, set.supports, "ohne Änderung keine Rundungsdrift");
        assert_eq!(support_hash(Some(&set)), support_hash(Some(&set.clone())));
        assert_ne!(support_hash(Some(&set)), support_hash(None));

        // Nutzer dreht um Z und verschiebt: Stützen folgen
        model.set_rotation(&platform, Vector3::new(0.0, 0.0, 35f32.to_radians()));
        model.set_position(&platform, model.mesh.position() + Vector3::new(-12.0, 7.0, 0.0));
        let before = world(&model);
        let (frame, dz) = model.supports.active_frame().unwrap();
        assert!((dz - 35f32.to_radians()).abs() < 1e-5);
        let c = corner(&model);
        let out = in_export_frame(model.supports.active().unwrap(), &frame, dz, model.mesh.position(), c);
        assert_eq!(out.rotation_deg, [0.0; 3]);
        for (s, w) in out.supports.iter().zip(&before) {
            assert!((c + Vector3::from(s.contact) - w).norm() < 1e-3, "{:?} {w:?}", s.contact);
        }
        // Raft-Landungen bleiben exakt auf Raft-Höhe
        for (a, b) in out.supports.iter().zip(&set.supports) {
            assert_eq!(a.landing[2], b.landing[2]);
        }

        // Rahmen = was Claude aus der exportierten STL rechnet (XY-Mitte, Unterkante)
        let dir = std::env::temp_dir().join(format!("orsa-supports-frame-{}", std::process::id()));
        let path = dir.join("hook.stl");
        write_stl(&path, &model.mesh).unwrap();
        let (exported, _) = meshkit::stl::read_with_face_map(&path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        let (_, offset) = exported.oriented([0.0; 3]);
        assert!((-offset - c).norm() < 1e-3, "{offset:?} {c:?}");
        let (a, _) = supportgen::generate(&exported, [0.0; 3], &Default::default(), &Default::default());
        assert!(!a.supports.is_empty());

        // zurück übernommen wie `adopt_supports`: Rahmen der aktuellen Lage, gleiche Weltpunkte
        let mut back = Model::from_mesh(model.mesh.clone());
        back.update_oob(&platform);
        let adopted = Frame {
            rotation: back.mesh.rotation().into(),
            scale: back.mesh.scale().into(),
            anchor: (c - back.mesh.position()).into(),
        };
        back.supports.replace(out.clone(), adopted, crate::core::project::supports::Origin::Assistant, &back.mesh);
        for (w0, w1) in before.iter().zip(world(&back)) {
            assert!((w0 - w1).norm() < 1e-3, "{w0:?} {w1:?}");
        }
        // erneut abgefragt: identisch, keine Verschiebung
        let (frame, dz) = back.supports.active_frame().unwrap();
        let again = in_export_frame(back.supports.active().unwrap(), &frame, dz, back.mesh.position(), corner(&back));
        assert_eq!(again.supports, out.supports);
    }

    #[test]
    fn turn_since_export() {
        let base = Placement {
            position: Vector3::zeros(),
            rotation: Vector3::new(0.3, 0.0, 0.2),
            scale: Vector3::repeat(1.0),
        };
        assert_eq!(turn_since(&base, base.rotation, base.scale), Some([0.0; 3]));
        // so dreht `place_linked`: R = turn · R0
        let turn = Rotation3::from_euler_angles(90f32.to_radians(), 0.0, 0.0);
        let r0 = Rotation3::from_euler_angles(0.3, 0.0, 0.2);
        let (x, y, z) = (turn * r0).euler_angles();
        let t = turn_since(&base, Vector3::new(x, y, z), base.scale).unwrap();
        assert!((t[0] - 90.0).abs() < 1e-3 && t[1].abs() < 1e-3 && t[2].abs() < 1e-3, "{t:?}");
        assert_eq!(turn_since(&base, base.rotation, Vector3::repeat(2.0)), None);
    }

    #[test]
    fn tip_action_json() {
        let a: TipAction = serde_json::from_str(r#"{"select_resin":"elegoo-grau"}"#).unwrap();
        assert_eq!(a, TipAction::SelectResin("elegoo-grau".into()));
        let a: TipAction = serde_json::from_str(r#""apply_preview""#).unwrap();
        assert_eq!(a, TipAction::ApplyPreview);
        let a: TipAction = serde_json::from_str(r#""discard_preview""#).unwrap();
        assert_eq!(a, TipAction::DiscardPreview);
        // ORSA (D6): Druckerwahl im Auswahlblock
        let a: TipAction = serde_json::from_str(r#"{"select_printer":"Elegoo Saturn 4 Ultra 16K"}"#).unwrap();
        assert_eq!(a, TipAction::SelectPrinter("Elegoo Saturn 4 Ultra 16K".into()));
        let a: TipAction = serde_json::from_str(r#""choose_printer""#).unwrap();
        assert_eq!(a, TipAction::ChoosePrinter);
    }
}
