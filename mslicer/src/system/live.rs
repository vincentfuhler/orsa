//! Live-Kanal für externe Steuerung (mslicer-ai MCP-Server).
//!
//! Aktiv nur mit `--live`. Lauscht auf 127.0.0.1:`MSLICER_LIVE_PORT` (Standard 47830).
//! Protokoll: eine JSON-Nachricht pro Zeile, Antwort `ok` bzw. `err <text>` pro Zeile.
//!
//! ```json
//! {"cmd":"scene","title":"…","platform":{"resolution_px":[15120,6230],"size_mm":[211.68,118.37,220]},
//!  "rotation_deg":[138,-33,-76],"supports":44,
//!  "models":[{"name":"Modell","path":"/tmp/x.stl","color":[0.7,0.7,0.75],"role":"model"},
//!            {"name":"Stützen + Raft (44)","path":"/tmp/y.stl","role":"supports"}]}
//! {"cmd":"status","text":"Stützen generiert: 44"}
//! {"cmd":"sliced","path":"/tmp/x.goo"}
//! {"cmd":"clear"}
//! {"cmd":"card","tab":"supports","title":"Halt","blocks":[{"head":"…","tag":"…","rows":[["Inseln ohne Halt","0","ok"]]}]}
//! ```
//! Szenen-Modelle sind in Plattform-Koordinaten (mm, Ursprung Plattformmitte, z = 0 Plattform)
//! und werden **nicht** zentriert. Jede neue Szene ersetzt die vorherigen Live-Modelle;
//! vom Nutzer selbst geladene Modelle bleiben unberührt. `role`, `rotation_deg` und `supports`
//! sind optional: die Meshes sind bereits gedreht, die Drehung bzw. Stützenzahl des Assistenten
//! wird nur angezeigt.

use std::{
    fs::File,
    io::{BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
    path::PathBuf,
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::SystemTime,
};

use anyhow::{Context as _, Result};
use common::{
    color::LinearRgb,
    progress::Progress,
    serde::ReaderDeserializer,
    units::Milimeters,
};
use egui::{Align2, Color32, Context, RichText, vec2};
use mesh_format::{Format, load_mesh};
use nalgebra::{Vector2, Vector3};
use serde::Deserialize;
use slicer::geometry::mesh::Mesh;
use tracing::{info, warn};

use crate::{
    core::{
        App,
        project::model::{Model, ModelId},
    },
    task::{LoadSliced, MeshAnalysis},
};

pub const DEFAULT_PORT: u16 = 47830;

/// Spiegel von `UiConfig::assistant`, damit auch der Listener-Thread ihn sieht.
static ASSISTANT_ENABLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

pub fn assistant_enabled() -> bool {
    ASSISTANT_ENABLED.load(std::sync::atomic::Ordering::Relaxed)
}
const LOG_LINES: usize = 12;

#[derive(Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
enum Command {
    Scene {
        title: Option<String>,
        platform: Option<Platform>,
        models: Vec<SceneModel>,
        /// Drehung des Assistenten in Grad (in den Meshes bereits eingerechnet).
        #[serde(default)]
        rotation_deg: Option<[f32; 3]>,
        /// Anzahl Stützen des Assistenten.
        #[serde(default)]
        supports: Option<usize>,
    },
    Status {
        text: String,
    },
    Sliced {
        path: PathBuf,
    },
    Clear,
    /// Ergebnis-Karte für einen Reiter des Menübands (`model`, `orient`, `supports`).
    Card {
        tab: String,
        #[serde(default)]
        title: String,
        #[serde(default)]
        blocks: Vec<CardBlock>,
    },
}

/// Vom Assistenten gelieferte Ergebnis-Karte (rechte Karte über der 3D-Ansicht).
#[derive(Deserialize, Clone, Default)]
pub struct Card {
    pub title: String,
    pub blocks: Vec<CardBlock>,
}

#[derive(Deserialize, Clone, Default)]
pub struct CardBlock {
    pub head: String,
    #[serde(default)]
    pub tag: String,
    /// Hervorgehoben (z. B. die aktive Lage)
    #[serde(default)]
    pub active: bool,
    /// `[Bezeichnung, Wert]` oder `[Bezeichnung, Wert, "warn" | "ok"]`.
    #[serde(default)]
    pub rows: Vec<Vec<String>>,
}

#[derive(Deserialize, Clone, Copy)]
struct Platform {
    resolution_px: [u32; 2],
    size_mm: [f32; 3],
}

#[derive(Deserialize)]
struct SceneModel {
    name: String,
    path: PathBuf,
    color: Option<[f32; 3]>,
    #[serde(default)]
    role: Option<String>,
}

/// Rolle eines Live-Objekts in der Szene des Assistenten.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LiveRole {
    /// das (gedrehte) Modell
    Model,
    /// Stützen + Raft zum Modell
    Supports,
    /// alles andere (z. B. Insel-Marker) oder ohne Angabe
    Other,
}

