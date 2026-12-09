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
//! {"cmd":"tip","tab":"supports","title":"Spitze verstärken","kind":"Vorschlag","text":"…",
//!  "options":["Verstärken","So lassen"]}
//! {"cmd":"sliced","path":"/tmp/x.goo"}
//! {"cmd":"clear"}
//! {"cmd":"card","tab":"supports","title":"Halt","blocks":[{"head":"…","tag":"…","rows":[["Inseln ohne Halt","0","ok"]]}]}
//! ```
//! Szenen-Modelle sind in Plattform-Koordinaten (mm, Ursprung Plattformmitte, z = 0 Plattform)
//! und werden **nicht** zentriert. Jede neue Szene ersetzt die vorherigen Live-Modelle;
//! vom Nutzer selbst geladene Modelle bleiben unberührt. `role`, `rotation_deg` und `supports`
//! sind optional: die Meshes sind bereits gedreht, die Drehung bzw. Stützenzahl des Assistenten
//! wird nur angezeigt. `level` einer Statusmeldung (`ok` | `warn`) färbt nur den Punkt im
//! Protokoll. Ein `tip` erscheint als Vorschlag im Verlauf der Chat-Leiste, mit Antwortknöpfen aus
//! `options` (sonst „Übernehmen“/„Verwerfen“); ein Klick schickt die Antwort als Nachricht. Leerer
//! Titel und Text werden ignoriert. Eine `card` steht in der Ergebnis-Karte ihres Reiters, im
//! Chat als Verweis. Szene, Slice-Ergebnis, Leeren und Statuszeilen erscheinen als Systemzeilen
//! im Chat. Die vorige Szene samt Karten bleibt im Speicher („Vorige Szene“ in der Chat-Leiste).
//!
//! Absender und Schreibsperre: Clients senden zuerst `{"cmd":"hello","client":"<kennung>","pid":N}`
//! (ohne hello heißt der Client „unbekannt“). Mehrere Verbindungen sind möglich, aber nur der
//! Besitzer darf schreiben (`scene`, `sliced`, `clear`, `card`, `tip`); die erste Verbindung wird
//! Besitzer, nach seiner Trennung ist der Platz frei. Alle anderen erhalten auf schreibende
//! Befehle (und auf ihr hello) `err mslicer ist mit einer anderen Sitzung verbunden: <Besitzer>`;
//! `status` geht durch und erscheint mit Absender im Protokoll. Ein Client, dessen Kennung mit
//! `mslicer-chat` beginnt (der eingebaute Chat), übernimmt beim hello automatisch.

