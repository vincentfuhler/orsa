use std::path::PathBuf;

use egui::{Context, ViewportCommand};
use egui_tracing::EventCollector;
use egui_wgpu::RenderState;
use nalgebra::Vector3;
use remote_print::manager::RemotePrintManager;
use tracing::{info, warn};

use crate::{
    core::{
        config::{Config, printers::selected_printer},
        history::History,
        project::Project,
        slice::SliceOperation,
        state::{RemotePrintConnectStatus, UiState, WorkspaceHover},
    },
    interface::{
        self,
        panels::{self, Panels},
        popup::{PopupManager, confirm_unsaved},
    },
    render::{
        Gcx,
        camera::{Camera, spacenav::SpaceNav},
        workspace::model,
    },
    task::{PrinterScan, RecentsCheck, TaskManager, update_check_if_scheduled},
    util::fps_tracker::FpsTracker,
};

pub mod calibration;
pub mod cell_mesh;
pub mod config;
pub mod history;
pub mod official_resins;
pub mod project;
pub mod resins;
pub mod selected;
pub mod slice;
pub mod state;
pub mod tank_cleaning;
pub mod visible_faces;

pub struct App {
    // Core
    pub config_dir: PathBuf,
    pub config: Config,
    pub project: Project,
    pub history: History,
    pub remote_print: RemotePrintManager,
    pub slice_operation: Option<SliceOperation>,

    // Rendering
    pub render_state: RenderState,
    pub panels: Panels,
    pub fps: FpsTracker,
    pub camera: Camera,
    pub spacenav: SpaceNav,

    // Interface
    pub state: UiState,
    pub popup: PopupManager,
    pub tasks: TaskManager,

    // mslicer-ai Live-Kanal (mit --live oder eingeschaltetem Assistenten)
    pub live: Option<crate::system::live::Live>,
    /// Warum der Live-Kanal nicht läuft (Binden gescheitert, z. B. Port belegt)
    pub live_error: Option<crate::system::live::LiveError>,
    /// mslicer-ai: eingebauter Claude-Chat über die Claude-Code-CLI
    pub assistant_chat: crate::system::assistant_chat::AssistantChat,
}

impl App {
    pub fn init(
        render_state: RenderState,
        config_dir: PathBuf,
        config: Config,
        event_collector: EventCollector,
    ) -> Self {
        let mut spacenav = SpaceNav::unconnected();
        spacenav.try_connect();

        let slice_config = config.default_slice_config.clone();
        let mut this = Self {
            render_state,
            panels: Panels::new(),
            fps: FpsTracker::new(),
            config_dir,
            popup: PopupManager::default(),
            tasks: TaskManager::new(),
            remote_print: RemotePrintManager::default(),
            slice_operation: None,
            camera: Camera::default(),
            spacenav,
            state: UiState {
                event_collector,
                selected_printer: selected_printer(&config, &slice_config),
                ..Default::default()
            },
            history: History::default(),
            live: None,
            live_error: None,
            assistant_chat: crate::system::assistant_chat::AssistantChat::new(
                config.ui.assistant_cli.clone(),
                config.ui.assistant_cwd.clone(),
                config.ui.assistant_model.clone(),
                None,
            ),
            config,
            project: Project {
                slice_config,
                ..Default::default()
            },
        };

        // ORSA: im Hintergrund – `stat` auf Dateien in geschützten Ordnern kann unter macOS am
        // Freigabedialog hängen, und das vor dem ersten Frame
        this.tasks.add(RecentsCheck::new(&this.config.ui.recents));
        update_check_if_scheduled(&mut this);
        if !this.remote_print.is_initialized() && this.config.remote_print.init_at_startup {
            panels::remote_print::initialize(&mut this);

            // Initial scan
            this.state.remote_print_connecting = RemotePrintConnectStatus::Scanning;
            this.tasks.add(PrinterScan::new(
                &this.remote_print,
                this.config.remote_print.broadcast_address,
            ));
        }

        this
    }

