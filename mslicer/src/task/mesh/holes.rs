//! ORSA: Ablauf- und Belüftungslöcher im Hintergrund (Bedienkonzept L2, L5).
//!
//! - [`HolePreviewTask`]: Vorschläge bzw. Vorher/Nachher rechnen (Analyse + Bohren einer Kopie,
//!   bei großen Netzen Sekunden) und als Vorschau ablegen – bzw. bei geänderter Auswahl das
//!   Vorher/Nachher der offenen Vorschau ersetzen.
//! - [`DrillHoles`]: das Mesh-Boolean des Bohrens; übernommen wird im UI-Thread
//!   ([`holes::finish_drill`]), als EIN Verlaufsschritt.
//!
//! Während beider Aufgaben steht `Holes::busy` am Modell (Karte zeigt Fortschritt, Knöpfe sind
//! gesperrt).

use std::time::Instant;

use crate::{
    core::project::{
        holes::{self, DrillResult, HoleBusy, PreviewJob, PreviewOutcome},
        model::{Model, ModelId},
    },
    interface::popup::{Popup, PopupIcon},
    task::{
        PollResult, Task, TaskApp, TaskStatus,
        thread::{TaskResult, TaskThread},
    },
};

/// Rückmeldung nach dem Bohren (z. B. Antwort an den Live-Kanal).
pub type DrillDone = Box<dyn FnOnce(Result<serde_json::Value, String>)>;

/// Wofür die Vorschau-Rechnung läuft.
enum PreviewKind {
    /// neue Vorschau (ersetzt eine offene)
    New { regenerate: bool },
    /// Vorher/Nachher der offenen Vorschau für die Auswahl `selected` mit den Löchern `holes`
    /// (angehakte; verschoben bzw. Ø geändert heißt: andere Löcher, L3)
    Reselect { selected: Vec<bool>, holes: Vec<::holes::Hole> },
}

/// Vorschläge bzw. Vorher/Nachher im Hintergrund.
pub struct HolePreviewTask {
    model: ModelId,
    kind: PreviewKind,
    handle: TaskThread<Result<PreviewOutcome, String>>,
}

impl HolePreviewTask {
    fn spawn(model: &Model, job: PreviewJob, kind: PreviewKind) -> Self {
        let (mesh, faces, existing) = (model.mesh.clone(), model.visible_faces.clone(), model.holes.list().to_vec());
        Self {
            model: model.id,
            kind,
            handle: TaskThread::spawn(move || holes::compute_preview(&mesh, &faces, &existing, &job).map_err(|e| format!("{e:#}"))),
        }
    }

    /// Neue Vorschau für `job` (Vorschläge bzw. gegebene Löcher); setzt `busy`.
    pub fn new_preview(model: &mut Model, job: PreviewJob) -> Self {
        model.holes.set_busy(Some(HoleBusy::Suggesting));
        model.holes.note = None;
        // „Stützen danach neu erzeugen“: Standard an (Vincent); eine offene Vorschau behält die Wahl
        let regenerate = model.holes.preview.as_ref().is_none_or(|p| p.regenerate_supports);
        Self::spawn(model, job, PreviewKind::New { regenerate })
    }

    /// Vorher/Nachher der offenen Vorschau für die aktuelle Auswahl neu rechnen (`None` ohne
    /// Vorschau bzw. wenn es schon passt).
    pub fn reselect(model: &Model) -> Option<Self> {
        let preview = model.holes.preview.as_ref().filter(|p| p.pending())?;
        let chosen = preview.chosen();
        let selected = preview.selected.clone();
        Some(Self::spawn(model, PreviewJob::Holes(chosen.clone()), PreviewKind::Reselect { selected, holes: chosen }))
    }
}

impl Task for HolePreviewTask {
    fn poll(&mut self, app: &mut TaskApp) -> PollResult {
        let outcome = match self.handle.poll_ignore_err() {
            TaskResult::Pending => return PollResult::pending(),
            TaskResult::Completed(r) => r,
            TaskResult::Failed | TaskResult::Empty => Err(tr!("Unexpected error").to_owned()),
        };
        let Some(model) = app.project.model(self.model) else { return PollResult::complete() };
        match &self.kind {
            PreviewKind::New { regenerate } => {
                model.holes.set_busy(None);
                match outcome {
                    Ok(o) if o.holes.is_empty() => model.holes.note = o.note,
                    Ok(o) => {
                        holes::set_preview(model, o.holes, o.effects, *regenerate);
                        model.holes.last_effects.clear();
                    }
                    Err(e) => model.holes.note = Some(format!("{} {e}", tr!("Holes could not be suggested:"))),
                }
            }
            PreviewKind::Reselect { selected, holes } => {
                // nur, wenn Auswahl und Löcher noch dieselben sind (sonst läuft schon die nächste
                // Rechnung)
                if let (Some(p), Ok(o)) = (model.holes.preview.as_mut(), outcome)
                    && p.selected == *selected
                    && p.chosen() == *holes
                {
                    p.effects = o.effects;
                    p.effects_for = selected.clone();
                }
            }
        }
        PollResult::complete()
    }

    fn status(&self) -> Option<TaskStatus<'_>> {
        matches!(self.kind, PreviewKind::New { .. }).then(|| TaskStatus {
            name: tr!("Suggesting Holes").into(),
            details: None,
            progress: 0.0,
        })
    }
}

