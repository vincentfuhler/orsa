use std::{
    borrow::Cow,
    collections::{HashMap, HashSet, VecDeque},
    mem,
    time::{Duration, Instant},
};

use common::{
    color::LinearRgb,
    slice::{ExposureConfig, ExposureRemap, Height, SliceMode, Supersample},
    units::Milimeters,
};
use nalgebra::{Vector2, Vector3};
use slicer::{
    geometry::mesh::MeshId,
    post_process::{
        elephant_foot_fixer::ElephantFootFixer, variable_layer_height::VariableLayerHeight,
    },
};

use crate::{
    app_ref_type,
    core::{
        config::ui::B_PER_MIB,
        project::{
            Collection, CollectionId, Project,
            holes::HolesState,
            model::{Model, ModelId},
            supports::SupportsSnapshot,
        },
    },
};

const MAX_HISTORY: usize = 0x80; // random number i picked

/// ORSA: so lange nach „Übernehmen“ einer Lage-Vorschau zählen die Stützen, die der Assistent
/// für die neue Lage schickt, noch zum selben Verlaufsschritt (ein ⌘Z stellt beides zurück).
pub const MERGE_WINDOW: Duration = Duration::from_secs(5 * 60);

#[derive(Default)]
pub struct History {
    pub history: VecDeque<Action>,
    pub future: VecDeque<Action>,

    pub max_mesh_size: u32, // in MiB

    /// ORSA: Inhalts-Stand nach jedem Schritt in `history` bzw. `future` (gleiche Reihenfolge)
    /// und ohne Schritte (`base_mark`): Rückgängig und Wiederholen führen auf denselben Stand
    /// zurück (siehe [`Self::state`]).
    marks: VecDeque<u64>,
    future_marks: VecDeque<u64>,
    base_mark: u64,
    next_mark: u64,

    /// ORSA: feste Kennung je Schritt in `history` bzw. `future` (gleiche Reihenfolge) – bleibt,
    /// auch wenn sich eine Änderung des Assistenten dem Schritt anschließt. Ereignisse im
    /// Chat-Verlauf merken sie sich, um einen zurückgenommenen Schritt zu kennzeichnen.
    steps: VecDeque<u64>,
    future_steps: VecDeque<u64>,
    /// Zurückgenommene Schritte – auch solche, die danach mit einer neuen Änderung verfallen sind.
    undone: HashSet<u64>,
}

pub struct ActionDescription {
    pub name: Cow<'static, str>,
    pub extra: Option<Cow<'static, str>>,
}

app_ref_type!(History, history);

#[derive(Clone, PartialEq)]
pub enum Action {
    Model {
        id: ModelId,
        action: ModelAction,
    },
    SliceConfig(SliceConfigAction),

    ModelAdded {
        id: ModelId,
    },
    ModelRemoved {
        index: usize,
        model: Box<Model>,
    },
    CollectionAdded {
        id: CollectionId,
    },
    CollectionRemoved {
        index: usize,
        collection: Collection,
    },
    /// ORSA: Lage und Stützen eines Modells in einem Schritt (Lage übernehmen, Stützen
    /// generieren/setzen/löschen, Stützen vom Assistenten). `state` ist der Stand, den
    /// Rückgängig wiederherstellt; `merge_until`: bis dahin gehen weitere Änderungen des
    /// Assistenten an diesem Modell im selben Schritt auf (siehe [`History::track_state`]).
    ModelState {
        id: ModelId,
        change: StateChange,
        state: Box<ModelState>,
        merge_until: Option<Instant>,
    },
    /// ORSA: Modelle durch eine neu geladene Fassung ihrer Datei ersetzt (gleiche Id).
    /// `models` sind die jeweils anderen Fassungen (Rückgängig tauscht sie zurück). Stützen, die
    /// für `regen` danach neu erzeugt werden, gehen im selben Schritt auf (bis `merge_until`).
    ModelsReplaced {
        models: Vec<Model>,
        regen: Vec<ModelId>,
        merge_until: Option<Instant>,
    },
    /// ORSA: mehrere Modelle in EINEM Schritt eingefügt (Kalibrier-Testkörper), optional mit
    /// eigener Sammlung. Rückgängig entfernt alle zusammen.
    ModelsAdded {
        ids: Vec<ModelId>,
        collection: Option<CollectionId>,
    },
    /// ORSA: Gegenstück zu [`Action::ModelsAdded`]: die entfernten Modelle (mit Index) und
    /// ihre Sammlung.
    ModelsRemoved {
        models: Vec<(usize, Model)>,
        collection: Option<(usize, Collection)>,
    },
}

