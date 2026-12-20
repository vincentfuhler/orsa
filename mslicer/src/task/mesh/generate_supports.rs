//! ORSA: Stützen mit der Engine erzeugen bzw. ändern (`supportgen`, Konzept Stützen v2, A5).
//!
//! Das Menüband ruft dieselben Funktionen wie Claude (`generate`/`regenerate`/`apply_edits`)
//! mit demselben Netz (Weltlage wie `export_model`), daher gleiche Einstellungen → gleiche
//! Stützen. Gerechnet wird im Hintergrund; danach steht das Modell um Raft + Anhebung über der
//! Platte.
//!
//! Danach prüft [`CheckRisks`] den Satz im Hintergrund (`supportgen::risks_full`: Stützen und
//! Analyse – Saugnapf, Hohlraum, Harzfalle, Abzugsfläche; Halt-Karte „Risiken“).
//! Dasselbe geschieht für jeden anderen neuen Stand ohne Risikokarte (übernommene Stützen des
//! Assistenten, geladenes Projekt, entfernte Stütze): [`stale_risk_checks`] nach jedem Poll.

use clone_macro::clone;
use common::progress::Progress;
use supportgen::{Actor, EditOp, RiskMap, SupportParams, SupportReport, SupportSet};

use crate::{
    core::{
        history::{History, ModelState, StateChange},
        project::{
            Project,
            model::{Model, ModelId},
            supports::{EngineInput, Frame, Origin, SupportSummary, compute_risks},
        },
    },
    task::{
        PollResult, Task, TaskApp, TaskStatus,
        thread::{TaskResult, TaskThread},
    },
};

type Outcome = Result<(SupportSet, SupportReport, Frame), String>;

pub struct GenerateSupports {
    model: ModelId,
    name: &'static str,
    /// neu erzeugt (IDs ändern sich: Auswahl aufheben)
    regenerated: bool,
    /// Schritte: Netz vorbereitet, Stützen erzeugt
    progress: Progress,
    /// ORSA: Herkunft des Ergebnisses statt „Menüband“ (Stützen nach dem Bohren durch den
    /// Assistenten bleiben seine, H5)
    origin: Option<Origin>,
    handle: TaskThread<Outcome>,
}

/// Erzeugen wie im Menüband: bei passenden vorhandenen Stützen mit gesperrten (und
/// `keep_locked`) bleiben diese erhalten (`regenerate`), sonst neu (`generate`, Drehung 0 –
/// das Netz liegt schon in Drucklage).
pub fn run_generate(
    input: &EngineInput,
    prev: Option<&SupportSet>,
    params: &SupportParams,
    keep_locked: bool,
) -> (SupportSet, SupportReport) {
    match prev {
        Some(prev) if keep_locked && prev.locked().next().is_some() => {
            supportgen::regenerate(&input.mesh, prev, params, &input.cosmetic)
        }
        _ => {
            let (mut set, report) = supportgen::generate(&input.mesh, [0.0; 3], params, &input.cosmetic);
            if let Some(prev) = prev {
                set.rev = prev.rev + 1;
            }
            (set, report)
        }
    }
}

impl GenerateSupports {
    /// Stützen für `model` erzeugen (vorhandene ersetzen; gesperrte bleiben mit `keep_locked`).
    pub fn generate(model: &Model, params: SupportParams, keep_locked: bool) -> Self {
        let prev = model.supports.active_frame().zip(model.supports.active().cloned());
        // gesperrte Stützen behalten: im Rahmen der vorhandenen rechnen (gleiche Koordinaten)
        let keep = keep_locked && prev.as_ref().is_some_and(|(_, s)| s.locked().next().is_some());
        let placement = prev.as_ref().filter(|_| keep).map(|((f, _), _)| *f);
        let (mesh, faces) = (model.mesh.clone(), model.visible_faces.clone());
        let progress = Progress::new();
        progress.set_total(2);
        Self {
            model: model.id,
            name: tr!("Generating Supports"),
            regenerated: true,
            origin: None,
            handle: TaskThread::spawn(clone!([progress], move || {
                let input = EngineInput::new(&mesh, &faces, placement.as_ref());
                progress.add_complete(1);
                let (set, report) = run_generate(&input, prev.as_ref().map(|(_, s)| s), &params, keep);
                progress.set_finished();
                Ok((set, report, input.frame))
            })),
            progress,
        }
    }