use std::{
    fs::File,
    io::{BufRead, BufReader, Write},
    net::{TcpListener, TcpStream},
    path::PathBuf,
    sync::{
        Arc, Mutex, MutexGuard,
        mpsc::{self, Receiver, Sender},
    },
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
    /// Erste Nachricht eines Clients: Kennung (für Protokoll und Schreibsperre) und Prozess-ID.
    Hello {
        client: String,
        #[serde(default)]
        pid: Option<u32>,
    },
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
        /// Antwortknöpfe (leer: „Übernehmen“ / „Verwerfen“)
        #[serde(default)]
        options: Vec<String>,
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

/// Vorschlag bzw. Rückfrage des Assistenten (im Chat-Verlauf mit Antwortknöpfen).
#[derive(Clone, Default)]
pub struct Tip {
    pub title: String,
    pub kind: String,
    pub text: String,
    pub options: Vec<String>,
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

/// Nachricht vom Listener an die UI. `from` ist die Kennung des sendenden Clients.
enum Message {
    Scene {
        title: Option<String>,
        platform: Option<Platform>,
        models: Vec<(String, Mesh, Option<[f32; 3]>, LiveRole)>,
        rotation_deg: Option<[f32; 3]>,
        supports: Option<usize>,
        from: String,
    },
    /// Protokolleintrag (Statuszeile eines Clients oder Ereignis des Live-Kanals)
    Status(String, LogLevel),
    Sliced { path: PathBuf, from: String },
    Clear { from: String },
    Card(String, Card),
    Tip(String, Tip),
}

/// Kennung eines Clients ohne `hello`.
fn unknown_client() -> String {
    tr!("unknown").to_owned()
}

/// Antwort an abgelehnte Clients (fester Text, der MCP-Server erkennt „anderen Sitzung“).
const BUSY_PREFIX: &str = "mslicer ist mit einer anderen Sitzung verbunden: ";

/// Kennungs-Präfix des eingebauten Chats: übernimmt beim `hello` automatisch.
pub const CHAT_CLIENT_PREFIX: &str = "mslicer-chat";

/// Verbundene Clients und Schreibsperre: nur der Besitzer darf schreiben.
#[derive(Default)]
struct Clients {
    next_id: u64,
    /// (Verbindungs-ID, Kennung), älteste zuerst
    conns: Vec<(u64, String)>,
    owner: Option<u64>,
    /// Kennung des zuletzt abgelehnten Clients (solange er verbunden ist)
    pending: Option<String>,
}

impl Clients {
    fn name(&self, id: u64) -> Option<&str> {
        self.conns.iter().find(|(i, _)| *i == id).map(|(_, n)| n.as_str())
    }

    /// Neue Verbindung; die erste (bzw. bei freiem Platz jede) wird Besitzer.
    fn connect(&mut self) -> u64 {
        self.next_id += 1;
        let id = self.next_id;
        self.conns.push((id, unknown_client()));
        if self.owner.is_none() {
            self.owner = Some(id);
        }
        id
    }

    fn disconnect(&mut self, id: u64) {
        self.conns.retain(|(i, _)| *i != id);
        if self.owner == Some(id) {
            self.owner = None;
        }
        self.clear_stale_pending();
    }

    fn clear_stale_pending(&mut self) {
        if let Some(p) = &self.pending
            && !self.conns.iter().any(|(i, n)| n == p && Some(*i) != self.owner)
        {
            self.pending = None;
        }
    }

    /// `hello`: Kennung setzen; der eingebaute Chat übernimmt sofort. Danach wie ein
    /// schreibender Befehl geprüft, damit der Client gleich erfährt, ob er schreiben darf.
    fn hello(&mut self, id: u64, client: &str) -> Result<(), String> {
        if let Some((_, name)) = self.conns.iter_mut().find(|(i, _)| *i == id) {
            *name = client.to_owned();
        }
        if client.starts_with(CHAT_CLIENT_PREFIX) {
            self.owner = Some(id);
            self.clear_stale_pending();
        }
        self.check_write(id)
    }

    /// Darf `id` schreiben? Bei freiem Platz wird `id` Besitzer. Sonst `Err(Besitzer)`, und `id`
    /// wird als wartender Client vermerkt.
    fn check_write(&mut self, id: u64) -> Result<(), String> {
        match self.owner {
            None => {
                self.owner = Some(id);
                self.clear_stale_pending();
                Ok(())
            }
            Some(o) if o == id => Ok(()),
            Some(o) => {
                self.pending = self.name(id).map(str::to_owned);
                Err(self.name(o).map(str::to_owned).unwrap_or_else(unknown_client))
            }
        }
    }

    /// Macht die (jüngste) Verbindung mit dieser Kennung zum Besitzer.
    fn take_over(&mut self, client: &str) -> bool {
        let Some(&(id, _)) = self.conns.iter().rev().find(|(_, n)| n == client) else {
            return false;
        };
        self.owner = Some(id);
        self.clear_stale_pending();
        true
    }

    fn owner_name(&self) -> Option<String> {
        self.owner.and_then(|o| self.name(o)).map(str::to_owned)
    }
}

fn lock(clients: &Mutex<Clients>) -> MutexGuard<'_, Clients> {
    clients.lock().unwrap_or_else(|e| e.into_inner())
}

pub struct Live {
    rx: Receiver<Message>,
    port: u16,
    /// verbundene Clients und Besitzer (geteilt mit den Verbindungs-Threads)
    clients: Arc<Mutex<Clients>>,
    title: Option<String>,
    log: Vec<LogEntry>,
    models: Vec<ModelId>,
    /// Rolle je Live-Objekt (parallel zu `models`)
    roles: Vec<LiveRole>,
    rotation_deg: Option<[f32; 3]>,
    supports: Option<usize>,
    cards: std::collections::HashMap<String, Card>,
    /// aktuelle und vorige Szene des Assistenten („Vorige Szene“)
    memory: SceneMemory,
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
        let clients = Arc::new(Mutex::new(Clients::default()));
        let shared = clients.clone();
        thread::spawn(move || {
            // je Verbindung ein Thread, damit weitere Clients sofort eine Antwort bekommen
            for stream in listener.incoming().flatten() {
                let (tx, clients) = (tx.clone(), shared.clone());
                thread::spawn(move || {
                    let id = lock(&clients).connect();
                    if let Err(err) = serve(stream, &tx, &clients, id) {
                        warn!("Live link client error: {err}");
                    }
                    lock(&clients).disconnect(id);
                });
            }
        });
        Some(Self {
            rx,
            port,
            clients,
            title: None,
            log: vec![entry(tr!("Waiting for mslicer-ai …"), LogLevel::Info)],
            models: Vec::new(),
            roles: Vec::new(),
            rotation_deg: None,
            supports: None,
            cards: Default::default(),
            memory: Default::default(),
        })
    }

    /// Mindestens ein Client verbunden.
    pub fn connected(&self) -> bool {
        !lock(&self.clients).conns.is_empty()
    }

    /// Kennung des Clients, der schreiben darf („verbunden mit <Kennung>“).
    pub fn owner(&self) -> Option<String> {
        lock(&self.clients).owner_name()
    }

    /// Kennung des zuletzt abgelehnten, noch verbundenen Clients („<X> möchte übernehmen“).
    pub fn pending_client(&self) -> Option<String> {
        lock(&self.clients).pending.clone()
    }

    /// Gibt dem verbundenen Client `client` die Schreibrechte (Knopf „Übernehmen“).
    /// `false`, wenn kein solcher Client verbunden ist.
    pub fn take_over(&mut self, client: &str) -> bool {
        let ok = lock(&self.clients).take_over(client);
        if ok {
            self.push_log_level(format!("{} {client}", tr!("Taken over by")), LogLevel::Ok);
        }
        ok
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

    /// Gibt es eine vorige Szene, die [`restore_previous_scene`] wiederherstellen kann?
    pub fn has_previous_scene(&self) -> bool {
        self.memory.previous.is_some()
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

fn serve(stream: TcpStream, tx: &Sender<Message>, clients: &Mutex<Clients>, id: u64) -> Result<()> {
    let mut writer = stream.try_clone()?;
    let reader = BufReader::new(stream);
    let mut conn = Conn { id, announced: false, rejected: false };
    let result = (|| -> Result<()> {
        for line in reader.lines() {
            let line = line?;
            if line.trim().is_empty() {
                continue;
            }
            let reply = match handle(&line, tx, clients, &mut conn) {
                Ok(()) => "ok".to_string(),
                Err(err) => format!("err {err:#}"),
            };
            writeln!(writer, "{reply}")?;
            writer.flush()?;
        }
        Ok(())
    })();
    if conn.announced {
        let name = lock(clients).name(id).map(str::to_owned).unwrap_or_else(unknown_client);
        let _ = tx.send(Message::Status(format!("{} {name}", tr!("Disconnected:")), LogLevel::Info));
    }
    result
}

/// Zustand einer Verbindung im Listener-Thread.
struct Conn {
    id: u64,
    /// „Verbunden: …“ schon protokolliert (beim hello bzw. ersten Befehl älterer Clients)
    announced: bool,
    /// Ablehnung schon protokolliert (nur einmal je Verbindung)
    rejected: bool,
}

fn handle(line: &str, tx: &Sender<Message>, clients: &Mutex<Clients>, conn: &mut Conn) -> Result<()> {
    let cmd: Result<Command> = serde_json::from_str(line).context("invalid command");
    if !conn.announced {
        conn.announced = true;
        let name = match &cmd {
            Ok(Command::Hello { client, pid }) => {
                info!("Live link: client {client:?} (pid {pid:?})");
                client.clone()
            }
            _ => unknown_client(),
        };
        let _ = tx.send(Message::Status(format!("{} {name}", tr!("Connected:")), LogLevel::Ok));
    }
    let cmd = cmd?;
    // Schreibsperre: nur der Besitzer darf die Szene ändern
    let check = {
        let mut c = lock(clients);
        match &cmd {
            Command::Hello { client, .. } => Some(c.hello(conn.id, client)),
            Command::Status { .. } => None,
            _ => Some(c.check_write(conn.id)),
        }
    };
    let from = lock(clients).name(conn.id).map(str::to_owned).unwrap_or_else(unknown_client);
    match check {
        Some(Ok(())) => conn.rejected = false,
        Some(Err(_)) | None => {}
    }
    if let Some(Err(owner)) = check {
        if !conn.rejected {
            conn.rejected = true;
            let _ = tx.send(Message::Status(
                format!("{} {from} – {} {owner}", tr!("Rejected:"), tr!("mslicer is connected to")),
                LogLevel::Warn,
            ));
        }
        anyhow::bail!("{BUSY_PREFIX}{owner}");
    }
    if let Command::Hello { .. } = cmd {
        return Ok(());
    }
    anyhow::ensure!(
        assistant_enabled(),
        "assistant is switched off in mslicer (Tools > Assistant)"
    );
    let msg = match cmd {
        Command::Hello { .. } => unreachable!("oben beantwortet"),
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
                from,
            }
        }
        Command::Status { text, level } => {
            // Statuszeilen anderer Sitzungen mit Absender
            let owner = matches!(lock(clients).owner, Some(o) if o == conn.id);
            let text = if owner { text } else { format!("{from}: {text}") };
            Message::Status(text, LogLevel::parse(level.as_deref()))
        }
        Command::Tip { tab, title, kind, text, options } => Message::Tip(tab, Tip { title, kind, text, options }),
        Command::Sliced { path } => {
            anyhow::ensure!(path.exists(), "{} does not exist", path.display());
            Message::Sliced { path, from }
        }
        Command::Clear => Message::Clear { from },
        Command::Card { tab, title, blocks } => Message::Card(tab, Card { title, blocks }),
    };
    tx.send(msg).ok().context("ui closed")
}

/// Szene des Assistenten, wie sie zuletzt geschickt wurde (Meshes teilen sich die Daten).
#[derive(Clone)]
struct SceneData {
    title: Option<String>,
    platform: Option<Platform>,
    models: Vec<(String, Mesh, Option<[f32; 3]>, LiveRole)>,
    rotation_deg: Option<[f32; 3]>,
    supports: Option<usize>,
}

/// Aktuelle Szene und die vorige samt ihren Karten (ein Schritt zurück).
#[derive(Default)]
struct SceneMemory {
    current: Option<SceneData>,
    previous: Option<(Option<SceneData>, std::collections::HashMap<String, Card>)>,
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
            Message::Status(text, level) => {
                app.assistant_chat.push_system(text.clone());
                app.live.as_mut().unwrap().push_log_level(text, level);
            }
            Message::Tip(tab, tip) => {
                if !(tip.title.is_empty() && tip.text.is_empty()) {
                    let Tip { title, kind, text, options } = tip;
                    app.assistant_chat.push_tip(&tab, &title, &kind, &text, options);
                    // eine Rückfrage braucht eine Antwort: eingeklappte Leiste aufklappen
                    app.config.ui.assistant_collapsed = false;
                }
            }
            Message::Card(tab, card) => {
                if !card.blocks.is_empty() {
                    app.assistant_chat.push_card(&tab, &card.title);
                }
                app.live.as_mut().unwrap().cards.insert(tab, card);
            }
            Message::Clear { from } => {
                remember_current(app.live.as_mut().unwrap());
                app.live.as_mut().unwrap().cards.clear();
                remove_live_models(app);
                let text = format!("{} {from}", tr!("Scene cleared by"));
                app.assistant_chat.push_system(text.clone());
                app.live.as_mut().unwrap().push_log(text);
            }
            Message::Sliced { path, from } => {
                let name = path.file_name().map(|x| x.to_string_lossy().into_owned());
                app.tasks.add(LoadSliced::new(path));
                let text = format!("{} {} ({} {from})", tr!("Slice result loaded:"), name.unwrap_or_default(), tr!("sent by"));
                app.assistant_chat.push_system(text.clone());
                app.live.as_mut().unwrap().push_log(text);
            }
            Message::Scene {
                title,
                platform,
                models,
                rotation_deg,
                supports,
                from,
            } => {
                let count = models.len();
                let scene = SceneData { title, platform, models, rotation_deg, supports };
                remember_current(app.live.as_mut().unwrap());
                apply_scene(app, scene);
                let text = format!("{} {from} ({count} {})", tr!("Scene updated by"), tr!("objects"));
                app.assistant_chat.push_system(text.clone());
                app.live.as_mut().unwrap().push_log(text);
            }
        }
    }
}