/// ORSA: Anlass eines [`Action::ModelState`] (Beschriftung im Verlauf).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StateChange {
    ApplyPlacement,
    GenerateSupports,
    EditSupports,
    DeleteSupports,
    /// Änderung des Assistenten; die Art kommt aus Vorher/Nachher ([`AssistantChange::between`])
    Assistant(AssistantChange),
    /// Löcher gebohrt bzw. entfernt (`assistant`: über den Live-Kanal); danach neu erzeugte
    /// Stützen gehen im selben Schritt auf
    /// `one`: genau ein Loch betroffen („Loch gebohrt“ statt „Löcher gebohrt“, L3)
    Holes { kind: HoleChange, assistant: bool, one: bool },
}

/// ORSA: Art einer Loch-Änderung (Verlauf).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HoleChange {
    Drilled,
    Removed,
    Changed,
}

impl HoleChange {
    /// Art aus Anzahl vorher und nachher.
    pub fn between(before: usize, after: usize) -> Self {
        match after.cmp(&before) {
            std::cmp::Ordering::Greater => Self::Drilled,
            std::cmp::Ordering::Less => Self::Removed,
            std::cmp::Ordering::Equal => Self::Changed,
        }
    }
}

/// ORSA: Art einer Änderung des Assistenten (konkreter Text im Verlauf).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssistantChange {
    /// Lage (Drehung oder nur Position) geändert
    Placement,
    /// Stützen neu (vorher keine)
    SupportsCreated,
    /// Stützen geändert
    SupportsChanged,
    /// Stützen entfernt
    SupportsRemoved,
    /// sonst (nicht erkennbar)
    Other,
}

impl AssistantChange {
    /// Art der Änderung von `before` nach `after`: Drehung → Lage; sonst zählen die Stützen
    /// (neu/entfernt/geändert); nur verschoben → Lage.
    pub fn between(before: &ModelState, after: &ModelState) -> Self {
        let supports = !before.supports.same_set(&after.supports);
        let (a, b) = (before.supports.count(), after.supports.count());
        if before.rotation != after.rotation {
            Self::Placement
        } else if supports && a == 0 && b > 0 {
            Self::SupportsCreated
        } else if supports && b == 0 && a > 0 {
            Self::SupportsRemoved
        } else if supports {
            Self::SupportsChanged
        } else if before.position != after.position {
            Self::Placement
        } else {
            Self::Other
        }
    }
}

/// ORSA: Lage (Position, Drehung), Stützen und Löcher (samt gebohrtem Netz) eines Modells.
#[derive(Clone, PartialEq)]
pub struct ModelState {
    pub position: Vector3<f32>,
    pub rotation: Vector3<f32>,
    pub supports: SupportsSnapshot,
    pub holes: HolesState,
}

impl ModelState {
    pub fn of(model: &Model) -> Self {
        Self {
            position: model.mesh.position(),
            rotation: model.mesh.rotation(),
            supports: model.supports.snapshot(),
            holes: HolesState::of(model),
        }
    }

    /// Stellt den Stand am Modell her (Stützen-Stand neu: Risikokarte wird neu berechnet).
    pub fn apply(self, model: &mut Model, platform: &Vector3<Milimeters>) {
        self.holes.apply(model, platform);
        model.set_rotation(platform, self.rotation);
        model.set_position(platform, self.position);
        model.supports.restore(self.supports, &model.mesh);
    }
}

#[derive(Clone, PartialEq)]
pub enum SliceConfigAction {
    Mode(SliceMode),
    /// ORSA: Druckerwechsel – Auflösung und Bauraum zusammen (ein ⌘Z)
    Platform(Vector2<u32>, Vector3<Milimeters>),
    PlatformResolution(Vector2<u32>),
    PlatformSize(Vector3<Milimeters>),
    SliceHeight(Milimeters),
    Supersample(Supersample),
    FirstLayers(Height),
    TransitionLayers(Height),
    NormalExposure(ExposureConfig),
    FirstExposure(ExposureConfig),
    ExposureRemap(ExposureRemap),
    VariableLayerHeight(VariableLayerHeight),
    ElephantFootFixer(ElephantFootFixer),
}

#[derive(Debug, Clone, PartialEq)]
pub enum ModelAction {
    Name(String),
    Color(LinearRgb<f32>),
    Hidden(bool),
    Position(Vector3<f32>),
    Scale(Vector3<f32>),
    Rotation(Vector3<f32>),
    RelativeExposure(u8),
    Collection(Option<CollectionId>),
    Move(usize, Option<CollectionId>),
    /// mslicer-ai: Lage und Drehung zusammen (Ausrichtung durch den Assistenten)
    Transform(Vector3<f32>, Vector3<f32>),
    /// mslicer-ai: Sichtflächen (Regionen aus Dreiecks-Indizes)
    VisibleFaces(Vec<Vec<u32>>),
}

