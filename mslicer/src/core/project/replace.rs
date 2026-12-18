//! ORSA: Datei erneut geöffnet, die schon als Modell geladen ist (z. B. aus Fusion oder
//! SolidCraft noch einmal gesendet) – „Ersetzen“, „Als neues Modell“ oder „Abbrechen“.
//!
//! Hier steht nur die reine Logik (testbar ohne Oberfläche):
//! - [`loaded_from`]: welche geladenen Modelle aus genau dieser Datei stammen,
//! - [`ReplacePlan`]: was beim Ersetzen erhalten bleibt und was verloren geht,
//! - [`replacement`]: das neue Modell (gleiche Id, Lage, Skalierung, Farbe …; ohne Löcher und
//!   Sichtflächen; Stützen werden danach mit den alten Parametern neu erzeugt),
//! - [`pair_parts`]: welcher Teil einer Datei mit mehreren Objekten welches Modell ersetzt.
//!
//! Gemerkt wird nichts: jedes erneute Öffnen fragt wieder.

use std::path::{Component, Path, PathBuf};

use common::units::Milimeters;
use nalgebra::Vector3;
use slicer::geometry::mesh::Mesh;
use supportgen::SupportParams;

use super::model::{Model, ModelId};

/// Modelle, deren Quelldatei `incoming` ist (Reihenfolge wie im Projekt). Verglichen wird der
/// Pfad lexikalisch (ohne `stat` – das könnte unter macOS am Freigabedialog hängen).
pub fn loaded_from<'a>(
    models: impl IntoIterator<Item = (ModelId, Option<&'a Path>)>,
    incoming: &Path,
) -> Vec<ModelId> {
    let incoming = normalize(incoming);
    models
        .into_iter()
        .filter(|(_, file)| file.is_some_and(|f| normalize(f) == incoming))
        .map(|(id, _)| id)
        .collect()
}

/// `.`/`..` auflösen und `/private/var` bzw. `/private/tmp` (macOS) wie `/var`, `/tmp`
/// behandeln – dieselbe Datei kommt je nach Absender mit oder ohne `/private`. Fusions Export
/// (`…/T/Neutron/Teil (2).3mf`) bekommt bei jedem Senden eine neue Nummer: die zählt nicht.
fn normalize(path: &Path) -> PathBuf {
    let path = lexical(path);
    if crate::system::open_files::is_fusion_export(&path)
        && let (Some(stem), Some(ext)) = (path.file_stem(), path.extension())
    {
        let stem = stem.to_string_lossy();
        let base = strip_copy_number(&stem);
        return path.with_file_name(format!("{base}.{}", ext.to_string_lossy()));
    }
    path
}

/// „Teil (12)“ → „Teil“
fn strip_copy_number(stem: &str) -> &str {
    if let Some(open) = stem.rfind(" (")
        && let Some(num) = stem[open + 2..].strip_suffix(')')
        && !num.is_empty()
        && num.chars().all(|c| c.is_ascii_digit())
    {
        return &stem[..open];
    }
    stem
}

fn lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            c => out.push(c),
        }
    }
    for prefix in ["/private/var", "/private/tmp"] {
        if let Ok(rest) = out.strip_prefix(prefix) {
            return Path::new(&prefix["/private".len()..]).join(rest);
        }
    }
    out
}

/// Was beim Ersetzen von einem Modell bleibt bzw. verloren geht.
#[derive(Clone)]
pub struct ReplacePlan {
    pub position: Vector3<f32>,
    pub rotation: Vector3<f32>,
    pub scale: Vector3<f32>,
    /// Stützen-Parameter des vorhandenen Satzes: Stützen werden damit neu erzeugt.
    pub regenerate: Option<SupportParams>,
    /// Gebohrte Löcher (gehen verloren – gehören zum alten Netz)
    pub holes: usize,
    /// Festgelegte Sichtflächen (gehen verloren – Dreiecks-Indizes passen nicht mehr)
    pub visible_faces: usize,
    /// Lag auf der Druckplatte (ohne Stützen): das neue Netz wird wieder aufgelegt.
    pub on_bed: bool,
}