    /// Herkunft des Ergebnisses festlegen (z. B. Assistent nach `set_holes`).
    pub fn with_origin(mut self, origin: Origin) -> Self {
        self.origin = Some(origin);
        self
    }

    /// Änderungen des Nutzers (z. B. Stütze setzen); ohne Stützen entsteht ein leerer Satz mit
    /// `params`. Neue Stützen sind gesperrt (bleiben beim Neu-Generieren).
    pub fn edit(model: &Model, ops: Vec<EditOp>, params: SupportParams) -> Self {
        let prev = model.supports.active_frame().zip(model.supports.active().cloned());
        let placement = prev.as_ref().map(|((f, _), _)| *f);
        let (mesh, faces) = (model.mesh.clone(), model.visible_faces.clone());
        let progress = Progress::new();
        progress.set_total(2);
        Self {
            model: model.id,
            name: tr!("Placing Support"),
            regenerated: false,
            origin: None,
            progress: progress.clone(),
            handle: TaskThread::spawn(move || {
                let input = EngineInput::new(&mesh, &faces, placement.as_ref());
                progress.add_complete(1);
                let mut set = match prev {
                    Some((_, set)) => set,
                    None => SupportSet::new([0.0; 3], params),
                };
                let report = supportgen::apply_edits(&input.mesh, &mut set, &ops, &input.cosmetic, Actor::User)?;
                Ok((set, report, input.frame))
            }),
        }
    }
}

impl Task for GenerateSupports {
    fn poll(&mut self, app: &mut TaskApp) -> PollResult {
        let platform = app.project.slice_config.platform_size;
        self.handle
            .poll(app, tr!("Failed to Generate Supports"))
            .into_poll_result(|outcome| {
                if self.regenerated && outcome.is_ok() {
                    app.state.selected_supports.clear();
                    // Risiko-Overlay ist nach dem Generieren an (UI/UX F5)
                    app.state.risks_hidden = false;
                }
                let Some(model) = app.project.model(self.model) else {
                    return PollResult::complete();
                };
                match outcome {
                    Ok((set, report, frame)) => {
                        let change = match self.regenerated {
                            true => StateChange::GenerateSupports,
                            false => StateChange::EditSupports,
                        };
                        adopt_result(model, app.history, change, (set, &report, frame), &platform);
                        if let Some(origin) = self.origin {
                            model.supports.set_origin(origin);
                        }
                        // Risikokarte im Hintergrund (Bericht der Erzeugung wiederverwenden)
                        if let Some(check) = CheckRisks::start(model, Some(report)) {
                            return PollResult::complete().with_task(check);
                        }
                    }
                    Err(e) => model.supports.error = Some(e),
                }
                PollResult::complete()
            })
    }

    fn status(&self) -> Option<TaskStatus<'_>> {
        Some(TaskStatus {
            name: self.name.into(),
            details: None,
            progress: self.progress.progress(),
        })
    }
}

/// Ergebnis einer Erzeugung/Änderung am Modell übernehmen: Stützen ersetzen, Modell um Raft +
/// Anhebung über die Platte (Stützen folgen dem Modell). EIN Verlaufsschritt mit Lage und
/// Stützen vorher (⌘Z stellt beides wieder her).
pub fn adopt_result(
    model: &mut Model,
    history: &mut History,
    change: StateChange,
    (set, report, frame): (SupportSet, &SupportReport, Frame),
    platform: &nalgebra::Vector3<common::units::Milimeters>,
) {
    // ORSA (T3a): Werkzeugteile bekommen weder Stützen noch Raft noch Anhebung
    if model.is_tool_part() {
        return;
    }
    let before = ModelState::of(model);
    let lift = set.model_z_offset() - frame.anchor[2];
    // Herkunft: Generieren gehört dem Menüband; Setzen ändert sie nicht (außer es gab keinen
    // passenden Satz – dann entsteht ein neuer, eigener)
    let origin = match change {
        StateChange::GenerateSupports => Origin::Ribbon,
        _ if model.supports.active().is_some() => model.supports.origin(),
        _ => Origin::Ribbon,
    };
    model.supports.replace(set, frame, origin, &model.mesh);
    model.supports.report = Some(SupportSummary::from(report));
    model.supports.error = None;
    if model.supports.active().is_some() {
        let pos = model.mesh.position();
        model.set_position(platform, pos.xy().push(lift));
    }
    history.track_state(model.id, change, before, false);
}