impl History {
    pub fn clear(&mut self) {
        self.future.clear();
        self.history.clear();
        self.marks.clear();
        self.future_marks.clear();
        self.base_mark = self.fresh_mark();
        self.steps.clear();
        self.future_steps.clear();
    }

    /// ORSA: Kennung des letzten (geltenden) Schritts – für ein Ereignis im Chat-Verlauf, das zu
    /// ihm gehört („Löcher gebohrt: 1“).
    pub fn last_step(&self) -> Option<u64> {
        self.steps.back().copied()
    }

    /// ORSA: Ist der Schritt `step` ([`Self::last_step`]) zurückgenommen (⌘Z, auch wenn er
    /// danach nicht mehr wiederholbar ist)? Nach Wiederholen wieder `false`.
    pub fn is_undone(&self, step: u64) -> bool {
        self.undone.contains(&step)
    }

    /// ORSA: Inhalts-Stand des Projekts: ändert sich mit jeder Änderung über den Verlauf (neuer
    /// Schritt, auch ein in den vorigen aufgegangener, Rückgängig, Wiederholen), ist aber wieder
    /// derselbe, wenn derselbe Stand wieder erreicht ist (Rückgängig und danach Wiederholen).
    /// Claudes Rückfragen merken sich ihn: nach einer Änderung veraltet, nach ⌘Z ⇧⌘Z wieder gültig.
    pub fn state(&self) -> u64 {
        self.marks.back().copied().unwrap_or(self.base_mark)
    }

    fn fresh_mark(&mut self) -> u64 {
        self.next_mark += 1;
        self.next_mark
    }

    /// Eine Änderung außerhalb der Schritte (z. B. Entfernen eines zu großen Modells ohne
    /// Verlaufseintrag): kein früherer Stand ist mehr erreichbar.
    fn invalidate_marks(&mut self) {
        let mut marks = mem::take(&mut self.marks);
        let mut future = mem::take(&mut self.future_marks);
        for m in marks.iter_mut().chain(future.iter_mut()) {
            *m = self.fresh_mark();
        }
        self.base_mark = self.fresh_mark();
        (self.marks, self.future_marks) = (marks, future);
    }

    pub fn can_undo(&self) -> bool {
        !self.history.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.future.is_empty()
    }

    /// Ensure the list of past and future actions is not greater than
    /// MAX_HISTORY.
    fn constrain_size(&mut self) {
        while self.history.len() >= MAX_HISTORY {
            self.history.pop_front();
            if let Some(mark) = self.marks.pop_front() {
                self.base_mark = mark;
            }
            self.steps.pop_front();
        }

        while self.future.len() >= MAX_HISTORY {
            self.future.pop_front();
            self.future_marks.pop_front();
            self.future_steps.pop_front();
        }
    }

    pub fn set_max_mesh_size(&mut self, mib: u32) {
        self.max_mesh_size = mib;
    }

    pub fn track(&mut self, action: Action) {
        let too_big = |m: &Model| (m.mesh.memory_size() / B_PER_MIB) as u32 > self.max_mesh_size;
        let skip = match &action {
            Action::ModelRemoved { model, .. } => too_big(model),
            Action::ModelsReplaced { models, .. } => models.iter().any(too_big),
            Action::ModelsRemoved { models, .. } => models.iter().any(|(_, m)| too_big(m)),
            _ => false,
        };
        if skip {
            self.invalidate_marks();
            return;
        }

        self.constrain_size();
        self.history.push_back(action);
        let mark = self.fresh_mark();
        self.marks.push_back(mark);
        let step = self.fresh_mark();
        self.steps.push_back(step);
        self.future.clear();
        self.future_marks.clear();
        // nicht mehr wiederholbar: bleiben in `undone`
        self.future_steps.clear();
    }

    pub fn track_model(&mut self, id: ModelId, action: ModelAction) {
        self.track(Action::Model { id, action });
    }

