//! Live-Kanal für externe Steuerung (mslicer-ai MCP-Server).
//!
//! Aktiv mit `--live` oder eingeschaltetem Assistenten (der eingebaute Chat braucht ihn: ohne
//! Kanal arbeitet Claude, aber in mslicer erscheint nichts). Lauscht auf
//! 127.0.0.1:`MSLICER_LIVE_PORT` (Standard 47830). Scheitert das Binden (meist: eine andere
//! mslicer-Instanz hält den Port), merkt sich die App den Fehler ([`LiveError`]); der Chat sperrt
//! dann das Senden und bietet „Erneut versuchen“ ([`connect`]).
//! Protokoll: eine JSON-Nachricht pro Zeile, Antwort `ok` (Anfragen: `ok <json>`) bzw. `err <text>`
//! pro Zeile.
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
//! Eine Antwortoption eines `tip` darf statt Text ein Objekt
//! `{"label":"Elegoo Grau","action":{"select_resin":"elegoo-grau"}}` sein: beim Klick setzt die App
//! das Harz selbst und schickt das Label als Antwort.
//!
//! Anfragen an den Zustand der App beantwortet die UI im nächsten Frame mit `ok <json>`:
//! `list_models`, `export_model` (`name` optional; schreibt das Modell als STL ins Temp-Verzeichnis),
//! `list_resins`, `select_resin` (`name`) – Einzelheiten in [`super::live_query`]. Lesen darf jeder
//! Client, `select_resin` nur der Besitzer.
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
    time::{Duration, SystemTime},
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

use super::live_query::{self, Query, Reply, TipAction};
use crate::{
    core::{
        App,
        project::model::{Model, ModelId},
    },
    task::{LoadSliced, MeshAnalysis},
};