impl ReplacePlan {
    pub fn of(model: &Model) -> Self {
        let regenerate = model.supports.active().map(|s| s.params.clone());
        Self {
            position: model.mesh.position(),
            rotation: model.mesh.rotation(),
            scale: model.mesh.scale(),
            on_bed: regenerate.is_none() && model.bounds.min.z.abs() < 1e-3,
            regenerate,
            holes: model.holes.count(),
            visible_faces: model.visible_faces.len(),
        }
    }

    /// Geht beim Ersetzen etwas verloren, das der Dialog nennen sollte?
    pub fn loses_work(&self) -> bool {
        self.holes > 0 || self.visible_faces > 0
    }
}

/// Neues Modell für `old` aus `mesh` (zentriert geladen): gleiche Id, Name, Farbe, Belichtung,
/// Sammlung, Einheit, Sichtbarkeit; Lage und Skalierung wie vorher; keine Stützen, Löcher oder
/// Sichtflächen.
pub fn replacement(old: &Model, mesh: Mesh, file: Option<PathBuf>, platform: &Vector3<Milimeters>) -> Model {
    let plan = ReplacePlan::of(old);
    let mut model = Model::from_mesh(mesh)
        .with_name(old.name.clone())
        .with_color(old.color)
        .with_exposure(old.exposure)
        .with_hidden(old.hidden)
        .with_collection(old.collection)
        .with_unit(old.unit)
        .width_file(file);
    model.id = old.id;
    model.ui = old.ui.clone();
    model.mesh.set_position_unchecked(plan.position);
    model.mesh.set_scale_unchecked(plan.scale);
    model.mesh.set_rotation_unchecked(plan.rotation);
    model.mesh.update_transformation_matrix();
    model.update_oob(platform);
    if plan.on_bed {
        model.align_to_bed();
        model.update_oob(platform);
    }
    model
}