    /// ORSA: Lage/Stützen von Modell `id` geändert, `before` = Stand vorher. Ist der letzte
    /// Schritt ein noch offenes „Übernehmen“ desselben Modells, geht eine Änderung des
    /// Assistenten darin auf (Stand vorher bleibt der von vor dem Übernehmen; danach ist der
    /// Schritt geschlossen). `mergeable`: Änderungen des Assistenten dürfen sich noch
    /// [`MERGE_WINDOW`] lang anschließen.
    pub fn track_state(&mut self, id: ModelId, change: StateChange, before: ModelState, mergeable: bool) {
        // nach dem Ersetzen neu erzeugte Stützen gehören zum Schritt des Ersetzens
        if change == StateChange::GenerateSupports
            && let Some(Action::ModelsReplaced { regen, merge_until, .. }) = self.history.back_mut()
            && regen.contains(&id)
            && merge_until.is_some_and(|t| Instant::now() < t)
        {
            regen.retain(|r| *r != id);
            let mark = self.fresh_mark();
            match self.marks.back_mut() {
                Some(m) => *m = mark,
                None => self.base_mark = mark,
            }
            return;
        }
        // nach dem Bohren neu erzeugte Stützen gehören zum Schritt der Löcher
        let after_holes = change == StateChange::GenerateSupports
            && matches!(self.history.back(), Some(Action::ModelState { change: StateChange::Holes { .. }, .. }));
        if (matches!(change, StateChange::Assistant(_)) || after_holes)
            && let Some(Action::ModelState { id: top, merge_until, .. }) = self.history.back_mut()
            && *top == id
            && merge_until.is_some_and(|t| Instant::now() < t)
        {
            *merge_until = None;
                // der Schritt hat jetzt einen anderen Inhalt
            let mark = self.fresh_mark();
            match self.marks.back_mut() {
                Some(m) => *m = mark,
                None => self.base_mark = mark,
            }
            return;
        }
        let merge_until = mergeable.then(|| Instant::now() + MERGE_WINDOW);
        self.track(Action::ModelState { id, change, state: Box::new(before), merge_until });
    }

    /// Rückgängig am Projekt (ohne übrige App); `true`, wenn ein Schritt zurückgenommen wurde.
    pub fn undo_in(&mut self, project: &mut Project) -> bool {
        let Some(action) = self.history.pop_back() else { return false };
        let mark = self.marks.pop_back().unwrap_or_else(|| self.fresh_mark());
        let step = self.steps.pop_back().unwrap_or_else(|| self.fresh_mark());
        self.undone.insert(step);
        if let Some(redo) = action.undo(project) {
            self.constrain_size();
            self.future.push_back(redo);
            self.future_marks.push_back(mark);
            self.future_steps.push_back(step);
        }
        true
    }

    /// Wiederholen am Projekt (ohne übrige App).
    pub fn redo_in(&mut self, project: &mut Project) -> bool {
        let Some(action) = self.future.pop_back() else { return false };
        let mark = self.future_marks.pop_back().unwrap_or_else(|| self.fresh_mark());
        let step = self.future_steps.pop_back().unwrap_or_else(|| self.fresh_mark());
        if let Some(redo) = action.undo(project) {
            self.constrain_size();
            self.history.push_back(redo);
            self.marks.push_back(mark);
            self.steps.push_back(step);
            self.undone.remove(&step);
        }
        true
    }

    pub fn memory_size(&self, loaded_models: &HashMap<MeshId, usize>) -> usize {
        let mut models = 0;
        for action in self.history.iter().chain(self.future.iter()) {
            let held: Vec<&Model> = match action {
                Action::ModelRemoved { model, .. } => vec![&**model],
                Action::ModelsReplaced { models, .. } => models.iter().collect(),
                Action::ModelsRemoved { models, .. } => models.iter().map(|(_, m)| m).collect(),
                _ => Vec::new(),
            };
            for model in held {
                if !loaded_models.contains_key(&model.mesh.mesh_id()) {
                    models += model.mesh_memory_size();
                }
            }
        }

        (self.future.capacity() + self.history.capacity()) * mem::size_of::<Action>() + models
    }
}

/// ORSA: Modell, das ⌘Z auf `action` wiederherstellt (gelöschtes Modell) – es wird danach
/// ausgewählt.
pub fn restored_by_undo(action: Option<&Action>) -> Option<ModelId> {
    match action {
        Some(Action::ModelRemoved { model, .. }) => Some(model.id),
        _ => None,
    }
}

/// ORSA: Ändert `action` die Plattform (Druckerwechsel, eigene Maße)?
fn is_platform_change(action: Option<&Action>) -> bool {
    matches!(
        action,
        Some(Action::SliceConfig(
            SliceConfigAction::Platform(..) | SliceConfigAction::PlatformSize(_) | SliceConfigAction::PlatformResolution(_)
        ))
    )
}

impl<'a> HistoryRef<'a> {
    pub fn undo(&mut self) {
        let stand = matches!(self.history.back(), Some(Action::ModelState { .. }));
        // ORSA: ein wiederhergestelltes Modell ist danach ausgewählt (wie vor dem Löschen)
        let restored = restored_by_undo(self.history.back());
        let platform = is_platform_change(self.history.back());
        let app = &mut *self.app;
        app.history.undo_in(&mut app.project);
        if platform {
            crate::interface::printer_select::sync_after_history(app);
        }
        if let Some(id) = restored
            && app.project.models.iter().any(|m| m.id == id)
        {
            app.state.selected.select_model(id);
        }
        // ORSA: Stützen-IDs der Auswahl gehören evtl. nicht mehr zum Stand, die Halt-Karte des
        // Assistenten ebenso nicht (sonst stünde nach ⌘Z noch die alte Anzahl da)
        if stand {
            app.state.selected_supports.clear();
            if let Some(live) = app.live.as_mut() {
                live.forget_card("supports");
            }
        }
    }