impl LiveRole {
    fn parse(role: Option<&str>) -> Self {
        match role {
            Some("model") => LiveRole::Model,
            Some("supports") => LiveRole::Supports,
            _ => LiveRole::Other,
        }
    }
}

/// Was der Assistent zu einem Live-Objekt mitgeliefert hat.
#[derive(Clone, Copy, Debug)]
pub struct LiveModelInfo {
    pub role: LiveRole,
    /// Drehung in Grad, wie vom Assistenten gewählt
    pub rotation_deg: Option<[f32; 3]>,
    /// Anzahl Stützen des Assistenten
    pub supports: Option<usize>,
    /// zugehöriges Modell (für `Supports`: das Objekt mit Rolle `Model` derselben Szene)
    pub owner: Option<ModelId>,
}

enum Message {
    Connected(bool),
    Scene {
        title: Option<String>,
        platform: Option<Platform>,
        models: Vec<(String, Mesh, Option<[f32; 3]>, LiveRole)>,
        rotation_deg: Option<[f32; 3]>,
        supports: Option<usize>,
    },
    Status(String),
    Sliced(PathBuf),
    Clear,
    Card(String, Card),
}

pub struct Live {
    rx: Receiver<Message>,
    port: u16,
    connected: bool,
    title: Option<String>,
    log: Vec<String>,
    models: Vec<ModelId>,
    /// Rolle je Live-Objekt (parallel zu `models`)
    roles: Vec<LiveRole>,
    rotation_deg: Option<[f32; 3]>,
    supports: Option<usize>,
    cards: std::collections::HashMap<String, Card>,
}

