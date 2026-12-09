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
//! {"cmd":"status","text":"Stützen generiert: 44","level":"ok"}
//! {"cmd":"tip","tab":"supports","title":"Spitze verstärken","kind":"Vorschlag","text":"…"}
//! {"cmd":"sliced","path":"/tmp/x.goo"}
//! {"cmd":"clear"}
//! {"cmd":"card","tab":"supports","title":"Halt","blocks":[{"head":"…","tag":"…","rows":[["Inseln ohne Halt","0","ok"]]}]}
//! ```
//! Szenen-Modelle sind in Plattform-Koordinaten (mm, Ursprung Plattformmitte, z = 0 Plattform)
//! und werden **nicht** zentriert. Jede neue Szene ersetzt die vorherigen Live-Modelle;
//! vom Nutzer selbst geladene Modelle bleiben unberührt. `role`, `rotation_deg` und `supports`
//! sind optional: die Meshes sind bereits gedreht, die Drehung bzw. Stützenzahl des Assistenten
//! wird nur angezeigt. `level` einer Statusmeldung (`ok` | `warn`) färbt nur den Punkt im
//! Protokoll. Ein `tip` erscheint im Assistent-Bereich unten links, solange sein Reiter aktiv ist;
//! leerer Titel und Text entfernen ihn. Die App bietet dazu keine Knöpfe an – bestätigt wird im Chat.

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
use egui::Context;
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
        #[serde(default)]
        level: Option<String>,
    },
    /// Vorschlag des Assistenten zu einem Reiter (`model`, `orient`, … `view`).
    Tip {
        tab: String,
        #[serde(default)]
        title: String,
        #[serde(default)]
        kind: String,
        #[serde(default)]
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

/// Vorschlag des Assistenten (nur Anzeige; bestätigt wird im Chat).
#[derive(Clone, Default)]
pub struct Tip {
    pub title: String,
    pub kind: String,
    pub text: String,
}

/// Einstufung eines Protokolleintrags (Farbe des Punkts).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LogLevel {
    Info,
    Ok,
    Warn,
}

impl LogLevel {
    fn parse(level: Option<&str>) -> Self {
        match level {
            Some("ok") => LogLevel::Ok,
            Some("warn") => LogLevel::Warn,
            _ => LogLevel::Info,
        }
    }
}

/// Ein Eintrag im Protokoll des Live-Kanals.
#[derive(Clone, Debug)]
pub struct LogEntry {
    /// Ortszeit „HH:MM“
    pub time: String,
    pub text: String,
    pub level: LogLevel,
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
    Status(String, LogLevel),
    Sliced(PathBuf),
    Clear,
    Card(String, Card),
    Tip(String, Tip),
}

pub struct Live {
    rx: Receiver<Message>,
    port: u16,
    connected: bool,
    title: Option<String>,
    log: Vec<LogEntry>,
    models: Vec<ModelId>,
    /// Rolle je Live-Objekt (parallel zu `models`)
    roles: Vec<LiveRole>,
    rotation_deg: Option<[f32; 3]>,
    supports: Option<usize>,
    cards: std::collections::HashMap<String, Card>,
    tips: std::collections::HashMap<String, Tip>,
    /// Zähler neuer Vorschläge (Schichtansicht klappt den Assistent-Bereich dann auf)
    tip_serial: u64,
    /// Reiter des letzten neuen Vorschlags
    tip_tab: String,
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
            log: vec![entry(tr!("Waiting for mslicer-ai …"), LogLevel::Info)],
            models: Vec::new(),
            roles: Vec::new(),
            rotation_deg: None,
            supports: None,
            cards: Default::default(),
            tips: Default::default(),
            tip_serial: 0,
            tip_tab: String::new(),
        })
    }

    pub fn connected(&self) -> bool {
        self.connected
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// Titel der letzten Szene des Assistenten.
    pub fn title(&self) -> Option<&str> {
        self.title.as_deref()
    }

    /// Protokoll, ältester Eintrag zuerst (höchstens `LOG_LINES`).
    pub fn log(&self) -> &[LogEntry] {
        &self.log
    }

    /// Vorschlag des Assistenten für einen Reiter, falls vorhanden.
    pub fn tip(&self, tab: &str) -> Option<&Tip> {
        self.tips.get(tab)
    }

    /// Zähler, der mit jedem neuen Vorschlag steigt, und der Reiter dieses Vorschlags.
    pub fn last_tip(&self) -> (u64, &str) {
        (self.tip_serial, &self.tip_tab)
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
        self.push_log_level(text, LogLevel::Info);
    }

    fn push_log_level(&mut self, text: impl Into<String>, level: LogLevel) {
        self.log.push(entry(text, level));
        let excess = self.log.len().saturating_sub(LOG_LINES);
        self.log.drain(..excess);
    }
}