    pub fn redo(&mut self) {
        let stand = matches!(self.future.back(), Some(Action::ModelState { .. }));
        let platform = is_platform_change(self.future.back());
        let app = &mut *self.app;
        app.history.redo_in(&mut app.project);
        if platform {
            crate::interface::printer_select::sync_after_history(app);
        }
        if stand {
            app.state.selected_supports.clear();
            if let Some(live) = app.live.as_mut() {
                live.forget_card("supports");
            }
        }
    }

    pub fn undo_to(&mut self, index: usize) {
        while self.history.len() > index {
            self.undo();
        }
    }

    pub fn redo_to(&mut self, index: usize) {
        while self.future.len() > index {
            self.redo();
        }
    }
}

impl ActionDescription {
    pub fn new(name: &'static str) -> Self {
        Self {
            name: Cow::Borrowed(name),
            extra: None,
        }
    }

    pub fn with_extra(self, extra: impl Into<Cow<'static, str>>) -> Self {
        Self {
            extra: Some(extra.into()),
            ..self
        }
    }
}

impl Action {
    pub fn description(&self) -> ActionDescription {
        match self {
            Self::Model { action, .. } => action.description(),
            Self::SliceConfig(action) => action.description(),
            Self::ModelAdded { .. } => ActionDescription::new(tr!("Loaded Model")),
            Self::ModelRemoved { model, .. } => {
                ActionDescription::new(tr!("Removed Model")).with_extra(model.name.clone())
            }
            Self::ModelsReplaced { models, .. } => {
                let names: Vec<&str> = models.iter().map(|m| m.name.as_str()).collect();
                ActionDescription::new(tr!("Replaced Model")).with_extra(names.join(", "))
            }
            Self::ModelsAdded { ids, .. } => ActionDescription::new(tr!("Added Models")).with_extra(ids.len().to_string()),
            Self::ModelsRemoved { models, .. } => ActionDescription::new(tr!("Removed Models")).with_extra(models.len().to_string()),
            Self::CollectionAdded { .. } => ActionDescription::new(tr!("Created Collection")),
            Self::CollectionRemoved { collection, .. } => {
                ActionDescription::new(tr!("Removed Collection")).with_extra(collection.name.clone())
            }
            Self::ModelState { change, .. } => ActionDescription::new(match change {
                StateChange::ApplyPlacement => tr!("Applied Placement"),
                StateChange::GenerateSupports => tr!("Generated Supports"),
                StateChange::EditSupports => tr!("Placed Support"),
                StateChange::DeleteSupports => tr!("Deleted Supports"),
                StateChange::Assistant(kind) => match kind {
                    AssistantChange::Placement => tr!("Applied Placement (Assistant)"),
                    AssistantChange::SupportsCreated => tr!("Created Supports (Assistant)"),
                    AssistantChange::SupportsChanged => tr!("Changed Supports (Assistant)"),
                    AssistantChange::SupportsRemoved => tr!("Removed Supports (Assistant)"),
                    AssistantChange::Other => tr!("Changed by Assistant"),
                },
                StateChange::Holes { kind, assistant: false, one: true } => match kind {
                    HoleChange::Drilled => tr!("Drilled Hole"),
                    HoleChange::Removed => tr!("Removed Hole"),
                    HoleChange::Changed => tr!("Changed Hole"),
                },
                StateChange::Holes { kind, assistant, .. } => match (kind, assistant) {
                    (HoleChange::Drilled, false) => tr!("Drilled Holes"),
                    (HoleChange::Removed, false) => tr!("Removed Holes"),
                    (HoleChange::Changed, false) => tr!("Changed Holes"),
                    (HoleChange::Drilled, true) => tr!("Drilled Holes (Assistant)"),
                    (HoleChange::Removed, true) => tr!("Removed Holes (Assistant)"),
                    (HoleChange::Changed, true) => tr!("Changed Holes (Assistant)"),
                },
            }),
        }
    }