/// Löcher bohren im Hintergrund; danach Verlaufsschritt, Netz-Analyse und ggf. Stützen neu.
pub struct DrillHoles {
    model: ModelId,
    list: Vec<::holes::Hole>,
    regenerate: bool,
    effects: Vec<::holes::ZoneEffect>,
    assistant: bool,
    started: Instant,
    /// Löcher vor dem Bohren (neue bzw. geänderte zeigt die Kamera danach, H4)
    before: Vec<::holes::Hole>,
    handle: TaskThread<Result<DrillResult, String>>,
    done: Option<DrillDone>,
}

impl DrillHoles {
    /// Bohrt `list` (volle Liste, Netzkoordinaten) an `model`; `done` bekommt die Antwort (JSON
    /// wie `set_holes`) bzw. den Fehler.
    pub fn start(
        model: &mut Model,
        list: Vec<::holes::Hole>,
        regenerate: bool,
        effects: Vec<::holes::ZoneEffect>,
        assistant: bool,
        done: Option<DrillDone>,
    ) -> Self {
        model.holes.set_busy(Some(HoleBusy::Drilling));
        let (base, holes) = (model.hole_base(), list.clone());
        let before = model.holes.list().to_vec();
        Self {
            before,
            model: model.id,
            list,
            regenerate,
            effects,
            assistant,
            started: Instant::now(),
            handle: TaskThread::spawn(move || holes::drill_mesh(base, &holes).map_err(|e| format!("{e:#}"))),
            done,
        }
    }

    /// „Bohren“ der offenen Vorschau von `model` (angehakte Löcher).
    pub fn from_preview(model: &mut Model, assistant: bool, done: Option<DrillDone>) -> Result<Self, String> {
        if model.holes.busy == Some(HoleBusy::Drilling) {
            return Err(tr!("Holes are already being drilled").to_owned());
        }
        let (list, regenerate, effects) = holes::preview_list(model).map_err(|e| format!("{e:#}"))?;
        Ok(Self::start(model, list, regenerate, effects, assistant, done))
    }
}

impl Task for DrillHoles {
    fn poll(&mut self, app: &mut TaskApp) -> PollResult {
        let drilled = match self.handle.poll_ignore_err() {
            TaskResult::Pending => return PollResult::pending(),
            TaskResult::Completed(r) => r,
            TaskResult::Failed | TaskResult::Empty => Err(tr!("Unexpected error").to_owned()),
        };
        if let Some(model) = app.project.model(self.model) {
            model.holes.set_busy(None);
        }
        let result = drilled.and_then(|d| {
            let (list, effects) = (std::mem::take(&mut self.list), std::mem::take(&mut self.effects));
            holes::finish_drill(app.project, app.history, self.model, list, d, self.regenerate, effects, self.assistant)
                .map_err(|e| format!("{e:#}"))
        });
        let mut note = None;
        let (reply, tasks) = match result {
            Ok(d) => {
                note = Some(d.note.clone());
                tracing::info!("Holes drilled in {:?}: {}", self.started.elapsed(), d.reply);
                // Kamera fährt kurz zum (ersten) neuen Loch, wie bei „Zeigen“ (H4)
                if let Some(model) = app.project.models.iter().find(|m| m.id == self.model)
                    && let Some(h) = model.holes.list().iter().find(|h| !self.before.contains(h))
                {
                    crate::interface::holes::show(app.state, model, h, false);
                }
                (Ok(d.reply), d.tasks)
            }
            Err(e) => {
                tracing::warn!("Drilling holes: {e}");
                // Klick des Nutzers: Meldung; Live-Kanal: Fehler geht als Antwort zurück
                if self.done.is_none() {
                    app.popup.open(Popup::simple(tr!("Drilling failed"), PopupIcon::Error, e.clone()));
                }
                (Err(e), Vec::new())
            }
        };
        // Chat-Verlauf wie der Verlaufsschritt („Loch geändert“, „Loch entfernt“ …)
        if let Some(note) = note.filter(|_| !self.assistant) {
            app.state.chat_notes.push((note, app.history.last_step()));
        }
        if let Some(done) = self.done.take() {
            done(reply);
        }
        PollResult::complete().with_tasks(tasks)
    }

    fn status(&self) -> Option<TaskStatus<'_>> {
        Some(TaskStatus { name: tr!("Drilling Holes").into(), details: None, progress: 0.0 })
    }
}

/// Prüfungen der Engine für „Loch setzen“ im Hintergrund bauen (A) – wie die BVH; danach liegen
/// sie im Zwischenspeicher der Oberfläche (`interface::holes::HoleToolState`).
pub struct BuildHoleProbes {
    model: ModelId,
    key: holes::manual::ProbeKey,
    handle: TaskThread<holes::manual::Probes>,
}

impl BuildHoleProbes {
    pub fn new(model: &Model) -> Self {
        let input = holes::manual::probe_input(model);
        let key = input.key.clone();
        Self { model: model.id, key, handle: TaskThread::spawn(move || holes::manual::build_probes(&input)) }
    }
}

impl Task for BuildHoleProbes {
    fn poll(&mut self, app: &mut TaskApp) -> PollResult {
        match self.handle.poll_ignore_err() {
            TaskResult::Pending => PollResult::pending(),
            TaskResult::Completed(probes) => {
                app.state.hole_tool.store_probes(self.model, self.key.clone(), probes);
                PollResult::complete()
            }
            TaskResult::Failed | TaskResult::Empty => {
                app.state.hole_tool.probe_failed(self.model, &self.key);
                PollResult::complete()
            }
        }
    }
}
