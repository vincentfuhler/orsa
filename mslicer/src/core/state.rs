use std::{sync::Arc, time::Instant};

use common::color::SRgb;
use egui::Vec2;
use egui_phosphor::regular::{CROSSHAIR, CURSOR_CLICK, LINE_SEGMENT, TRIANGLE};
use egui_tracing::EventCollector;
use nalgebra::{Matrix4, Vector2, Vector3};
use slicer::geometry::mesh::Mesh;
use wgpu::Device;

use crate::{
    core::{
        config::peripherals::Webhook,
        project::model::{Model, ModelId},
        selected::{SelectedModel, SelectedPrinter, SelectedSupports},
    },
    interface::{keybinds::Keybind, tools::Tools},
    render::util::MeshBuffers,
    util::misc::DefaultNum,
};

/// mslicer-ai: Stand nach einem „Alles anzeigen“ (siehe [`UiState::auto_fit`]).
#[derive(Clone, Copy)]
pub struct AutoFit {
    pub at: Instant,
    /// 3D-Ansicht beim Einpassen
    pub rect: egui::Rect,
    /// Hülle der eingepassten Modelle (0,01 mm)
    pub bounds: [i64; 6],
}

/// ORSA: „Zeigen“ einer Zone der Risikokarte (Halt-Karte): Kamera gleitet zur Zone, die Zone
/// pulsiert [`RiskFocus::PULSE`] lang.
#[derive(Clone, Debug)]
pub struct RiskFocus {
    pub model: ModelId,
    /// `RiskZone::id` der aktuellen Karte
    pub zone: u32,
    pub at: Instant,
    /// Kamera-Gleiten noch nicht gestartet (braucht die Größe der 3D-Ansicht)
    pub glide: bool,
    /// Was die Zone aus der gewählten Blickrichtung verdeckt (Modelle, Stützen, Streben, Raft)
    /// und deshalb durchscheinend gezeichnet wird, solange sie pulsiert (gesetzt beim Start des
    /// Gleitens; leer = nichts)
    pub see_through: SeeThrough,
}

/// ORSA: Verdecker einer gezeigten Zone, die während des Pulsierens durchscheinend gezeichnet
/// werden ([`RiskFocus::see_through`]). Die Zone selbst (auch ihre eigenen Stützen) bleibt voll.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SeeThrough {
    /// Modelle, die die Zone verdecken (ganz durchscheinend)
    pub models: Vec<ModelId>,
    /// Je Modell Dreiecksbereiche `[start, end)` im Stützen-Netz (Stützen, Streben, Raft),
    /// sortiert und ohne Überlappung
    pub supports: Vec<(ModelId, Vec<[u32; 2]>)>,
}

impl SeeThrough {
    /// Nichts durchscheinend?
    pub fn is_empty(&self) -> bool {
        self.models.is_empty() && self.supports.iter().all(|(_, r)| r.is_empty())
    }

    /// Modell `id` durchscheinend?
    pub fn model(&self, id: ModelId) -> bool {
        self.models.contains(&id)
    }

    /// Durchscheinende Bereiche im Stützen-Netz von Modell `id`.
    pub fn support_ranges(&self, id: ModelId) -> &[[u32; 2]] {
        self.supports.iter().find(|(m, _)| *m == id).map_or(&[], |(_, r)| r.as_slice())
    }
}

impl RiskFocus {
    pub const PULSE: std::time::Duration = std::time::Duration::from_secs(2);

    pub fn new(model: ModelId, zone: u32) -> Self {
        Self { model, zone, at: Instant::now(), glide: true, see_through: SeeThrough::default() }
    }

    /// Helligkeit des Pulses (0–1) zum Zeitpunkt `now`; `None` nach [`Self::PULSE`].
    pub fn pulse(&self, now: Instant) -> Option<f32> {
        let t = now.saturating_duration_since(self.at).as_secs_f32();
        // drei weiche Pulse in 2 s
        (t < Self::PULSE.as_secs_f32()).then(|| 0.5 - 0.5 * (t * 1.5 * std::f32::consts::TAU).cos())
    }
}

// todo: organize this...
#[derive(Default)]
pub struct UiState {
    pub event_collector: EventCollector,
    pub close_requested: bool,
    /// ORSA: in diesem Frame aktiver Modus (aus `config.ui.theme`, bei „System“ vom
    /// Betriebssystem); gesetzt von `interface::theme::apply`. Abfrage über [`Self::theme`].
    pub dark_mode: bool,
    pub queue_reset_ui: bool,
    pub line_support_debug: Vec<[Vector3<f32>; 2]>,
    pub tool: Tool,

    // support stuff
    pub workspace: WorkspaceHover,
    pub hovered_geometry: Option<GeometryHit>,
    /// mslicer-ai: Wahlmodus „Sichtflächen“ (Klicks markieren Flächen statt zu wählen)
    pub face_pick: Option<crate::core::visible_faces::FacePick>,