    pub fn undo(self, project: &mut Project) -> Option<Action> {
        let app = project;
        match self {
            Self::Model { id, action } => action
                .undo(app, id)
                .map(|action| Self::Model { id, action }),
            Self::ModelState { id, change, state, .. } => {
                let platform = app.slice_config.platform_size;
                let model = app.models.iter_mut().find(|m| m.id == id)?;
                let current = ModelState::of(model);
                state.apply(model, &platform);
                Some(Self::ModelState { id, change, state: Box::new(current), merge_until: None })
            }
            Self::ModelsReplaced { models, .. } => {
                // jede Fassung behält ihre Lage, Stützen und Analyse – nur tauschen
                let mut other = Vec::new();
                for model in models {
                    if let Some(slot) = app.models.iter_mut().find(|m| m.id == model.id) {
                        other.push(mem::replace(slot, model));
                    }
                }
                (!other.is_empty()).then_some(Self::ModelsReplaced { models: other, regen: Vec::new(), merge_until: None })
            }
            Self::ModelAdded { id } => {
                let index = app.models.iter().position(|x| x.id == id)?;
                let model = Box::new(app.models.remove(index));
                Some(Self::ModelRemoved { index, model })
            }
            Self::ModelRemoved { index, model } => {
                let id = model.id;
                let index = index.min(app.models.len());
                app.models.insert(index, *model);
                Some(Self::ModelAdded { id })
            }
            Self::ModelsAdded { ids, collection } => {
                let mut models = Vec::new();
                // von hinten, damit die Indizes beim Wiedereinfügen (vorwärts) stimmen
                for index in (0..app.models.len()).rev() {
                    if ids.contains(&app.models[index].id) {
                        models.push((index, app.models.remove(index)));
                    }
                }
                models.reverse();
                let collection = collection.and_then(|id| {
                    let index = app.collections.iter().position(|x| x.id == id)?;
                    Some((index, app.collections.remove(index)))
                });
                (!models.is_empty() || collection.is_some()).then_some(Self::ModelsRemoved { models, collection })
            }
            Self::ModelsRemoved { models, collection } => {
                let collection = collection.map(|(index, collection)| {
                    let id = collection.id;
                    app.collections.insert(index.min(app.collections.len()), collection);
                    id
                });
                let mut ids = Vec::new();
                for (index, model) in models {
                    ids.push(model.id);
                    app.models.insert(index.min(app.models.len()), model);
                }
                Some(Self::ModelsAdded { ids, collection })
            }
            Self::CollectionAdded { id } => {
                let index = app.collections.iter().position(|x| x.id == id)?;
                let collection = app.collections.remove(index);
                Some(Self::CollectionRemoved { index, collection })
            }
            Self::CollectionRemoved { index, collection } => {
                let id = collection.id;
                let index = index.min(app.collections.len());
                app.collections.insert(index, collection);
                Some(Self::CollectionAdded { id })
            }
            Self::SliceConfig(action) => action.undo(app).map(Action::SliceConfig),
        }
    }
}

impl SliceConfigAction {
    pub fn description(&self) -> ActionDescription {
        match self {
            Self::Mode(_) => ActionDescription::new(tr!("Changed Slice Mode")),
            Self::Platform(..) => ActionDescription::new(tr!("Changed Printer")),
            Self::PlatformResolution(_) => ActionDescription::new(tr!("Changed Platform Resolution")),
            Self::PlatformSize(_) => ActionDescription::new(tr!("Changed Platform Size")),
            Self::SliceHeight(_) => ActionDescription::new(tr!("Changed Slice Height")),
            Self::Supersample(_) => ActionDescription::new(tr!("Changed Anti Aliasing")),
            Self::FirstLayers(_) => ActionDescription::new(tr!("Changed First Layers")),
            Self::TransitionLayers(_) => ActionDescription::new(tr!("Changed Transition Layers")),
            Self::NormalExposure(_) => ActionDescription::new(tr!("Changed Normal Layer Exposure")),
            Self::FirstExposure(_) => ActionDescription::new(tr!("Changed First Layer Exposure")),
            Self::ExposureRemap(_) => ActionDescription::new(tr!("Changed Exposure Remapping")),
            Self::VariableLayerHeight(_) => ActionDescription::new(tr!("Changed Variable Layer Height")),
            Self::ElephantFootFixer(_) => ActionDescription::new(tr!("Changed Elephant Foot Fixer")),
        }
    }