    pub fn is_slicing(&self) -> bool {
        is_slicing(&self.slice_operation)
    }

    pub fn gcx(&self) -> Gcx {
        let state = &self.render_state;
        Gcx {
            device: state.device.clone(),
            queue: state.queue.clone(),
            texture: state.target_format,
        }
    }

    pub fn set_title(&mut self, ctx: &Context) {
        let title = if let Some(stem) = self.project.path.as_ref().and_then(|x| x.file_stem()) {
            format!("ORSA — {}", stem.to_string_lossy())
        } else {
            "ORSA".into()
        };
        ctx.send_viewport_cmd(ViewportCommand::Title(title));
    }

    pub fn hovered_ray(&self) -> Option<(Vector3<f32>, Vector3<f32>)> {
        let projection = self.config.render.projection;
        let workspace @ WorkspaceHover { aspect, uv, .. } = &self.state.workspace;

        workspace
            .hovered()
            .then(|| self.camera.hovered_ray(projection, *aspect, *uv))
    }
}

// todo: move more of this or even the whole trait impl to interface
impl eframe::App for App {
    fn update(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        ctx.request_repaint();
        self.set_title(ctx);
        save_before_close(self, ctx);

        // ORSA: beim Belegen eines Kürzels gehört die Taste dem Kürzel, sonst getippter Text dem
        // Chat (vor allen Kürzeln: Buchstaben ändern nie das Projekt)
        let capturing = self.config.keybinds.is_editing();
        self.config.keybinds.update(ctx);
        if !capturing && !interface::printer_select::take_typing(self, ctx) {
            interface::chat::redirect_typing(self, ctx);
        }
        self.fps.update();
        self.history
            .set_max_mesh_size(self.config.ui.history_max_mesh_size);
        self.popup().render(ctx);
        self.tasks().poll();
        for (note, step) in std::mem::take(&mut self.state.chat_notes) {
            self.assistant_chat.push_system_step(note, step);
        }

        // mslicer-ai: eigenes Farbschema (interface/theme.rs)
        let theme = interface::theme::apply(ctx, self.config.ui.theme);
        self.state.dark_mode = theme == egui::Theme::Dark;
        crate::i18n::set_language(self.config.ui.language);

        model::process_previews(self);
        interface::ui(self, ctx);
        interface::panels::resin::publish_current(self, ctx);
        crate::system::live::process(self, ctx);
        crate::system::assistant_chat::process(self);

        // ORSA: im Finder geöffnete bzw. vom zweiten Start übergebene Dateien laden und das
        // Fenster nach vorne holen
        let opened = crate::system::open_files::take();
        if !opened.is_empty() {
            crate::system::arguments::OpenInto::from_paths(opened).announced().start(self);
            ctx.send_viewport_cmd(ViewportCommand::Focus);
        }
    }

    /// ORSA: Konfiguration beim Beenden sichern. Unter macOS beendet ⌘Q (NSApp `terminate:`) den
    /// Prozess direkt nach diesem Aufruf, `Drop` läuft dann nicht mehr – bisher gingen so alle
    /// Einstellungen der Sitzung (z. B. das Design) verloren.
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.save_config();
    }
}

impl App {
    pub fn save_config(&self) {
        if let Err(err) = self.config.save(&self.config_dir) {
            warn!("Failed to save config: {}", err);
        } else {
            info!("Successfully saved config");
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.save_config();
    }
}

pub fn is_slicing(slice_operation: &Option<SliceOperation>) -> bool {
    slice_operation
        .as_ref()
        .map(|x| !x.progress.complete())
        .unwrap_or_default()
}

fn save_before_close(app: &mut App, ctx: &Context) {
    if app.state.close_requested {
        ctx.send_viewport_cmd(ViewportCommand::Close);
        return;
    }

    if ctx.input(|i| i.viewport().close_requested()) {
        ctx.send_viewport_cmd(ViewportCommand::CancelClose);
        confirm_unsaved(app, |app| {
            app.state.close_requested = true;
            Vec::new()
        });
    }
}