/// Höchstwartezeit des Listener-Threads auf die Antwort der UI.
const QUERY_TIMEOUT: Duration = Duration::from_secs(10);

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
        options: Vec<TipOption>,
    },
    /// Anfragen ([`live_query`]): Antwort `ok <json>`
    ListModels,
    ExportModel {
        #[serde(default)]
        name: Option<String>,
    },
    ListResins,
    SelectResin {
        name: String,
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

/// Antwortoption eines `tip`: Text oder `{"label":…,"action":{…}}`.
#[derive(Deserialize)]
#[serde(untagged)]
enum TipOption {
    Label(String),
    Action {
        label: String,
        #[serde(default)]
        action: Option<TipAction>,
    },
}

impl TipOption {
    fn split(self) -> (String, Option<TipAction>) {
        match self {
            TipOption::Label(label) => (label, None),
            TipOption::Action { label, action } => (label, action),
        }
    }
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
    /// Aktion je Option (parallel zu `options`)
    pub actions: Vec<Option<TipAction>>,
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
    /// Anfrage an den Zustand der App; die UI antwortet über den Kanal.
    Query(Query, Sender<Result<Reply, String>>),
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

/// Der Live-Kanal ließ sich nicht starten.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveError {
    pub port: u16,
    /// Adresse belegt – vermutlich läuft schon eine andere mslicer-Instanz.
    pub in_use: bool,
    /// Technischer Fehlertext (nur unter „Technische Details“).
    pub detail: String,
}

fn bind(port: u16) -> Result<TcpListener, LiveError> {
    TcpListener::bind(("127.0.0.1", port)).map_err(|err| LiveError {
        port,
        in_use: err.kind() == std::io::ErrorKind::AddrInUse,
        detail: format!("127.0.0.1:{port}: {err}"),
    })
}

/// Warum der eingebaute Chat nicht senden darf: Der Live-Kanal läuft nicht, weil er sich nicht
/// starten ließ – Claudes Ergebnisse kämen in mslicer nicht an. `None`, solange er läuft oder
/// noch nicht gestartet wurde (das holt [`process`] nach).
pub fn chat_blocked(running: bool, error: Option<&LiveError>) -> Option<&LiveError> {
    if running { None } else { error }
}

/// [`chat_blocked`] für die App.
pub fn blocked(app: &App) -> Option<&LiveError> {
    chat_blocked(app.live.is_some(), app.live_error.as_ref())
}

/// Startet den Live-Kanal (beim Start bzw. „Erneut versuchen“); merkt sich einen Fehler.
/// `true`, wenn er läuft.
pub fn connect(app: &mut App) -> bool {
    if app.live.is_some() {
        return true;
    }
    match Live::start() {
        Ok(live) => {
            app.live = Some(live);
            app.live_error = None;
            true
        }
        Err(err) => {
            app.live_error = Some(err);
            false
        }
    }
}

impl Live {
    /// Startet den Listener-Thread. Fehler (z. B. Port belegt) werden geloggt und geliefert.
    pub fn start() -> Result<Self, LiveError> {
        let port = std::env::var("MSLICER_LIVE_PORT")
            .ok()
            .and_then(|p| p.parse().ok())
            .unwrap_or(DEFAULT_PORT);
        let listener = bind(port).inspect_err(|err| {
            warn!("Live link: cannot bind {}", err.detail);
        })?;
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
        Ok(Self {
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

    /// Eintrag ins Protokoll (z. B. Harz vom Assistenten gewählt).
    pub fn note(&mut self, text: impl Into<String>) {
        self.push_log(text);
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
                Ok(None) => "ok".to_string(),
                Ok(Some(payload)) => format!("ok {payload}"),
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

/// Bearbeitet eine Zeile; `Some(json)` ist die Nutzlast einer Anfrage (`ok <json>`).
fn handle(line: &str, tx: &Sender<Message>, clients: &Mutex<Clients>, conn: &mut Conn) -> Result<Option<String>> {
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
            // lesende Anfragen darf jeder Client stellen
            Command::Status { .. } | Command::ListModels | Command::ExportModel { .. } | Command::ListResins => None,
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
        return Ok(None);
    }
    anyhow::ensure!(
        assistant_enabled(),
        "assistant is switched off in mslicer (Tools > Assistant)"
    );
    let query = match cmd {
        Command::ListModels => Some(Query::ListModels),
        Command::ExportModel { ref name } => Some(Query::ExportModel { name: name.clone() }),
        Command::ListResins => Some(Query::ListResins),
        Command::SelectResin { ref name } => Some(Query::SelectResin { name: name.clone() }),
        _ => None,
    };
    if let Some(query) = query {
        return ask_ui(tx, query).map(Some);
    }
    let msg = match cmd {
        Command::Hello { .. }
        | Command::ListModels
        | Command::ExportModel { .. }
        | Command::ListResins
        | Command::SelectResin { .. } => unreachable!("oben beantwortet"),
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
        Command::Tip { tab, title, kind, text, options } => {
            let (options, actions) = options.into_iter().map(TipOption::split).unzip();
            Message::Tip(tab, Tip { title, kind, text, options, actions })
        }
        Command::Sliced { path } => {
            anyhow::ensure!(path.exists(), "{} does not exist", path.display());
            Message::Sliced { path, from }
        }
        Command::Clear => Message::Clear { from },
        Command::Card { tab, title, blocks } => Message::Card(tab, Card { title, blocks }),
    };
    tx.send(msg).ok().context("ui closed")?;
    Ok(None)
}

/// Schickt eine Anfrage an die UI und wartet auf die Antwort (JSON-Nutzlast).
fn ask_ui(tx: &Sender<Message>, query: Query) -> Result<String> {
    let (reply_tx, reply_rx) = mpsc::channel();
    tx.send(Message::Query(query, reply_tx)).ok().context("ui closed")?;
    live_query::repaint();
    let reply = reply_rx
        .recv_timeout(QUERY_TIMEOUT)
        .map_err(|_| anyhow::anyhow!("mslicer did not answer in time (window minimised or busy?)"))?
        .map_err(anyhow::Error::msg)?;
    Ok(live_query::finish(reply)?.to_string())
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
    live_query::set_context(_ctx);
    // Assistent (wieder) eingeschaltet: Kanal starten, einmal – nach einem Fehler erst wieder
    // über „Erneut versuchen“
    if app.config.ui.assistant && app.live.is_none() && app.live_error.is_none() {
        connect(app);
    }
    let Some(live) = app.live.as_mut() else {
        return;
    };
    let messages: Vec<Message> = live.rx.try_iter().collect();

    for msg in messages {
        match msg {
            Message::Status(text, level) => {
                // Meldungen des eigenen Chat-Prozesses (Verbinden, Zwischenstände,
                // Fehlversuche) stehen im Werkzeugschritt und im Live-Protokoll, nicht als
                // eigene Zeile im Verlauf
                if !from_own_chat(&app.live.as_ref().unwrap().clients, &text) {
                    app.assistant_chat.push_system(text.clone());
                }
                app.live.as_mut().unwrap().push_log_level(text, level);
            }
            Message::Tip(tab, tip) => {
                if !(tip.title.is_empty() && tip.text.is_empty()) {
                    let Tip { title, kind, text, options, actions } = tip;
                    app.assistant_chat.push_tip(&tab, &title, &kind, &text, options, actions);
                    // eine Rückfrage braucht eine Antwort: eingeklappte Leiste aufklappen
                    app.config.ui.assistant_collapsed = false;
                }
            }
            Message::Query(query, reply) => {
                let _ = reply.send(live_query::answer(app, query));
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
                app.assistant_chat.push_system(match is_chat(&from) {
                    true => tr!("Scene cleared").to_owned(),
                    false => text.clone(),
                });
                app.live.as_mut().unwrap().push_log(text);
            }
            Message::Sliced { path, from } => {
                let name = path.file_name().map(|x| x.to_string_lossy().into_owned());
                app.tasks.add(LoadSliced::new(path));
                let name = name.unwrap_or_default();
                let text = format!("{} {name} ({} {from})", tr!("Slice result loaded:"), tr!("sent by"));
                app.assistant_chat.push_system(match is_chat(&from) {
                    true => format!("{} {name}", tr!("Slice result loaded:")),
                    false => text.clone(),
                });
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
                app.assistant_chat.push_system(match is_chat(&from) {
                    true => format!("{} ({count} {})", tr!("Scene updated"), tr!("objects")),
                    false => text.clone(),
                });
                app.live.as_mut().unwrap().push_log(text);
            }
        }
    }
}

/// Kennung des eingebauten Chats („mslicer-chat…“)?
fn is_chat(client: &str) -> bool {
    client.starts_with(CHAT_CLIENT_PREFIX)
}

/// Statuszeile, die vom eigenen Chat-Prozess stammt bzw. nur ihn betrifft: „Verbunden:/Getrennt:
/// mslicer-chat“, „mslicer-chat: …“ (als Nicht-Besitzer) oder ungekennzeichnet, solange der Chat
/// Besitzer ist. Ablehnungen fremder Sitzungen („will übernehmen“) zählen nicht dazu.
fn from_own_chat(clients: &Mutex<Clients>, text: &str) -> bool {
    for event in [tr!("Connected:"), tr!("Disconnected:")] {
        if let Some(name) = text.strip_prefix(event) {
            return is_chat(name.trim_start());
        }
    }
    if text.starts_with(tr!("Rejected:")) {
        return false;
    }
    if is_chat(text) {
        return true;
    }
    let c = lock(clients);
    // Statuszeilen anderer Clients tragen „<Kennung>: “ vorn
    let foreign = c.conns.iter().any(|(_, n)| text.starts_with(&format!("{n}: ")));
    !foreign && c.owner_name().is_some_and(|o| is_chat(&o))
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

    /// Port belegt → `in_use`; der Chat ist gesperrt, solange der Kanal nicht läuft.
    #[test]
    fn bind_error_and_chat_block() {
        let other = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = other.local_addr().unwrap().port();
        let err = bind(port).unwrap_err();
        assert!(err.in_use, "{err:?}");
        assert_eq!(err.port, port);
        assert!(err.detail.contains(&port.to_string()), "{err:?}");

        assert_eq!(chat_blocked(false, Some(&err)), Some(&err));
        assert_eq!(chat_blocked(true, Some(&err)), None);
        assert_eq!(chat_blocked(false, None), None);
        assert_eq!(chat_blocked(true, None), None);

        // andere Instanz beendet → „Erneut versuchen“ gelingt
        drop(other);
        assert!(bind(port).is_ok());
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

    /// Anfragen: die UI antwortet über den Kanal, der Client bekommt `ok <json>`; lesen darf
    /// jeder, `select_resin` nur der Besitzer. `tip`-Optionen als Text oder mit Aktion.
    #[test]
    fn queries_and_tip_actions() {
        let clients = Mutex::new(Clients::default());
        let (tx, rx) = mpsc::channel();
        let mut a = Conn { id: lock(&clients).connect(), announced: false, rejected: false };
        let mut b = Conn { id: lock(&clients).connect(), announced: false, rejected: false };
        handle(r#"{"cmd":"hello","client":"A"}"#, &tx, &clients, &mut a).unwrap();
        // „UI“: beantwortet Anfragen wie live_query::answer
        let ui = thread::spawn(move || {
            let mut seen = Vec::new();
            for msg in rx {
                match msg {
                    Message::Query(q, reply) => {
                        let r = match q {
                            Query::ListModels => {
                                seen.push("list_models".to_owned());
                                Ok(Reply::Json(serde_json::json!({"models": [{"name": "Hook"}]})))
                            }
                            Query::ExportModel { name } => {
                                seen.push(format!("export {name:?}"));
                                Err("Mehrere Modelle geöffnet: „A“, „B“".to_owned())
                            }
                            Query::ListResins => Ok(Reply::Json(serde_json::json!({"resins": []}))),
                            Query::SelectResin { name } => {
                                seen.push(format!("select {name}"));
                                Ok(Reply::Json(serde_json::json!({"id": name})))
                            }
                        };
                        reply.send(r).unwrap();
                    }
                    Message::Tip(_, tip) => {
                        seen.push(format!("tip {:?} {:?}", tip.options, tip.actions));
                    }
                    _ => {}
                }
            }
            seen
        });
        let models = handle(r#"{"cmd":"list_models"}"#, &tx, &clients, &mut b).unwrap().unwrap();
        let v: serde_json::Value = serde_json::from_str(&models).unwrap();
        assert_eq!(v["models"][0]["name"], "Hook");
        let err = handle(r#"{"cmd":"export_model"}"#, &tx, &clients, &mut a).unwrap_err();
        assert!(err.to_string().contains("„A“"), "{err}");
        assert!(handle(r#"{"cmd":"list_resins"}"#, &tx, &clients, &mut b).unwrap().is_some());
        // nur der Besitzer darf das Harz setzen
        assert!(handle(r#"{"cmd":"select_resin","name":"x"}"#, &tx, &clients, &mut b).is_err());
        let sel = handle(r#"{"cmd":"select_resin","name":"grau"}"#, &tx, &clients, &mut a).unwrap().unwrap();
        assert!(sel.contains("grau"));
        let tip = r#"{"cmd":"tip","tab":"slice","title":"Harz?","options":["Wie eingestellt",
            {"label":"Elegoo Grau","action":{"select_resin":"elegoo-grau"}},{"label":"Nur Text"}]}"#;
        assert_eq!(handle(tip, &tx, &clients, &mut a).unwrap(), None);
        drop(tx);
        let seen = ui.join().unwrap();
        assert_eq!(seen[0], "list_models");
        assert_eq!(seen[1], "export None");
        assert_eq!(seen[2], "select grau");
        assert_eq!(
            seen[3],
            r#"tip ["Wie eingestellt", "Elegoo Grau", "Nur Text"] [None, Some(SelectResin("elegoo-grau")), None]"#
        );
    }
}