    // selections
    pub select_start: Option<Vec2>,
    pub selected: SelectedModel,
    pub selected_printer: SelectedPrinter,
    /// ORSA: Druckerwahl (Auswahlfenster, Rückfragen, Seite 2 der Begrüßung)
    pub printer_ui: crate::interface::printer_select::PrinterUi,
    /// ORSA: Nachfrage „Update-Hinweise“ in dieser Sitzung ohne Wahl geschlossen
    /// ([`crate::interface::update_prompt`]); beim nächsten Start erscheint sie wieder.
    pub update_prompt_closed: bool,
    pub selected_supports: SelectedSupports,
    pub support_preview: Option<Mesh>,
    pub selected_remap_point: Option<u8>,

    // remote send ui
    pub working_address: String,
    pub working_filename: String,
    pub remote_print_connecting: RemotePrintConnectStatus,
    pub shared_webhook: Arc<SharedPrintCompletion>,
    /// mslicer-ai: in dieser Sitzung wurde eine Slice-Datei gespeichert oder an einen Drucker
    /// gesendet (Zustandszeichen am Reiter „Drucken“).
    pub print_exported: bool,
    /// mslicer-ai: im nächsten Frame „Alles anzeigen“ (nach Import, Projekt laden oder neuer
    /// Live-Szene mit anderem Modell); erst dann ist die Seitenverhältnis-Angabe aktuell.
    pub pending_view_all: bool,
    /// ORSA: „Alles anzeigen“ rahmt nur diese Modelle ein (eben geöffnete), solange sie da sind;
    /// leer = alle sichtbaren
    pub fit_focus: Vec<crate::core::project::model::ModelId>,
    /// mslicer-ai: das anstehende „Alles anzeigen“ kam vom Nutzer (Knopf) und gilt auch dann,
    /// wenn er die Kamera gerade bewegt hat.
    pub view_all_manual: bool,
    /// mslicer-ai: Gleiten beim Einpassen und Erkennen von Kamerabewegungen durch den Nutzer
    pub camera_fit: crate::render::camera::CameraFit,
    /// mslicer-ai: letztes „Alles anzeigen“ – kurz danach wird erneut eingepasst, falls sich die
    /// Ansicht oder die Hülle der Modelle noch ändert, solange der Nutzer die Kamera nicht bewegt.
    pub auto_fit: Option<AutoFit>,
    /// ORSA: Risiko-Overlay ausgeblendet (Schalter „Risiken“; nach dem Generieren wieder an)
    pub risks_hidden: bool,
    /// ORSA: „Zeigen“ einer Risiko-Zone – Kamera fährt hin, die Zone pulsiert
    pub risk_focus: Option<RiskFocus>,
    /// ORSA: „Zeigen“ eines Lochs (Vorschau oder gebohrt) – Kamera fährt hin, Ring pulsiert
    pub hole_focus: Option<crate::interface::holes::HoleFocus>,
    /// ORSA: Lochwände in der Loch-Farbe zeichnen (Reiter Ausrichten und Stützen)
    pub show_hole_walls: bool,
    /// ORSA: Welche Vorschau-Löcher von der Kamera aus zu sehen sind (verdeckte gestrichelt)
    pub hole_visibility: crate::interface::holes::HoleVisibility,
    /// ORSA: Ø-Feld der Gruppe „Löcher“ im Menüband (Standard 3 mm)
    pub hole_diameter: crate::interface::holes::HoleDiameter,
    /// ORSA: ausgewähltes Loch (gebohrt oder Vorschau, L3)
    pub hole_selection: Option<crate::core::project::holes::manual::HoleSel>,
    /// ORSA: „Loch setzen“ und Ziehen von Löchern (Cursor, Zug, Bestätigung auf Sichtflächen, L3)
    pub hole_tool: crate::interface::holes::HoleToolState,
    /// ORSA: Zeilen für den Chat-Verlauf aus Hintergrund-Aufgaben (z. B. „Löcher gebohrt: 2“),
    /// je mit dem Verlaufsschritt, zu dem sie gehören ([`crate::core::history::History::last_step`])
    pub chat_notes: Vec<(String, Option<u64>)>,
    /// ORSA: Zonenraster der eingefügten Kalibrier-Testkörper (gezeichnet, solange eines der
    /// Modelle da ist, siehe [`crate::core::calibration::CalibrationOverlay::active`])
    pub calibration_overlay: Option<crate::core::calibration::CalibrationOverlay>,
    /// ORSA: Raster-Vorschau des offenen Dialogs „Kalibrier-Testkörper“ (`None` = Einzelkörper,
    /// kein Raster) mit dem Durchlauf, in dem sie zuletzt gesetzt wurde
    pub calibration_preview: Option<(Option<crate::core::calibration::ZoneGrid>, u64)>,
    /// ORSA (K1-1): Kamera, solange ein Dialog rechts steht (Kalibrier-Testkörper,
    /// Tankreinigung): die Platte ist links daneben eingepasst, danach zurück
    pub dialog_view: Option<crate::interface::popup::DialogView>,

