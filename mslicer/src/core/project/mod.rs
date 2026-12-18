use std::path::PathBuf;

use crate::{
    core::project::model::{Model, ModelId},
    task::{FileDialog, ProjectLoad, ProjectSave, Task, TaskApp},
};
use common::{
    id_type,
    progress::CombinedProgress,
    slice::{Layer, SliceConfig},
};
use slicer::post_process::{
    elephant_foot_fixer::ElephantFootFixer, variable_layer_height::VariableLayerHeight,
};
use supportgen::{Preset, SupportParams};

pub mod holes;
pub mod model;
pub mod placement;
pub mod replace;
pub mod risk_overlay;
pub mod storage;
pub mod supports;
#[cfg(test)]
mod supports_tests;

#[derive(Default, Clone)]
pub struct Project {
    pub path: Option<PathBuf>,
    pub notes: String,
    /// mslicer-ai: gewähltes Harzprofil (Dateiname ohne Endung in `resins/`)
    pub resin: Option<String>,
    /// mslicer-ai: Unterhaltung des eingebauten Claude-Chats (Session-ID wird mitgespeichert)
    pub assistant: AssistantSession,
    pub slice_config: SliceConfig,
    pub support_config: SupportConfig,
    pub post_processing: PostProcessing,
    pub models: Vec<Model>,
    pub collections: Vec<Collection>,
}

/// mslicer-ai: Claude-Code-Session des Projekts. `token` ist nicht persistent und bei jedem
/// neu erzeugten/geladenen Projekt anders – so erkennt der Chat einen Projektwechsel.
#[derive(Clone, Debug)]
pub struct AssistantSession {
    pub session_id: Option<String>,
    token: u64,
}

impl Default for AssistantSession {
    fn default() -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self {
            session_id: None,
            token: NEXT.fetch_add(1, Ordering::Relaxed),
        }
    }
}

impl AssistantSession {
    pub fn with_session_id(session_id: Option<String>) -> Self {
        Self {
            session_id,
            ..Default::default()
        }
    }

    pub fn token(&self) -> u64 {
        self.token
    }
}

/// ORSA: Einstellungen für „Stützen generieren“ (Engine, Konzept Stützen v2, A5): gewähltes
/// Preset und die aktuellen Werte (Preset plus eigene Änderungen, siehe [`SupportConfig::customized`]).
#[derive(Clone)]
pub struct SupportConfig {
    pub preset: Preset,
    pub params: SupportParams,
}

impl SupportConfig {
    /// Preset wählen: Werte auf das Preset zurücksetzen (erzeugt nichts neu).
    pub fn select(&mut self, preset: Preset) {
        self.preset = preset;
        self.params = preset.params();
    }

    /// Werte weichen vom gewählten Preset ab („Normal*“).
    pub fn customized(&self) -> bool {
        !same_params(&self.params, &self.preset.params())
    }
}

/// Gleiche Parameter (über alle Felder, auch künftige der Engine).
pub fn same_params(a: &SupportParams, b: &SupportParams) -> bool {
    serde_json::to_value(a).ok() == serde_json::to_value(b).ok()
}

#[derive(Default, Clone)]
pub struct Collection {
    pub id: CollectionId,
    pub name: String,
    pub collapsed: bool,

    pub rename: RenameState, // not persistent
}

#[derive(Default, Clone)]
pub struct PostProcessing {
    pub variable_layer_height: VariableLayerHeight,
    pub elephant_foot_fixer: ElephantFootFixer,
}

#[derive(Default, Clone)]
pub enum RenameState {
    #[default]
    None,
    Starting,
    Editing,
}

impl Project {
    pub fn with_path(self, path: PathBuf) -> Self {
        Self {
            path: Some(path),
            ..self
        }
    }

    pub fn reset(&mut self, default_config: &SliceConfig) {
        self.path = None;
        self.notes.clear();
        self.resin = None;
        self.assistant = AssistantSession::default();
        self.slice_config = default_config.clone();
        self.post_processing = Default::default();
        self.models.clear();
        self.collections.clear();
    }

    pub fn model(&mut self, id: ModelId) -> Option<&mut Model> {
        self.models.iter_mut().find(|x| x.id == id)
    }

    pub fn collection(&mut self, id: CollectionId) -> Option<&mut Collection> {
        self.collections.iter_mut().find(|x| x.id == id)
    }
}

impl Project {
    pub fn load() -> FileDialog {
        FileDialog::pick_file((tr!("ORSA project"), &["mslicer"]), |_app, path, tasks| {
            tasks.push(Box::new(ProjectLoad::new(path.to_path_buf())))
        })
    }

    pub fn save(
        &self,
        callback: impl FnOnce(&mut TaskApp) -> Vec<Box<dyn Task>> + 'static,
    ) -> Box<dyn Task> {
        if let Some(path) = self.path.clone() {
            Box::new(ProjectSave::new(self.clone(), path.to_path_buf()).with_callback(callback))
        } else {
            Box::new(self.save_as(callback))
        }
    }

    pub fn save_as(
        &self,
        callback: impl FnOnce(&mut TaskApp) -> Vec<Box<dyn Task>> + 'static,
    ) -> FileDialog {
        FileDialog::save_file((tr!("ORSA project"), &["mslicer"]), |app, path, tasks| {
            let path = path.with_extension("mslicer");
            tasks.push(Box::new(
                ProjectSave::new(app.project.clone(), path.to_path_buf()).with_callback(callback),
            ));
            app.project.path = Some(path);
        })
    }
}

impl Collection {
    pub fn new(name: String) -> Self {
        Self {
            id: CollectionId::new(),
            name,
            collapsed: false,
            rename: RenameState::None,
        }
    }

    pub fn new_unnamed() -> Self {
        Self::new(tr!("Collection").into())
    }
}

impl PostProcessing {
    pub fn process(
        &self,
        config: &mut SliceConfig,
        layers: &mut Vec<Layer>,
        progress: CombinedProgress<2>,
    ) {
        self.variable_layer_height
            .post_slice(config, layers, progress[0].clone());
        self.elephant_foot_fixer
            .post_slice(config, layers, progress[1].clone());
    }
}

id_type!(CollectionId, u32);

impl PartialEq for Collection {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl Default for SupportConfig {
    fn default() -> Self {
        Self { preset: Preset::Normal, params: Preset::Normal.params() }
    }
}