impl Live {
    /// Startet den Listener-Thread. Fehler (z. B. Port belegt) werden geloggt.
    pub fn start() -> Option<Self> {
        let port = std::env::var("MSLICER_LIVE_PORT")
            .ok()
            .and_then(|p| p.parse().ok())
            .unwrap_or(DEFAULT_PORT);
        let listener = match TcpListener::bind(("127.0.0.1", port)) {
            Ok(l) => l,
            Err(err) => {
                warn!("Live link: cannot bind 127.0.0.1:{port}: {err}");
                return None;
            }
        };
        info!("Live link listening on 127.0.0.1:{port}");
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let _ = tx.send(Message::Connected(true));
                if let Err(err) = serve(stream, &tx) {
                    warn!("Live link client error: {err}");
                }
                let _ = tx.send(Message::Connected(false));
            }
        });
        Some(Self {
            rx,
            port,
            connected: false,
            title: None,
            log: vec![format!("{} Warte auf mslicer-ai …", now())],
            models: Vec::new(),
            roles: Vec::new(),
            rotation_deg: None,
            supports: None,
            cards: Default::default(),
        })
    }

    pub fn connected(&self) -> bool {
        self.connected
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// Ergebnis-Karte des Assistenten für einen Reiter – nur solange dessen Modelle noch in der
    /// Szene sind (sonst passt sie nicht mehr zum Angezeigten).
    pub fn card(&self, tab: &str, app: &App) -> Option<&Card> {
        let shown = self.models.iter().any(|id| app.project.models.iter().any(|m| m.id == *id));
        self.cards.get(tab).filter(|c| shown && !c.blocks.is_empty())
    }

    /// Angaben des Assistenten zu einem Live-Objekt (`None` für eigene Modelle des Nutzers).
    pub fn model_info(&self, id: ModelId) -> Option<LiveModelInfo> {
        let i = self.models.iter().position(|m| *m == id)?;
        let role = self.roles.get(i).copied().unwrap_or(LiveRole::Other);
        let owner = match role {
            LiveRole::Supports => self
                .models
                .iter()
                .zip(&self.roles)
                .find(|(_, r)| **r == LiveRole::Model)
                .map(|(m, _)| *m),
            _ => None,
        };
        Some(LiveModelInfo {
            role,
            rotation_deg: self.rotation_deg,
            supports: self.supports,
            owner,
        })
    }

    fn push_log(&mut self, text: impl Into<String>) {
        self.log.push(format!("{} {}", now(), text.into()));
        let excess = self.log.len().saturating_sub(LOG_LINES);
        self.log.drain(..excess);
    }
}

fn now() -> String {
    let secs = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default();
    let local = chrono::DateTime::from_timestamp(secs as i64, 0)
        .map(|t| t.with_timezone(&chrono::Local).format("%H:%M:%S").to_string())
        .unwrap_or_default();
    local
}

fn serve(stream: TcpStream, tx: &Sender<Message>) -> Result<()> {
    let mut writer = stream.try_clone()?;
    let reader = BufReader::new(stream);
    for line in reader.lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let reply = match handle(&line, tx) {
            Ok(()) => "ok".to_string(),
            Err(err) => format!("err {err:#}"),
        };
        writeln!(writer, "{reply}")?;
        writer.flush()?;
    }
    Ok(())
}

fn handle(line: &str, tx: &Sender<Message>) -> Result<()> {
    anyhow::ensure!(
        assistant_enabled(),
        "assistant is switched off in mslicer (Tools > Assistant)"
    );
    let cmd: Command = serde_json::from_str(line).context("invalid command")?;
    let msg = match cmd {
        Command::Scene {
            title,
            platform,
            models,
            rotation_deg,
            supports,
        } => {
            // Meshes im Listener-Thread laden, damit die UI nicht stockt
            let mut loaded = Vec::new();
            for m in models {
                let file = File::open(&m.path)
                    .with_context(|| format!("open {}", m.path.display()))?;
                let des = ReaderDeserializer::new(BufReader::new(file));
                let mesh = load_mesh(des, Format::Stl, &Progress::new())?;
                let role = LiveRole::parse(m.role.as_deref());
                loaded.push((m.name, Mesh::new_boxed(mesh.verts, mesh.faces), m.color, role));
            }
            Message::Scene {
                title,
                platform,
                models: loaded,
                rotation_deg,
                supports,
            }
        }
        Command::Status { text } => Message::Status(text),
        Command::Sliced { path } => {
            anyhow::ensure!(path.exists(), "{} does not exist", path.display());
            Message::Sliced(path)
        }
        Command::Clear => Message::Clear,
        Command::Card { tab, title, blocks } => Message::Card(tab, Card { title, blocks }),
    };
    tx.send(msg).ok().context("ui closed")
}

