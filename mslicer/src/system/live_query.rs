//! mslicer-ai: Anfragen des Live-Kanals an den Zustand der App.
//!
//! `list_models`, `export_model`, `list_resins` und `select_resin` brauchen die Daten der UI. Der
//! Listener-Thread ([`super::live`]) schickt sie als [`Query`] an die UI, die sie im nächsten
//! Frame beantwortet ([`answer`]); der Thread wartet darauf und antwortet `ok <json>`.
//!
//! ```json
//! {"cmd":"list_models"}
//! → ok {"models":[{"name":"Hook","triangles":1200,"selected":true,"hidden":false,"origin":"file",
//!        "file":"/x/hook.stl","size_mm":[20,10,30]}]}
//! {"cmd":"export_model","name":"Hook"}      (name optional)
//! → ok {"path":"/tmp/orsa-export/Hook.stl","name":"Hook","triangles":1200}
//! {"cmd":"list_resins"}
//! → ok {"selected":"elegoo-grau","modified":false,"resins":[{"id":"elegoo-grau","name":"Elegoo Grau",…}]}
//! {"cmd":"select_resin","name":"Elegoo Grau"}
//! → ok {"id":"elegoo-grau","name":"Elegoo Grau","calibrated":false}
//! ```
//! `origin`: `file` (aus Datei importiert), `project` (aus dem Projekt geladen), `unsaved`
//! (z. B. erzeugt oder eingefügt, ohne Datei) oder `assistant` (Live-Modell des Assistenten).
//! Stützen und Marker des Assistenten erscheinen nicht. `export_model` wählt: das benannte
//! Modell, sonst das einzige ausgewählte, sonst das einzige eigene Modell (sonst das Live-Modell);
//! bei mehreren ohne Auswahl `err` mit den Namen. Exportiert wird das Netz mit der aktuellen
//! Lage, Drehung und Skalierung (inkl. Einheit) als binäre STL.

use std::{
    fs::File,
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    sync::OnceLock,
};

use anyhow::{Context as _, Result};
use egui::Context;
use nalgebra::Vector3;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use slicer::geometry::mesh::Mesh;

use super::live::{LiveRole, Placement};
use crate::core::{
    App,
    project::model::ModelId,
    resins::{self, Resin},
    visible_faces,
};

/// Anfrage des Listener-Threads an die UI.
pub enum Query {
    ListModels,
    ExportModel { name: Option<String> },
    ListResins,
    SelectResin { name: String },
    /// Chat-Block „Sichtflächen wählen“ zeigen (Antwort sofort; das Ergebnis kommt mit „Fertig“
    /// als Chat-Nachricht bzw. über `visible_faces`)
    PickVisibleFaces { question: Option<String>, name: Option<String> },
    /// gespeicherte Sichtflächen eines Modells
    VisibleFaces { name: Option<String> },
    /// Lage-Vorschau übernehmen bzw. verwerfen ([`super::live::apply_preview`])
    ApplyPreview,
    DiscardPreview,
}

/// Antwort der UI. Das Schreiben der STL übernimmt der Listener-Thread ([`finish`]).
pub enum Reply {
    Json(Value),
    /// `id`: Modell-ID (für `replaces` in `scene`), `regions`: Sichtflächen
    Export { name: String, mesh: Mesh, id: u32, regions: Vec<Vec<u32>> },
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
        });
    }
    out
}

fn name_list(models: &[ModelEntry]) -> String {
    models.iter().map(|m| format!("„{}“", m.name)).collect::<Vec<_>>().join(", ")
}

/// Welches Modell `export_model` meint (Index in `models`), siehe Moduldoku.
pub fn pick(models: &[ModelEntry], name: Option<&str>) -> Result<usize, String> {
    if models.is_empty() {
        return Err("In ORSA ist kein Modell geöffnet – Nutzer bitten, eines zu importieren".into());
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
        return Err(format!("Kein eindeutiges Modell „{name}“ – geöffnet: {}", name_list(models)));
    }
    let selected: Vec<usize> = (0..models.len()).filter(|&i| models[i].selected).collect();
    if let [i] = selected[..] {
        return Ok(i);
    }
    let own: Vec<usize> = (0..models.len()).filter(|&i| models[i].origin != "assistant").collect();
    match own[..] {
        [i] => Ok(i),
        [] => Ok(0),
        _ => Err(format!(
            "Mehrere Modelle geöffnet, keins ausgewählt – Namen angeben (name): {}",
            name_list(models)
        )),
    }
}

fn export(app: &mut App, name: Option<&str>) -> Result<Reply, String> {
    let all = models(app);
    let entry = &all[pick(&all, name)?];
    let model = app.project.models.iter().find(|m| m.id == entry.id).ok_or("Modell nicht mehr vorhanden")?;
    let reply = Reply::Export {
        name: entry.name.clone(),
        mesh: model.mesh.clone(),
        id: model.id.raw(),
        regions: model.visible_faces.clone(),
    };
    // Lage beim Export merken: Szenen mit `replaces` drehen/verschieben dieses Modell relativ dazu
    let placement = Placement::of(&model.mesh);
    if let Some(live) = app.live.as_mut() {
        live.remember_export(entry.id, placement);
    }
    Ok(reply)
}