/// Teile der neuen Datei den ersetzten Modellen zuordnen: zuerst gleiche Namen, dann der Reihe
/// nach. Ergebnis: (Modell, Index des Teils) und die übrigen Teile (kommen als neue Modelle
/// dazu). Modelle ohne passenden Teil bleiben unverändert.
pub fn pair_parts(models: &[(ModelId, &str)], parts: &[&str]) -> (Vec<(ModelId, usize)>, Vec<usize>) {
    let mut used = vec![false; parts.len()];
    let mut pairs: Vec<Option<usize>> = vec![None; models.len()];
    for (m, (_, name)) in models.iter().enumerate() {
        if let Some(p) = (0..parts.len()).find(|&p| !used[p] && parts[p] == *name) {
            used[p] = true;
            pairs[m] = Some(p);
        }
    }
    for pair in pairs.iter_mut().filter(|p| p.is_none()) {
        if let Some(p) = (0..parts.len()).find(|&p| !used[p]) {
            used[p] = true;
            *pair = Some(p);
        }
    }
    let paired = (models.iter().zip(pairs))
        .filter_map(|((id, _), p)| p.map(|p| (*id, p)))
        .collect();
    let rest = (0..parts.len()).filter(|&p| !used[p]).collect();
    (paired, rest)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cube(size: f32) -> Mesh {
        let s = size;
        let verts = vec![
            Vector3::new(0.0, 0.0, 0.0),
            Vector3::new(s, 0.0, 0.0),
            Vector3::new(s, s, 0.0),
            Vector3::new(0.0, s, 0.0),
            Vector3::new(0.0, 0.0, s),
            Vector3::new(s, 0.0, s),
            Vector3::new(s, s, s),
            Vector3::new(0.0, s, s),
        ];
        let faces = vec![
            [0, 2, 1], [0, 3, 2], [4, 5, 6], [4, 6, 7], [0, 1, 5], [0, 5, 4],
            [1, 2, 6], [1, 6, 5], [2, 3, 7], [2, 7, 6], [3, 0, 4], [3, 4, 7],
        ];
        Mesh::new_centered(verts, faces)
    }

    fn platform() -> Vector3<Milimeters> {
        Vector3::new(Milimeters::new(200.0), Milimeters::new(120.0), Milimeters::new(200.0))
    }

    #[test]
    fn matches_only_the_same_file() {
        let (a, b, c) = (ModelId::new(), ModelId::new(), ModelId::new());
        let fa = PathBuf::from("/private/var/folders/x/T/teil.3mf");
        let fb = PathBuf::from("/Users/v/teil.3mf");
        let models = [(a, Some(fa.as_path())), (b, Some(fb.as_path())), (c, None)];
        assert_eq!(loaded_from(models, Path::new("/var/folders/x/T/./teil.3mf")), vec![a]);
        assert_eq!(loaded_from(models, Path::new("/Users/v/sub/../teil.3mf")), vec![b]);
        assert!(loaded_from(models, Path::new("/Users/v/anderes.3mf")).is_empty());

        // Fusion nummeriert erneute Exporte durch: gleiche Quelle
        let fusion = PathBuf::from("/private/var/folders/1g/x/T/Neutron/Halter.3mf");
        let models = [(a, Some(fusion.as_path()))];
        assert_eq!(loaded_from(models, Path::new("/var/folders/1g/x/T/Neutron/Halter (3).3mf")), vec![a]);
        assert!(loaded_from(models, Path::new("/var/folders/1g/x/T/Neutron/Halter v2.3mf")).is_empty());
        assert_eq!(strip_copy_number("Teil (12)"), "Teil");
        assert_eq!(strip_copy_number("Teil (v2)"), "Teil (v2)");
    }

    #[test]
    fn replacement_keeps_placement_and_drops_holes_and_faces() {
        let platform = platform();
        let mut old = Model::from_mesh(cube(10.0)).with_name("Halter".into()).with_exposure(200);
        old.set_position(&platform, Vector3::new(12.0, -5.0, 0.0));
        old.set_rotation(&platform, Vector3::new(0.0, 0.0, 0.5));
        old.set_scale(&platform, Vector3::new(2.0, 2.0, 2.0));
        old.visible_faces = vec![vec![0, 1]];
        let plan = ReplacePlan::of(&old);
        assert!(plan.loses_work());
        assert_eq!((plan.visible_faces, plan.holes), (1, 0));
        assert!(plan.regenerate.is_none(), "ohne Stützen nichts neu zu erzeugen");

        let file = PathBuf::from("/tmp/halter.3mf");
        let new = replacement(&old, cube(20.0), Some(file.clone()), &platform);
        assert_eq!(new.id, old.id);
        assert_eq!(new.name, "Halter");
        assert_eq!(new.exposure, 200);
        assert_eq!(new.file.as_deref(), Some(file.as_path()));
        assert_eq!(new.mesh.position().xy(), old.mesh.position().xy());
        assert_eq!(new.mesh.rotation(), old.mesh.rotation());
        assert_eq!(new.mesh.scale(), old.mesh.scale());
        assert!(new.visible_faces.is_empty());
        assert_eq!(new.holes.count(), 0);
        assert!(new.supports.active().is_none());
        // lag auf der Platte → liegt wieder auf
        assert!(new.bounds.min.z.abs() < 1e-3, "{}", new.bounds.min.z);
        assert!(new.bounds.max.z > 39.0, "doppelt so großes Netz, Skalierung 2");
    }

    #[test]
    fn parts_pair_by_name_then_order() {
        let (a, b, c) = (ModelId::new(), ModelId::new(), ModelId::new());
        let models = [(a, "Deckel"), (b, "Boden"), (c, "Stift")];
        let (pairs, rest) = pair_parts(&models, &["Boden", "Neu", "Deckel", "Extra"]);
        assert_eq!(pairs, vec![(a, 2), (b, 0), (c, 1)]);
        assert_eq!(rest, vec![3]);

        let (pairs, rest) = pair_parts(&models[..1], &["X"]);
        assert_eq!((pairs, rest), (vec![(a, 0)], vec![]));
        let (pairs, rest) = pair_parts(&models, &["Boden"]);
        assert_eq!((pairs, rest), (vec![(b, 0)], vec![]));
    }
}