/// Pro Frame aus `App::update` aufrufen.
pub fn process(app: &mut App, ctx: &Context) {
    ASSISTANT_ENABLED.store(app.config.ui.assistant, std::sync::atomic::Ordering::Relaxed);
    let Some(live) = app.live.as_mut() else {
        return;
    };
    let messages: Vec<Message> = live.rx.try_iter().collect();

    for msg in messages {
        match msg {
            Message::Connected(c) => {
                let live = app.live.as_mut().unwrap();
                live.connected = c;
                live.push_log(if c { "mslicer-ai verbunden" } else { "mslicer-ai getrennt" });
            }
            Message::Status(text) => app.live.as_mut().unwrap().push_log(text),
            Message::Card(tab, card) => {
                app.live.as_mut().unwrap().cards.insert(tab, card);
            }
            Message::Clear => {
                app.live.as_mut().unwrap().cards.clear();
                remove_live_models(app);
                app.live.as_mut().unwrap().push_log("Szene geleert");
            }
            Message::Sliced(path) => {
                let name = path.file_name().map(|x| x.to_string_lossy().into_owned());
                app.tasks.add(LoadSliced::new(path));
                app.live
                    .as_mut()
                    .unwrap()
                    .push_log(format!("Slice-Ergebnis geladen: {}", name.unwrap_or_default()));
            }
            Message::Scene {
                title,
                platform,
                models,
                rotation_deg,
                supports,
            } => {
                if let Some(p) = platform {
                    let cfg = &mut app.project.slice_config;
                    cfg.platform_resolution = Vector2::new(p.resolution_px[0], p.resolution_px[1]);
                    cfg.platform_size = Vector3::from(p.size_mm).map(Milimeters::new);
                }
                remove_live_models(app);
                let platform_size = app.project.slice_config.platform_size;
                let mut ids = Vec::new();
                let mut roles = Vec::new();
                let count = models.len();
                for (name, mesh, color, role) in models {
                    let mut model = Model::from_mesh(mesh).with_name(name);
                    model = match color {
                        Some([r, g, b]) => model.with_color(LinearRgb::new(r, g, b)),
                        None => model.with_random_color(),
                    };
                    model.update_oob(&platform_size);
                    app.tasks.add(MeshAnalysis::new(&model));
                    ids.push(model.id);
                    roles.push(role);
                    app.project.models.push(model);
                }
                // neues Modell gleich auswählen: das mit Rolle „model“, sonst das erste
                let pick = roles.iter().position(|r| *r == LiveRole::Model).unwrap_or(0);
                if let Some(&id) = ids.get(pick) {
                    app.state.selected.clear();
                    app.state.selected.model_clicked(id, false);
                }
                let live = app.live.as_mut().unwrap();
                live.models = ids;
                live.roles = roles;
                live.rotation_deg = rotation_deg;
                live.supports = supports;
                if title.is_some() {
                    live.title = title;
                }
                live.push_log(format!("Szene aktualisiert ({count} Objekte)"));
            }
        }
    }

    if app.config.ui.assistant {
        window(app, ctx);
    }
}

fn remove_live_models(app: &mut App) {
    let live = app.live.as_mut().unwrap();
    let ids = std::mem::take(&mut live.models);
    live.roles.clear();
    live.rotation_deg = None;
    live.supports = None;
    app.project.models.retain(|m| !ids.contains(&m.id));
}


fn window(app: &mut App, ctx: &Context) {
    let live = app.live.as_ref().unwrap();
    egui::Window::new("mslicer-ai · Live")
        .anchor(Align2::RIGHT_BOTTOM, vec2(-12.0, -12.0))
        .resizable(false)
        .collapsible(true)
        .default_width(360.0)
        .show(ctx, |ui| {
            let (dot, text) = if live.connected {
                (Color32::from_rgb(60, 190, 90), format!("verbunden · Port {}", live.port))
            } else {
                (Color32::GRAY, format!("wartet auf Verbindung · Port {}", live.port))
            };
            ui.horizontal(|ui| {
                ui.label(RichText::new("●").color(dot));
                ui.label(text);
            });
            if let Some(title) = &live.title {
                ui.label(RichText::new(title).strong());
            }
            ui.separator();
            for line in &live.log {
                ui.label(RichText::new(line).monospace().size(11.0));
            }
        });
}