    pub fn undo(self, app: &mut Project) -> Option<SliceConfigAction> {
        let slice_config = &mut app.slice_config;
        let post_processing = &mut app.post_processing;

        Some(match self {
            Self::Mode(mode) => Self::Mode(mem::replace(&mut slice_config.mode, mode)),
            Self::Platform(resolution, size) => {
                let old = Self::Platform(
                    mem::replace(&mut slice_config.platform_resolution, resolution),
                    mem::replace(&mut slice_config.platform_size, size),
                );
                // ORSA: „außerhalb des Bauraums“ passend zur zurückgeholten Platte
                (app.models.iter_mut()).for_each(|m| m.update_oob(&size));
                old
            }
            Self::PlatformResolution(resolution) => Self::PlatformResolution(mem::replace(
                &mut slice_config.platform_resolution,
                resolution,
            )),
            Self::PlatformSize(size) => {
                Self::PlatformSize(mem::replace(&mut slice_config.platform_size, size))
            }
            Self::SliceHeight(height) => {
                Self::SliceHeight(mem::replace(&mut slice_config.slice_height, height))
            }
            Self::Supersample(supersample) => {
                Self::Supersample(mem::replace(&mut slice_config.supersample, supersample))
            }
            Self::FirstLayers(layers) => {
                Self::FirstLayers(mem::replace(&mut slice_config.first_layers, layers))
            }
            Self::TransitionLayers(layers) => {
                Self::TransitionLayers(mem::replace(&mut slice_config.transition_layers, layers))
            }
            Self::NormalExposure(config) => {
                Self::NormalExposure(mem::replace(&mut slice_config.exposure_config, config))
            }
            Self::FirstExposure(config) => Self::FirstExposure(mem::replace(
                &mut slice_config.first_exposure_config,
                config,
            )),
            Self::ExposureRemap(remap) => {
                Self::ExposureRemap(mem::replace(&mut slice_config.exposure_remap, remap))
            }
            Self::VariableLayerHeight(value) => Self::VariableLayerHeight(mem::replace(
                &mut post_processing.variable_layer_height,
                value,
            )),
            Self::ElephantFootFixer(value) => Self::ElephantFootFixer(mem::replace(
                &mut post_processing.elephant_foot_fixer,
                value,
            )),
        })
    }
}

impl ModelAction {
    pub fn description(&self) -> ActionDescription {
        match self {
            Self::Name(name) => ActionDescription::new(tr!("Renamed Model")).with_extra(name.clone()),
            Self::Color(_) => ActionDescription::new(tr!("Changed Model Color")),
            Self::Hidden(hide) => {
                ActionDescription::new(if *hide { tr!("Showed Model") } else { tr!("Hid Model") })
            }
            Self::Position(_) => ActionDescription::new(tr!("Moved Model")),
            Self::Scale(_) => ActionDescription::new(tr!("Scaled Model")),
            Self::Rotation(_) => ActionDescription::new(tr!("Rotated Model")),
            Self::RelativeExposure(_) => ActionDescription::new(tr!("Changed Model Exposure")),
            Self::Collection(_) => ActionDescription::new(tr!("Changed Model Collection")),
            Self::Move(..) => ActionDescription::new(tr!("Moved Model")),
            Self::Transform(..) => ActionDescription::new(tr!("Oriented by Assistant")),
            Self::VisibleFaces(_) => ActionDescription::new(tr!("Changed Visible Faces")),
        }
    }

    /// Undoes the model action on the specified model, returning an action to
    /// revert the undo (redo) if the model was found.
    pub fn undo(self, app: &mut Project, model_id: ModelId) -> Option<ModelAction> {
        let model = app.models.iter_mut().find(|x| x.id == model_id)?;
        let platform_size = &app.slice_config.platform_size;

        Some(match self {
            Self::Name(name) => Self::Name(mem::replace(&mut model.name, name)),
            Self::Color(color) => Self::Color(mem::replace(&mut model.color, color)),
            Self::Hidden(hide) => Self::Hidden(mem::replace(&mut model.hidden, hide)),
            Self::Position(matrix) => {
                let old = model.mesh.position();
                model.set_position(platform_size, matrix);
                Self::Position(old)
            }
            Self::Scale(matrix) => {
                let old = model.mesh.scale();
                model.set_scale(platform_size, matrix);
                Self::Scale(old)
            }
            Self::Rotation(matrix) => {
                let old = model.mesh.rotation();
                model.set_rotation(platform_size, matrix);
                Self::Rotation(old)
            }
            Self::RelativeExposure(exposure) => {
                Self::RelativeExposure(mem::replace(&mut model.exposure, exposure))
            }
            Self::Collection(collection) => {
                Self::Collection(mem::replace(&mut model.collection, collection))
            }
            Self::Transform(position, rotation) => {
                let old = (model.mesh.position(), model.mesh.rotation());
                model.set_rotation(platform_size, rotation);
                model.set_position(platform_size, position);
                Self::Transform(old.0, old.1)
            }
            Self::VisibleFaces(regions) => {
                Self::VisibleFaces(mem::replace(&mut model.visible_faces, regions))
            }
            Self::Move(index, collection) => {
                let current_index = app.models.iter().position(|x| x.id == model_id)?;
                let mut model = app.models.remove(current_index);
                let old_collection = mem::replace(&mut model.collection, collection);
                let index = index.min(app.models.len());
                app.models.insert(index, model);
                return Some(Self::Move(current_index, old_collection));
            }
        })
    }
}