fn entry(text: impl Into<String>, level: LogLevel) -> LogEntry {
    LogEntry {
        time: now(),
        text: text.into(),
        level,
    }
}

fn now() -> String {
    let secs = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default();
    let local = chrono::DateTime::from_timestamp(secs as i64, 0)
        .map(|t| t.with_timezone(&chrono::Local).format("%H:%M").to_string())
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
        Command::Status { text, level } => Message::Status(text, LogLevel::parse(level.as_deref())),
        Command::Tip { tab, title, kind, text } => Message::Tip(tab, Tip { title, kind, text }),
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
pub fn process(app: &mut App, _ctx: &Context) {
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
                if c {
                    live.push_log_level(tr!("mslicer-ai connected"), LogLevel::Ok);
                } else {
                    live.push_log(tr!("mslicer-ai disconnected"));
                }
            }
            Message::Status(text, level) => app.live.as_mut().unwrap().push_log_level(text, level),
            Message::Tip(tab, tip) => {
                let live = app.live.as_mut().unwrap();
                if tip.title.is_empty() && tip.text.is_empty() {
                    live.tips.remove(&tab);
                } else {
                    live.tip_serial += 1;
                    live.tip_tab = tab.clone();
                    live.tips.insert(tab, tip);
                }
            }
            Message::Card(tab, card) => {
                app.live.as_mut().unwrap().cards.insert(tab, card);
            }
            Message::Clear => {
                let live = app.live.as_mut().unwrap();
                live.cards.clear();
                live.tips.clear();
                remove_live_models(app);
                app.live.as_mut().unwrap().push_log(tr!("Scene cleared"));
            }
            Message::Sliced(path) => {
                let name = path.file_name().map(|x| x.to_string_lossy().into_owned());
                app.tasks.add(LoadSliced::new(path));
                app.live
                    .as_mut()
                    .unwrap()
                    .push_log(format!("{} {}", tr!("Slice result loaded:"), name.unwrap_or_default()));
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
                // Kennung des bisherigen Live-Modells (Name, Flächen, Bounds), um bei bloßem
                // Stützen-Update die Kamera nicht zu verstellen
                let before = live_model_key(app);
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
                if live_model_key(app).is_some_and(|key| before.as_ref() != Some(&key)) {
                    app.state.pending_view_all = true;
                }
                let live = app.live.as_mut().unwrap();
                live.rotation_deg = rotation_deg;
                live.supports = supports;
                if title.is_some() {
                    live.title = title;
                }
                live.push_log(format!("{} ({count} {})", tr!("Scene updated"), tr!("objects")));
            }
        }
    }
}

/// Kennung des Live-Modells (Rolle `Model`, sonst das erste Live-Objekt): Name, Flächenzahl und
/// Bounds auf 0,01 mm gerundet. Ändert sie sich, ist es ein anderes Modell (oder anders gedreht).
fn live_model_key(app: &App) -> Option<(String, usize, [i64; 6])> {
    let live = app.live.as_ref()?;
    let pick = live.roles.iter().position(|r| *r == LiveRole::Model).unwrap_or(0);
    let id = *live.models.get(pick)?;
    let model = app.project.models.iter().find(|m| m.id == id)?;
    let (min, max) = (model.bounds.min, model.bounds.max);
    let q = |x: f32| (x * 100.0).round() as i64;
    Some((model.name.clone(), model.mesh.face_count(), [q(min.x), q(min.y), q(min.z), q(max.x), q(max.y), q(max.z)]))
}

fn remove_live_models(app: &mut App) {
    let live = app.live.as_mut().unwrap();
    let ids = std::mem::take(&mut live.models);
    live.roles.clear();
    live.rotation_deg = None;
    live.supports = None;
    app.project.models.retain(|m| !ids.contains(&m.id));
}