/// Merkt die aktuelle Szene samt Karten als vorige (vor einer neuen Szene oder dem Leeren).
fn remember_current(live: &mut Live) {
    if let Some(current) = live.memory.current.take() {
        live.memory.previous = Some((Some(current), live.cards.clone()));
    }
}

/// „Vorige Szene“: stellt die Szene vor der letzten Änderung des Assistenten samt ihren Karten
/// wieder her (ein Schritt); die ersetzte Szene wird zur vorigen, ein zweiter Aufruf geht also
/// wieder vor.
pub fn restore_previous_scene(app: &mut App) {
    let Some(live) = app.live.as_mut() else {
        return;
    };
    let Some((scene, cards)) = live.memory.previous.take() else {
        return;
    };
    let current = live.memory.current.take();
    let current_cards = std::mem::replace(&mut live.cards, cards);
    live.memory.previous = Some((current, current_cards));
    match scene {
        Some(scene) => apply_scene(app, scene),
        None => remove_live_models(app),
    }
    let text = tr!("Previous scene restored");
    app.assistant_chat.push_system(text);
    app.live.as_mut().unwrap().push_log(text);
}

/// Ersetzt die Live-Modelle durch `scene` und merkt sie als aktuelle Szene.
fn apply_scene(app: &mut App, scene: SceneData) {
    app.live.as_mut().unwrap().memory.current = Some(scene.clone());
    let SceneData { title, platform, models, rotation_deg, supports } = scene;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owner_lock() {
        let mut c = Clients::default();
        let a = c.connect();
        let b = c.connect();
        assert_eq!(c.hello(a, "mslicer-ai (PID 1)"), Ok(()));
        // zweiter Client: hello und schreibende Befehle abgelehnt, Besitzer genannt
        assert_eq!(c.hello(b, "mslicer-ai (PID 2)"), Err("mslicer-ai (PID 1)".into()));
        assert_eq!(c.check_write(b), Err("mslicer-ai (PID 1)".into()));
        assert_eq!(c.owner_name().as_deref(), Some("mslicer-ai (PID 1)"));
        assert_eq!(c.pending.as_deref(), Some("mslicer-ai (PID 2)"));
        assert_eq!(c.check_write(a), Ok(()));

        // Besitzer getrennt: Platz frei, der nächste Schreibende übernimmt
        c.disconnect(a);
        assert_eq!(c.owner_name(), None);
        assert_eq!(c.check_write(b), Ok(()));
        assert_eq!(c.owner_name().as_deref(), Some("mslicer-ai (PID 2)"));
        assert_eq!(c.pending, None);

        // eingebauter Chat übernimmt beim hello sofort
        let chat = c.connect();
        assert_eq!(c.hello(chat, "mslicer-chat"), Ok(()));
        assert_eq!(c.owner_name().as_deref(), Some("mslicer-chat"));
        assert_eq!(c.check_write(b), Err("mslicer-chat".into()));
        assert_eq!(c.pending.as_deref(), Some("mslicer-ai (PID 2)"));

        // „Übernehmen“-Knopf
        assert!(c.take_over("mslicer-ai (PID 2)"));
        assert_eq!(c.owner_name().as_deref(), Some("mslicer-ai (PID 2)"));
        assert_eq!(c.pending, None);
        assert!(!c.take_over("gibt es nicht"));

        // wartender Client getrennt: kein „möchte übernehmen“ mehr
        assert!(c.check_write(chat).is_err());
        assert_eq!(c.pending.as_deref(), Some("mslicer-chat"));
        c.disconnect(chat);
        assert_eq!(c.pending, None);
    }

    #[test]
    fn handle_rejects_second_client() {
        let clients = Mutex::new(Clients::default());
        let (tx, rx) = mpsc::channel();
        let mut a = Conn { id: lock(&clients).connect(), announced: false, rejected: false };
        let mut b = Conn { id: lock(&clients).connect(), announced: false, rejected: false };
        handle(r#"{"cmd":"hello","client":"A","pid":1}"#, &tx, &clients, &mut a).unwrap();
        let err = handle(r#"{"cmd":"hello","client":"B","pid":2}"#, &tx, &clients, &mut b).unwrap_err();
        assert_eq!(err.to_string(), format!("{BUSY_PREFIX}A"));
        let card = r#"{"cmd":"card","tab":"model","title":"x","blocks":[]}"#;
        assert!(handle(card, &tx, &clients, &mut b).is_err());
        handle(r#"{"cmd":"status","text":"hallo"}"#, &tx, &clients, &mut b).unwrap();
        // ältere Clients ohne hello heißen „unbekannt“
        let mut c = Conn { id: lock(&clients).connect(), announced: false, rejected: false };
        assert!(handle(r#"{"cmd":"clear"}"#, &tx, &clients, &mut c).is_err());
        // (Sprache kann ein paralleler i18n-Test umschalten)
        assert!(matches!(lock(&clients).name(c.id), Some("unknown" | "unbekannt")));

        let logs: Vec<String> = rx
            .try_iter()
            .filter_map(|m| match m {
                Message::Status(t, _) => Some(t),
                _ => None,
            })
            .collect();
        assert!(logs.iter().any(|t| t.ends_with(": hallo") && t.starts_with('B')), "{logs:?}");
        // Ablehnung nur einmal je Verbindung protokolliert
        assert_eq!(logs.iter().filter(|t| t.contains(" B ")).count(), 1, "{logs:?}");
    }
}