/// Gewähltes Modell (wie `export_model`) samt Index in `app.project.models`.
fn find_model(app: &App, name: Option<&str>) -> Result<(String, usize), String> {
    let all = models(app);
    let entry = &all[pick(&all, name)?];
    let index = app.project.models.iter().position(|m| m.id == entry.id).ok_or("Modell nicht mehr vorhanden")?;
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
        safe = "Modell".into();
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
        Reply::Export { name, mesh, id, regions } => {
            let path = export_path(&name);
            let triangles = write_stl(&path, &mesh)?;
            Ok(json!({"path": path, "name": name, "triangles": triangles, "id": id, "visible_faces": regions}))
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
    if let Some(i) = all.iter().position(|(_, r)| r.name.to_lowercase() == lower) {
        return Ok(i);
    }
    let words: Vec<&str> = lower.split_whitespace().collect();
    let hits: Vec<usize> = (0..all.len())
        .filter(|&i| {
            let hay = format!("{} {}", all[i].0, all[i].1.name).to_lowercase();
            !words.is_empty() && words.iter().all(|w| hay.contains(w))
        })
        .collect();
    if let [i] = hits[..] {
        return Ok(i);
    }
    let names: Vec<String> = all.iter().map(|(_, r)| format!("„{}“", r.name)).collect();
    Err(format!("Kein eindeutiges Harzprofil „{q}“ – vorhanden: {}", names.join(", ")))
}

fn resin_json(stem: &str, r: &Resin) -> Value {
    json!({
        "id": stem,
        "name": r.name,
        "source": r.source,
        "calibrated": r.calibrated,
        "layer_height_mm": r.layer_height_mm,
        "exposure_s": r.exposure_s,
    })
}

fn list_resins(app: &App) -> Value {
    let all = resins::load_all(&app.config_dir);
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
    let all = resins::load_all(&app.config_dir);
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
        Query::ListModels => Ok(Reply::Json(json!({"models": models(app)}))),
        Query::ExportModel { name } => export(app, name.as_deref()),
        Query::ListResins => Ok(Reply::Json(list_resins(app))),
        Query::PickVisibleFaces { question, name } => {
            ask_visible_faces(app, question.as_deref(), name.as_deref()).map(Reply::Json)
        }
        Query::VisibleFaces { name } => visible_faces(app, name.as_deref()).map(Reply::Json),
        Query::ApplyPreview => super::live::apply_preview(app).map(Reply::Json),
        Query::DiscardPreview => super::live::discard_preview(app).map(Reply::Json),
        Query::SelectResin { name } => {
            let (stem, resin) = select_resin(app, &name)?;
            let text = format!("{} {}", tr!("Resin selected:"), resin.name);
            app.assistant_chat.push_system(text.clone());
            if let Some(live) = app.live.as_mut() {
                live.note(text);
            }
            Ok(Reply::Json(resin_json(&stem, &resin)))
        }
    }
}

/// Führt die Aktion einer angeklickten Antwortoption aus (z. B. Harz wählen).
pub fn run_action(app: &mut App, action: TipAction) {
    match action {
        TipAction::SelectResin(name) => match select_resin(app, &name) {
            Ok((_, resin)) => {
                let text = format!("{} {}", tr!("Resin selected:"), resin.name);
                app.assistant_chat.push_system(text);
            }
            Err(err) => {
                tracing::warn!("Harz wählen: {err}");
                app.assistant_chat.push_system(err);
            }
        },
        TipAction::PickVisibleFaces(model) => {
            crate::interface::face_pick::start(app, model.map(ModelId::from_raw), None);
        }
        // Fehler (keine Vorschau mehr offen) nur ins Protokoll – die Antwort ging schon an Claude
        TipAction::ApplyPreview => {
            if let Err(err) = super::live::apply_preview(app) {
                tracing::warn!("Vorschau übernehmen: {err}");
            }
        }
        TipAction::DiscardPreview => {
            if let Err(err) = super::live::discard_preview(app) {
                tracing::warn!("Vorschau verwerfen: {err}");
            }
        }
    }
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
        }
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
        assert_eq!(export_path("  ").file_name().unwrap(), "Modell.stl");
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

    #[test]
    fn tip_action_json() {
        let a: TipAction = serde_json::from_str(r#"{"select_resin":"elegoo-grau"}"#).unwrap();
        assert_eq!(a, TipAction::SelectResin("elegoo-grau".into()));
        let a: TipAction = serde_json::from_str(r#""apply_preview""#).unwrap();
        assert_eq!(a, TipAction::ApplyPreview);
        let a: TipAction = serde_json::from_str(r#""discard_preview""#).unwrap();
        assert_eq!(a, TipAction::DiscardPreview);
    }
}