/// Risikokarte eines Stützen-Stands im Hintergrund (nie im UI-Thread: Verifikation und
/// Kennzahlen dauern bei großen Teilen Sekunden). Ohne Fortschrittsanzeige – die Halt-Karte
/// zeigt „Risiken werden geprüft …“.
pub struct CheckRisks {
    model: ModelId,
    epoch: u64,
    handle: TaskThread<RiskMap>,
}

impl CheckRisks {
    /// Startet die Prüfung für `model`, falls sein aktueller Stand noch keine Risikokarte hat
    /// und keine läuft. `report`: Bericht der eben gerechneten Erzeugung/Änderung (sonst wird
    /// neu verifiziert).
    pub fn start(model: &mut Model, report: Option<SupportReport>) -> Option<Self> {
        // ORSA: Werkzeugteile werden nie auf Risiken geprüft (stehen ohne Stützen auf der Platte)
        if model.is_tool_part() {
            return None;
        }
        // zuerst die billige Prüfung (läuft jeden Frame); `start_risks` verlangt passende Stützen
        let epoch = model.supports.start_risks()?;
        let set = model.supports.active()?.clone();
        let (frame, _) = model.supports.active_frame()?;
        let (mesh, faces) = (model.mesh.clone(), model.visible_faces.clone());
        Some(Self {
            model: model.id,
            epoch,
            handle: TaskThread::spawn(move || {
                let input = EngineInput::new(&mesh, &faces, Some(&frame));
                let mut map = compute_risks(&input, &set, report.as_ref());
                // Dreiecke fürs Overlay in Dreiecke des ORSA-Netzes umrechnen
                input.model_faces(&mut map);
                map
            }),
        })
    }
}

impl Task for CheckRisks {
    fn poll(&mut self, app: &mut TaskApp) -> PollResult {
        let risks = match self.handle.poll_ignore_err() {
            TaskResult::Pending => return PollResult::pending(),
            TaskResult::Completed(map) => Some(map),
            TaskResult::Failed | TaskResult::Empty => None,
        };
        if let Some(model) = app.project.model(self.model) {
            model.supports.finish_risks(self.epoch, risks);
        }
        PollResult::complete()
    }
}

/// Prüfungen für alle Stände ohne Risikokarte (übernommene, geladene, geänderte Stützen).
pub fn stale_risk_checks(project: &mut Project) -> Vec<Box<dyn Task>> {
    (project.models.iter_mut())
        .filter_map(|m| CheckRisks::start(m, None))
        .map(|t| Box::new(t) as Box<dyn Task>)
        .collect()
}

#[cfg(test)]
mod tests {
    use common::units::Milimeters;
    use nalgebra::Vector3;
    use slicer::geometry::mesh::Mesh;

    use super::*;
    use crate::core::{history::History, project::Project};

    /// Menüband „Stützen generieren“ ist EIN Schritt: ⌘Z nimmt Stützen und Anhebung zurück,
    /// Wiederholen stellt beides wieder her.
    #[test]
    fn generate_then_undo_redo() {
        let mut project = Project::default();
        project.slice_config.platform_size = Vector3::repeat(Milimeters::new(500.0));
        let platform = project.slice_config.platform_size;
        let tm = testmodels::island_hook();
        let mut model = Model::from_mesh(Mesh::new(tm.vertices.clone(), tm.faces.clone()));
        model.set_position(&platform, Vector3::new(10.0, 0.0, 0.0));
        model.align_to_bed();
        model.update_oob(&platform);
        let (id, pos0) = (model.id, model.mesh.position());
        let input = EngineInput::new(&model.mesh, &[], None);
        let (set, report) = run_generate(&input, None, &SupportParams::default(), true);
        let mut history = History::default();
        adopt_result(&mut model, &mut history, StateChange::GenerateSupports, (set, &report, input.frame), &platform);
        let (count, pos1) = (model.supports.count(), model.mesh.position());
        assert!(count > 0);
        assert!(pos1.z > pos0.z, "über Raft angehoben");
        project.models.push(model);
        assert_eq!(history.history.len(), 1);

        assert!(history.undo_in(&mut project));
        let model = project.model(id).unwrap();
        assert_eq!(model.supports.count(), 0);
        assert!(model.supports.stored().is_none());
        assert_eq!(model.mesh.position(), pos0);

        assert!(history.redo_in(&mut project));
        let model = project.model(id).unwrap();
        assert_eq!(model.supports.count(), count);
        assert_eq!(model.mesh.position(), pos1);
        assert!(model.supports.report.is_some());
    }
}