    // slice preview
    pub preview_layer: usize,
    pub last_preview_layer: usize,
    pub preview_offset: Vector2<f32>,
    pub preview_scale: f32,
    pub layer_count: (usize, u8),

    pub preview_mode: PreviewMode,
    pub last_preview_interact: Option<Instant>,

    pub reconstruct_subsample: DefaultNum<20, u8>,

    pub anisotropic_aa: bool,

    pub tools: Tools,
    /// mslicer-ai: Zustand der Chat-Leiste (Eingabe, Bezug, Gelesen-Stand)
    pub chat: crate::interface::chat::ChatUi,
    pub move_timeout: u32, // todo: having this in frames is fragile!
}

impl UiState {
    /// Aktiver Modus (hell/dunkel) – für Zeichnungen, die nicht über egui-Visuals laufen.
    pub fn theme(&self) -> egui::Theme {
        if self.dark_mode { egui::Theme::Dark } else { egui::Theme::Light }
    }
}

pub struct PreviewModel {
    pub mesh: MeshBuffers,
    pub faces: usize,

    pub transform: Matrix4<f32>,
    pub color: SRgb<f32>,
}

#[derive(Default, Copy, Clone, PartialEq, Eq)]
pub enum PreviewMode {
    Interactive,
    #[default]
    Static,
}

#[derive(Default, PartialEq, Eq)]
pub enum Tool {
    #[default]
    Select,
    Support,
    Orient,
    /// ORSA: „Loch setzen“ (Bedienkonzept L3)
    Hole,
}

/// mslicer-ai: wird jeden Frame aus der Konfiguration gespiegelt (Menüband › Drucken), damit der
/// Druckende-Rückruf im Netzwerk-Thread die aktuellen Einstellungen sieht.
#[derive(Default)]
pub struct SharedPrintCompletion {
    pub webhook: std::sync::Mutex<Webhook>,
    pub alert: std::sync::atomic::AtomicBool,
}

impl SharedPrintCompletion {
    pub fn sync(&self, webhook: &Webhook, alert: bool) {
        self.alert.store(alert, std::sync::atomic::Ordering::Relaxed);
        let mut current = self.webhook.lock().unwrap();
        if *current != *webhook {
            *current = webhook.clone();
        }
    }
}

#[derive(Debug, Copy, Clone, Eq, PartialEq)]
pub struct GeometryHit {
    pub model: ModelId,
    pub support: bool,

    pub face: u32,
}

#[derive(Default)]
pub struct WorkspaceHover {
    pub is_moving: bool,
    pub aspect: f32,
    pub uv: Vector2<f32>,
}

#[derive(Default, PartialEq, Eq)]
pub enum RemotePrintConnectStatus {
    #[default]
    None,
    Connecting,
    Scanning,
}

impl PreviewModel {
    pub fn for_model(device: &Device, model: &mut Model) -> Self {
        Self {
            mesh: model.get_buffers(device).clone(),
            faces: model.mesh.face_count(),

            transform: *model.mesh.transformation_matrix(),
            color: model.color.to_srgb(),
        }
    }
}

impl WorkspaceHover {
    pub fn new(is_moving: bool, aspect: f32, uv: Vec2) -> Self {
        Self {
            is_moving,
            aspect,
            uv: Vector2::new(uv.x, uv.y),
        }
    }

    pub fn hovered(&self) -> bool {
        self.uv.x >= 0.0 && self.uv.y >= 0.0
    }
}

impl PreviewMode {
    pub fn other(&self) -> Self {
        match self {
            PreviewMode::Interactive => PreviewMode::Static,
            PreviewMode::Static => PreviewMode::Interactive,
        }
    }
}

impl Tool {
    pub const ALL: [Self; 4] = [Self::Select, Self::Support, Self::Orient, Self::Hole];

    pub fn keybind(&self) -> Keybind {
        match self {
            Tool::Select => Keybind::Pointer,
            Tool::Support => Keybind::Support,
            Tool::Orient => Keybind::Orient,
            Tool::Hole => Keybind::HoleTool,
        }
    }

    pub fn icon(&self) -> &str {
        match self {
            Tool::Select => CURSOR_CLICK,
            Tool::Support => LINE_SEGMENT,
            Tool::Orient => TRIANGLE,
            Tool::Hole => CROSSHAIR,
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Tool::Select => tr!("Select (Default)"),
            Tool::Support => tr!("Support Placement"),
            Tool::Orient => tr!("Orient to Face"),
            Tool::Hole => tr!("Place Hole"),
        }
    }
}