impl From<SliceConfigAction> for Action {
    fn from(value: SliceConfigAction) -> Self {
        Self::SliceConfig(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ORSA (T17): Der Inhalts-Stand ist nach Rückgängig und Wiederholen derselbe wie vorher;
    /// eine neue Änderung ergibt einen neuen Stand, auch nach Rückgängig.
    #[test]
    fn state_returns_after_undo_and_redo() {
        let mut project = Project::default();
        let mut history = History::default();
        let empty = history.state();
        history.track(SliceConfigAction::Supersample(Supersample::default()).into());
        let one = history.state();
        history.track(SliceConfigAction::Supersample(Supersample::default()).into());
        let two = history.state();
        assert!(empty != one && one != two && empty != two);
        assert!(history.undo_in(&mut project));
        assert_eq!(history.state(), one);
        assert!(history.undo_in(&mut project));
        assert_eq!(history.state(), empty);
        assert!(history.redo_in(&mut project));
        assert!(history.redo_in(&mut project));
        assert_eq!(history.state(), two, "⌘Z ⌘Z ⇧⌘Z ⇧⌘Z = Stand der Frage");
        assert!(!history.redo_in(&mut project), "nichts zu wiederholen");
        assert_eq!(history.state(), two);
        assert!(history.undo_in(&mut project));
        history.track(SliceConfigAction::Supersample(Supersample::default()).into());
        assert!(![empty, one, two].contains(&history.state()), "neue Änderung, neuer Stand");
        history.clear();
        assert!(![empty, one, two].contains(&history.state()));
    }

    /// ORSA (U5): Ein Schritt behält seine Kennung, auch wenn sich eine Änderung anschließt;
    /// ⌘Z kennzeichnet ihn als zurückgenommen, ⇧⌘Z hebt das auf; eine neue Änderung nach ⌘Z
    /// lässt ihn zurückgenommen (nicht mehr wiederholbar).
    #[test]
    fn steps_know_whether_they_are_undone() {
        let mut project = Project::default();
        let mut history = History::default();
        assert_eq!(history.last_step(), None);
        history.track(SliceConfigAction::Supersample(Supersample::default()).into());
        let first = history.last_step().unwrap();
        history.track(SliceConfigAction::Supersample(Supersample::default()).into());
        let second = history.last_step().unwrap();
        assert!(first != second && !history.is_undone(first) && !history.is_undone(second));
        assert!(history.undo_in(&mut project));
        assert!(history.is_undone(second) && !history.is_undone(first));
        assert_eq!(history.last_step(), Some(first));
        assert!(history.redo_in(&mut project));
        assert!(!history.is_undone(second));
        assert_eq!(history.last_step(), Some(second));
        assert!(history.undo_in(&mut project));
        history.track(SliceConfigAction::Supersample(Supersample::default()).into());
        assert!(history.is_undone(second), "verfallen: bleibt zurückgenommen");
        assert!(!history.is_undone(first) && history.last_step() != Some(second));

        // angeschlossene Änderung des Assistenten: gleicher Schritt
        let model = Model::from_mesh(slicer::geometry::mesh::Mesh::new(vec![nalgebra::Vector3::zeros(); 3], vec![[0, 1, 2]]));
        let state = ModelState::of(&model);
        history.track_state(model.id, StateChange::ApplyPlacement, state.clone(), true);
        let applied = history.last_step().unwrap();
        history.track_state(model.id, StateChange::Assistant(AssistantChange::SupportsCreated), state, false);
        assert_eq!(history.last_step(), Some(applied));
    }

    /// ORSA: Ersetzen ist EIN Schritt; die danach neu erzeugten Stützen gehen darin auf
    /// (einmal je Modell), Rückgängig/Wiederholen tauschen die Fassungen.
    #[test]
    fn replace_is_one_step_with_regenerated_supports() {
        let tri = |x: f32| slicer::geometry::mesh::Mesh::new(vec![nalgebra::Vector3::new(x, 0.0, 0.0); 3], vec![[0, 1, 2]]);
        let mut project = Project::default();
        let old = Model::from_mesh(tri(1.0)).with_name("alt".into());
        let id = old.id;
        let mut new = Model::from_mesh(tri(2.0)).with_name("neu".into());
        new.id = id;
        project.models.push(new);
        let mut history = History::default();
        let until = Some(Instant::now() + MERGE_WINDOW);
        history.track(Action::ModelsReplaced { models: vec![old], regen: vec![id], merge_until: until });
        let step = history.last_step();
        let state = ModelState::of(&project.models[0]);
        history.track_state(id, StateChange::GenerateSupports, state.clone(), false);
        assert_eq!(history.history.len(), 1, "Stützen gehören zum Ersetzen");
        assert_eq!(history.last_step(), step);
        history.track_state(id, StateChange::GenerateSupports, state, false);
        assert_eq!(history.history.len(), 2, "späteres Erzeugen ist ein eigener Schritt");

        assert!(history.undo_in(&mut project));
        assert!(history.undo_in(&mut project));
        assert_eq!(project.models[0].name, "alt");
        assert_eq!(project.models[0].id, id);
        assert!(history.redo_in(&mut project));
        assert_eq!(project.models[0].name, "neu");
    }
}
