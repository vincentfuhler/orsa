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
//! Drucker (ORSA, D6): `list_printers` liefert den gewählten Drucker (`printer`: Name, `confirmed`,
//! Maße, Pixel, `format`) und die Vorlagen (geprüfte zuerst); `select_printer` (`name`) wählt einen
//! (nur der Besitzer, nur nach ausdrücklicher Wahl des Nutzers). Auswahlblöcke können Optionen
//! `{"label":"Saturn 4 Ultra 16K","action":{"select_printer":"Elegoo Saturn 4 Ultra 16K"}}` und
//! `{"label":"Anderer …","action":"choose_printer"}` (öffnet die Auswahl) tragen. Ist der Drucker
//! nicht bestätigt (`confirmed: false`, auch in `list_models` und `current.toml`), fragt Claude vor
//! dem ersten Slicen so nach.
//!
//! Anfragen an den Zustand der App beantwortet die UI im nächsten Frame mit `ok <json>`:
//! `list_models`, `export_model` (`name` optional; schreibt das Modell als STL ins Temp-Verzeichnis,
//! liefert `id` und `visible_faces`), `list_resins`, `select_resin` (`name`), `visible_faces`
//! (`name` optional) und `pick_visible_faces` (`question`, `name` optional: Chat-Block
//! „Sichtflächen wählen“; das Ergebnis kommt mit „Fertig“ als Chat-Nachricht) – Einzelheiten in
//! [`super::live_query`]. Lesen darf jeder Client, `select_resin`, `save_resin` (eigenes
//! Harzprofil schreiben) und `pick_visible_faces` nur der Besitzer. `supports` (`id` oder `name` optional) liefert die Stützen eines Modells (auch die im
//! Menüband erzeugten oder bearbeiteten) als `SupportSet` im Rahmen von `export_model` samt
//! Kennung des Stands (`hash`, `rev`) – so kennt Claude sie beim nächsten Werkzeugaufruf.
//!
//! Löcher (ORSA): `set_holes` (`id`, `holes` = volle Liste im Rahmen von `export_model`,
//! `regenerate_supports`, `effects`) bohrt als ein ⌘Z-Schritt; `hole_preview` legt Vorschläge als
//! Vorschau ab (Netz unverändert), `apply_hole_preview` bohrt die angehakten, `discard_hole_preview`
//! verwirft sie (auch als `tip`-Aktion `"apply_hole_preview"`/`"discard_hole_preview"`). Alle
//! schreibend (nur der Besitzer). `export_model` liefert das gebohrte Netz samt `holes` (Rahmen
//! des Exports) und `holes_hash`; `supports` liefert `holes_hash` – ändert er sich (⌘Z, Menü),
//! lädt Claude das Modell neu.
//!
//! Tankreinigung (ORSA, T5): `tank_cleaning` (`tab` 1|2 optional) öffnet den Dialog und liefert
//! die Schritte von Reiter 2 (`steps`, `warning`, `hint`, `printer_menu_path`);
//! `insert_tank_grip` (`width_mm`, `count` 1–4, optional) legt Griffe als Werkzeugteil auf freie
//! Plätze (ein ⌘Z-Schritt) – nur nach ausdrücklicher Zustimmung des Nutzers. Auswahlblöcke können
//! `{"label":"Griff hinzufügen","action":{"insert_tank_grip":{"count":1}}}` (Klick = Zustimmung,
//! ORSA fügt selbst ein) und `"action":"open_tank_cleaning"` tragen. Beide Befehle schreibend.
//! `list_models` nennt Werkzeugteile mit `tool_part` (`calibration_body` | `tank_grip`): ohne
//! Stützen, Risikoprüfung und Löcher – `set_holes`/`hole_preview` lehnen sie ab, Stützen aus einer
//! Szene werden an ihnen nicht übernommen.
//!
//! Ein Szenen-Modell mit `"replaces": <id aus export_model>` ist das Original des Nutzers: Die App
//! legt keine Kopie an, sondern dreht das Original relativ zu seiner Lage beim Export
//! (`rotation_deg`) und hebt es wie das Szenen-Netz an (Verlaufseintrag, ⌘Z); seine XY-Lage bleibt,
//! die übrigen Objekte (Stützen, Marker) werden mitverschoben. Passt das Netz nicht (andere
//! Dreieckszahl/Maße, Skalierung geändert), erscheint wie bisher eine Kopie.
//!
//! Stützen als Daten: Eine Szene mit `"support_set": {"geometry": n, "set": {…SupportSet…}}`
//! (gleiche `supportgen::GEOMETRY_VERSION`) übernimmt die Stützen als `SupportSet` am Original
//! (`replaces`, keine Vorschau) – das Objekt mit Rolle `supports` wird dann nicht angelegt.
//! Sonst (ältere Engine, andere Geometrie-Version) erscheint wie bisher das Stützen-Netz.
//!
//! Lage-Vorschau: Eine Szene mit `"preview": true` zeigt eine vorgeschlagene Lage nur als
//! Vorschau (gelb getönt, „Vorschau“, Leiste mit „Übernehmen“/„Verwerfen“). Ein Original
//! (`replaces`) bleibt dabei unverändert und wird nur in der Vorschau-Lage (auf der Platte)
//! gezeichnet; die übrigen Szenen-Objekte ersetzen die bisherigen wie sonst auch. „Übernehmen“
//! (Knopf, `tip`-Aktion `"apply_preview"` oder Befehl `{"cmd":"apply_preview"}`) dreht das Original
//! mit Verlaufseintrag (⌘Z) in diese Lage; „Verwerfen“ (`"discard_preview"`) stellt die Szene vor
//! der Vorschau wieder her. Beide Befehle antworten `ok <json>` (`{"applied":true,
//! "rotation_deg":[…]}`, bereits übernommen: zusätzlich `"already":true`; `{"discarded":true}`),
//! ohne offene Vorschau `err …`.
//!
//! Markierungen: Szenen-Objekte mit `"role":"marker"` (z. B. Inseln ohne Halt) sind Hinweise,
//! keine Druckobjekte – sie stehen nicht in der Objektliste, werden nicht gesliced und erscheinen
//! als kleine Punkte (Ansicht › Darstellung › Markierungen). `"points":[[x,y,z],…]` gibt die
//! Punkte an; ohne Angabe gilt die Mitte jedes zusammenhängenden Teils des Netzes.
//!
//! Absender und Schreibsperre: Clients senden zuerst `{"cmd":"hello","client":"<kennung>","pid":N}`
//! (ohne hello heißt der Client „unbekannt“). Mehrere Verbindungen sind möglich, aber nur der
//! Besitzer darf schreiben (`scene`, `sliced`, `clear`, `card`, `tip`); die erste Verbindung wird
//! Besitzer, nach seiner Trennung ist der Platz frei. Alle anderen erhalten auf schreibende
//! Befehle (und auf ihr hello) `err mslicer ist mit einer anderen Sitzung verbunden: <Besitzer>`;
//! `status` geht durch und erscheint mit Absender im Protokoll. `{"cmd":"open_file","path":…}`
//! öffnet eine Datei wie ein Doppelklick (so übergibt ein zweiter Start seine Dateien, siehe
//! [`super::open_files`]); das darf jeder Client, auch bei ausgeschaltetem Assistenten. Ein
//! Client, dessen Kennung mit `mslicer-chat` beginnt (der eingebaute Chat), übernimmt beim hello
//! automatisch.

use std::{
    collections::{HashMap, HashSet},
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
use nalgebra::{Matrix4, Rotation3, Vector2, Vector3};
use serde::Deserialize;
use slicer::geometry::{bounds::Bounds3D, mesh::Mesh};
use tracing::{info, warn};

use super::live_query::{self, Query, Reply, TipAction};
use crate::interface::chat::Origin;
use crate::{
    core::{
        App,
        history::{AssistantChange, ModelState, StateChange},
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
        /// Nur Vorschau einer vorgeschlagenen Lage (Original unverändert bis „Übernehmen“)
        #[serde(default)]
        preview: bool,
        /// ORSA: Stützen als Daten `{"geometry": n, "set": SupportSet}` – werden am Original
        /// (`replaces`) übernommen statt des Stützen-Netzes (siehe [`adopt_supports`]).
        #[serde(default)]
        support_set: Option<serde_json::Value>,
    },
    /// Lage-Vorschau übernehmen bzw. verwerfen (Antwort `ok <json>`)
    ApplyPreview,
    DiscardPreview,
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
        /// ORSA: Modell-ID (Vorrang vor `name`)
        #[serde(default)]
        id: Option<u32>,
    },
    /// ORSA: Stützen eines Modells im Rahmen von `export_model` (lesend, siehe [`live_query`])
    Supports {
        #[serde(default)]
        id: Option<u32>,
        #[serde(default)]
        name: Option<String>,
    },
    ListResins,
    SelectResin {
        name: String,
    },
    /// ORSA: eigenes Harzprofil schreiben (`resins/<id>.toml`, schreibend, siehe [`live_query`])
    SaveResin {
        resin: serde_json::Value,
        #[serde(default)]
        id: Option<String>,
        #[serde(default)]
        overwrite: bool,
    },
    /// ORSA (D6): gewählter Drucker (bestätigt?) und Vorlagen (lesend)
    ListPrinters,
    /// ORSA (D6): Drucker wählen – nur nach ausdrücklicher Wahl des Nutzers (schreibend)
    SelectPrinter {
        name: String,
    },
    /// Chat-Block „Sichtflächen wählen“ (schreibend, Antwort sofort)
    PickVisibleFaces {
        #[serde(default)]
        question: Option<String>,
        #[serde(default)]
        name: Option<String>,
    },
    /// gespeicherte Sichtflächen eines Modells (lesend)
    VisibleFaces {
        #[serde(default)]
        name: Option<String>,
    },
    Sliced {
        path: PathBuf,
    },
    Clear,
    /// ORSA: Datei öffnen wie per Doppelklick (zweiter Start übergibt seine Dateien; jeder
    /// Client, auch bei ausgeschaltetem Assistenten).
    OpenFile {
        path: PathBuf,
    },
    /// ORSA: Löcher eines Modells setzen (volle Liste im Rahmen von `export_model`), ein
    /// ⌘Z-Schritt; Antwort `ok {"holes":n,"triangles":…,"removed_supports":k,…}`
    SetHoles {
        id: u32,
        holes: Vec<holes::Hole>,
        #[serde(default)]
        regenerate_supports: bool,
        #[serde(default)]
        effects: Vec<holes::ZoneEffect>,
    },
    /// ORSA: vorgeschlagene Löcher als Vorschau (Netz unverändert, „Bohren“/„Verwerfen“)
    HolePreview {
        id: u32,
        holes: Vec<holes::Hole>,
        #[serde(default)]
        effects: Vec<holes::ZoneEffect>,
        #[serde(default = "yes")]
        regenerate_supports: bool,
    },
    /// ORSA: Loch-Vorschau bohren bzw. verwerfen (`id` optional: das Modell mit Vorschau)
    ApplyHolePreview {
        #[serde(default)]
        id: Option<u32>,
    },
    DiscardHolePreview {
        #[serde(default)]
        id: Option<u32>,
    },
    /// ORSA (Tankreinigung T5): Dialog „Tankreinigung“ öffnen (`tab` 1 oder 2, optional)
    TankCleaning {
        #[serde(default)]
        tab: Option<u8>,
    },
    /// ORSA (Tankreinigung T5): Griff(e) einfügen (`width_mm`, `count` optional) – nur nach
    /// ausdrücklicher Zustimmung des Nutzers
    InsertTankGrip {
        #[serde(default)]
        width_mm: Option<f32>,
        #[serde(default)]
        count: Option<u8>,
    },
    /// Ergebnis-Karte für einen Reiter des Menübands (`model`, `orient`, `supports`).
    Card {
        tab: String,
        #[serde(default)]
        title: String,
        #[serde(default)]
        blocks: Vec<CardBlock>,
    },
}

fn yes() -> bool {
    true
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
    /// `[Bezeichnung, Wert]`, `[Bezeichnung, Wert, "bad" | "warn" | "ok"]` oder mit viertem Feld
    /// `"dot"` (Ampelpunkt vor der Zeile).
    #[serde(default)]
    pub rows: Vec<Vec<String>>,
    /// Block anfangs eingeklappt (z. B. Details)
    #[serde(default)]
    pub collapsed: bool,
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
    /// Modell-ID aus `export_model`: dieses Objekt ist das (gedrehte) Original
    #[serde(default)]
    replaces: Option<u32>,
    /// Markierungspunkte (Rolle `marker`), Plattform-Koordinaten
    #[serde(default)]
    points: Option<Vec<[f32; 3]>>,
}

/// Ein Objekt einer Szene des Assistenten (Netz in Plattform-Koordinaten).
#[derive(Clone)]
struct SceneObject {
    name: String,
    mesh: Mesh,
    color: Option<[f32; 3]>,
    role: LiveRole,
    replaces: Option<u32>,
    points: Option<Vec<Vector3<f32>>>,
}

/// Lage eines Modells (Position, Drehung in Bogenmaß, Skalierung), z. B. beim Export.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub position: Vector3<f32>,
    pub rotation: Vector3<f32>,
    pub scale: Vector3<f32>,
}

impl Placement {
    pub fn of(mesh: &Mesh) -> Self {
        Self { position: mesh.position(), rotation: mesh.rotation(), scale: mesh.scale() }
    }
}

/// Rolle eines Live-Objekts in der Szene des Assistenten.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LiveRole {
    /// das (gedrehte) Modell
    Model,
    /// Stützen + Raft zum Modell
    Supports,
    /// Hinweis-Markierung (z. B. Inseln ohne Halt): kein Objekt, nur Punkte in der Ansicht
    Marker,
    /// alles andere oder ohne Angabe
    Other,
}

impl LiveRole {
    fn parse(role: Option<&str>) -> Self {
        match role {
            Some("model") => LiveRole::Model,
            Some("supports") => LiveRole::Supports,
            Some("marker") => LiveRole::Marker,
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
    /// eigenes Modell des Nutzers, das der Assistent nur dreht/verschiebt (`replaces`)
    pub linked: bool,
}

/// Nachricht vom Listener an die UI. `from` ist die Kennung des sendenden Clients.
enum Message {
    Scene {
        title: Option<String>,
        platform: Option<Platform>,
        models: Vec<SceneObject>,
        rotation_deg: Option<[f32; 3]>,
        supports: Option<usize>,
        preview: bool,
        support_set: Option<supportgen::SupportSet>,
        from: String,
    },
    /// Protokolleintrag (Statuszeile eines Clients oder Ereignis des Live-Kanals)
    Status(String, LogLevel),
    /// Technisches Ereignis des Kanals (Verbunden/Getrennt, abgelehntes hello): nur Protokoll
    /// und Log, nicht im Chat (T20)
    Log(String, LogLevel),
    /// Hinweis für den Chat (und das Protokoll), z. B. ein fremder Client wollte schreiben
    Notice(String, LogLevel),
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
const BUSY_PREFIX: &str = "ORSA ist mit einer anderen Sitzung verbunden: ";

/// Kennungs-Präfix des eingebauten Chats: übernimmt beim `hello` automatisch.
pub const CHAT_CLIENT_PREFIX: &str = "orsa-chat";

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
    /// Lage beim letzten `export_model` je Modell (Grundlage für `replaces`)
    exports: HashMap<ModelId, Placement>,
    /// eigenes Modell, das die aktuelle Szene an Stelle einer Kopie dreht (`replaces`)
    linked: Option<ModelId>,
    /// vom Assistenten schon platzierte Modelle (folgen dann jeder Szene, auch ohne Stützen)
    placed: HashSet<ModelId>,
    /// offene Lage-Vorschau
    preview: Option<OrientPreview>,
    /// Drehung der zuletzt übernommenen Vorschau (Antwort auf ein spätes `apply_preview`)
    applied: Option<[f32; 3]>,
    /// ORSA: Entscheidung über die letzte Lage-Vorschau (`true` übernommen, `false` verworfen);
    /// `None`, sobald eine neue Vorschau offen ist (siehe [`Live::preview_state`])
    last_preview: Option<bool>,
    /// Chat-Eintrag des Vorschlags mit „Übernehmen“ (Antwort wird beim Auflösen gesetzt)
    preview_tip: Option<usize>,
    /// Markierungen der aktuellen Szene
    markers: Vec<MarkerGroup>,
    /// ORSA: am Original übernommene Stützen der Szene (Modell, `rev`) – fallen mit der Szene
    /// weg, solange der Nutzer sie nicht geändert hat
    adopted: Option<(ModelId, u64)>,
}

/// Lage-Vorschau des Assistenten: wie Modell `model` gezeichnet wird, solange sie offen ist.
#[derive(Clone, Debug)]
pub struct OrientPreview {
    pub model: ModelId,
    /// Vorschau-Lage eines eigenen Modells (Position, Drehung); `None`: Kopie des Assistenten,
    /// die schon so liegt
    placement: Option<(Vector3<f32>, Vector3<f32>)>,
    /// Zeichen-Transformation an Stelle der eigenen (nur eigene Modelle)
    pub transform: Option<Matrix4<f32>>,
    /// Bounds in der Vorschau-Lage
    pub bounds: Bounds3D,
    pub rotation_deg: Option<[f32; 3]>,
}

/// Markierungen eines Szenen-Objekts (Name als Hinweis beim Überfahren).
#[derive(Clone, Debug)]
pub struct MarkerGroup {
    pub name: String,
    pub points: Vec<Vector3<f32>>,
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

/// Port des Live-Kanals: `ORSA_LIVE_PORT`, sonst das frühere `MSLICER_LIVE_PORT` (so startet der
/// MCP-Server die App), sonst [`DEFAULT_PORT`].
pub fn port() -> u16 {
    ["ORSA_LIVE_PORT", "MSLICER_LIVE_PORT"]
        .iter()
        .find_map(|var| std::env::var(var).ok()?.parse().ok())
        .unwrap_or(DEFAULT_PORT)
}

impl Live {
    /// Startet den Listener-Thread. Fehler (z. B. Port belegt) werden geloggt und geliefert.
    pub fn start() -> Result<Self, LiveError> {
        let port = port();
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
            log: vec![entry(tr!("Waiting for the ORSA tools …"), LogLevel::Info)],
            models: Vec::new(),
            roles: Vec::new(),
            rotation_deg: None,
            supports: None,
            cards: Default::default(),
            memory: Default::default(),
            exports: HashMap::new(),
            linked: None,
            placed: HashSet::new(),
            preview: None,
            applied: None,
            last_preview: None,
            preview_tip: None,
            markers: Vec::new(),
            adopted: None,
        })
    }

    /// Offene Lage-Vorschau des Assistenten.
    pub fn preview(&self) -> Option<&OrientPreview> {
        self.preview.as_ref()
    }

    /// ORSA: Stand der Lage-Vorschau für die Werkzeuge (`list_models`): `pending` (offen),
    /// `applied`/`discarded` (zuletzt so entschieden) oder `none`.
    pub fn preview_state(&self) -> &'static str {
        preview_state(self.preview.is_some(), self.last_preview)
    }

    /// Markierungen der aktuellen Szene (z. B. Inseln ohne Halt).
    pub fn markers(&self) -> &[MarkerGroup] {
        &self.markers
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
        let shown = self.models.iter().chain(&self.linked).any(|id| app.project.models.iter().any(|m| m.id == *id));
        self.cards.get(tab).filter(|c| shown && !c.blocks.is_empty())
    }

    /// Verwirft die Karte eines Reiters, etwa wenn ⌘Z den Stand ändert, auf den sie sich bezog.
    /// Dann zeigt ORSA wieder die eigene Karte zum aktuellen Stand.
    pub fn forget_card(&mut self, tab: &str) {
        self.cards.remove(tab);
    }

    /// Angaben des Assistenten zu einem Live-Objekt (`None` für eigene Modelle des Nutzers).
    pub fn model_info(&self, id: ModelId) -> Option<LiveModelInfo> {
        if self.linked == Some(id) {
            // offene Vorschau: das Original ist (noch) nicht gedreht
            let previewing = self.preview.as_ref().is_some_and(|p| p.model == id);
            return Some(LiveModelInfo {
                role: LiveRole::Model,
                rotation_deg: if previewing { None } else { self.rotation_deg },
                supports: self.supports,
                owner: None,
                linked: true,
            });
        }
        let i = self.models.iter().position(|m| *m == id)?;
        let role = self.roles.get(i).copied().unwrap_or(LiveRole::Other);
        let owner = match role {
            LiveRole::Supports => self
                .models
                .iter()
                .zip(&self.roles)
                .find(|(_, r)| **r == LiveRole::Model)
                .map(|(m, _)| *m)
                .or(self.linked),
            _ => None,
        };
        Some(LiveModelInfo {
            role,
            rotation_deg: self.rotation_deg,
            supports: self.supports,
            owner,
            linked: false,
        })
    }

    /// Lage von Modell `id` beim Export an den Assistenten merken (`export_model`).
    pub fn remember_export(&mut self, id: ModelId, placement: Placement) {
        self.exports.insert(id, placement);
        self.placed.remove(&id);
    }

    /// Lage von Modell `id` beim letzten `export_model` (Bezug der Drehung des Assistenten).
    pub fn export_placement(&self, id: ModelId) -> Option<Placement> {
        self.exports.get(&id).copied()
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
    let mut conn = Conn::new(id);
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
        let _ = tx.send(Message::Log(format!("{} {name}", tr!("Disconnected:")), LogLevel::Info));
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
    /// Hinweis im Chat schon gezeigt (ein fremder Client wollte schreiben; einmal je Verbindung)
    notified: bool,
}

impl Conn {
    fn new(id: u64) -> Self {
        Self { id, announced: false, rejected: false, notified: false }
    }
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
        let _ = tx.send(Message::Log(format!("{} {name}", tr!("Connected:")), LogLevel::Ok));
    }
    let cmd = cmd?;
    // ORSA: Datei öffnen (zweiter Start) braucht weder Schreibrecht noch den Assistenten
    // Kein `stat` hier: in geschützten Ordnern hinge es unter macOS am Freigabedialog (und die
    // übergebende Instanz bis zu ihrer Zeitüberschreitung); fehlt die Datei, meldet das Laden.
    if let Command::OpenFile { path } = cmd {
        anyhow::ensure!(path.is_absolute(), "{} is not an absolute path", path.display());
        super::open_files::push(path);
        return Ok(None);
    }
    // Schreibsperre: nur der Besitzer darf die Szene ändern
    let check = {
        let mut c = lock(clients);
        match &cmd {
            Command::Hello { client, .. } => Some(c.hello(conn.id, client)),
            // lesende Anfragen darf jeder Client stellen
            Command::Status { .. }
            | Command::ListModels
            | Command::ExportModel { .. }
            | Command::Supports { .. }
            | Command::ListResins
            | Command::ListPrinters
            | Command::VisibleFaces { .. } => None,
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
            let _ = tx.send(Message::Log(
                format!("{} {from} – {} {owner}", tr!("Rejected:"), tr!("ORSA is connected to")),
                LogLevel::Warn,
            ));
        }
        // T20: im Chat nur, wenn ein fremder Client wirklich schreiben wollte (nicht beim hello)
        if !matches!(cmd, Command::Hello { .. }) && !conn.notified {
            conn.notified = true;
            let text = tr!("{client} tried to change the scene – rejected, ORSA is working with {owner}")
                .replace("{client}", &from)
                .replace("{owner}", &owner);
            let _ = tx.send(Message::Notice(text, LogLevel::Warn));
        }
        anyhow::bail!("{BUSY_PREFIX}{owner}");
    }
    if let Command::Hello { .. } = cmd {
        return Ok(None);
    }
    anyhow::ensure!(
        assistant_enabled(),
        "assistant is switched off in ORSA (Tools > Assistant)"
    );
    let query = match cmd {
        Command::ListModels => Some(Query::ListModels),
        Command::ExportModel { ref name, id } => Some(Query::ExportModel { name: name.clone(), id }),
        Command::Supports { id, ref name } => Some(Query::Supports { id, name: name.clone() }),
        Command::ListResins => Some(Query::ListResins),
        Command::SelectResin { ref name } => Some(Query::SelectResin { name: name.clone() }),
        Command::SaveResin { ref resin, ref id, overwrite } => Some(Query::SaveResin {
            resin: resin.clone(),
            id: id.clone(),
            overwrite,
        }),
        Command::ListPrinters => Some(Query::ListPrinters),
        Command::SelectPrinter { ref name } => Some(Query::SelectPrinter { name: name.clone() }),
        Command::PickVisibleFaces { ref question, ref name } => Some(Query::PickVisibleFaces {
            question: question.clone(),
            name: name.clone(),
        }),
        Command::VisibleFaces { ref name } => Some(Query::VisibleFaces { name: name.clone() }),
        Command::ApplyPreview => Some(Query::ApplyPreview),
        Command::DiscardPreview => Some(Query::DiscardPreview),
        Command::SetHoles { id, ref holes, regenerate_supports, ref effects } => Some(Query::SetHoles {
            id,
            holes: holes.clone(),
            regenerate_supports,
            effects: effects.clone(),
        }),
        Command::HolePreview { id, ref holes, ref effects, regenerate_supports } => Some(Query::HolePreview {
            id,
            holes: holes.clone(),
            effects: effects.clone(),
            regenerate_supports,
        }),
        Command::ApplyHolePreview { id } => Some(Query::ApplyHolePreview { id }),
        Command::DiscardHolePreview { id } => Some(Query::DiscardHolePreview { id }),
        Command::TankCleaning { tab } => Some(Query::OpenTankCleaning { tab }),
        Command::InsertTankGrip { width_mm, count } => Some(Query::InsertTankGrip(live_query::GripArgs { width_mm, count })),
        _ => None,
    };
    // Klick-Protokoll (P1): Entscheidungen über die Vorschau per Werkzeug mit Herkunft
    match query {
        Some(Query::ApplyPreview) => info!("Apply orientation preview via {}", Origin::Tool(from.clone())),
        Some(Query::DiscardPreview) => info!("Discard orientation preview via {}", Origin::Tool(from.clone())),
        _ => {}
    }
    if let Some(query) = query {
        return ask_ui(tx, query).map(Some);
    }
    let msg = match cmd {
        Command::Hello { .. }
        | Command::ListModels
        | Command::ExportModel { .. }
        | Command::Supports { .. }
        | Command::ListResins
        | Command::SelectResin { .. }
        | Command::SaveResin { .. }
        | Command::ListPrinters
        | Command::SelectPrinter { .. }
        | Command::PickVisibleFaces { .. }
        | Command::VisibleFaces { .. }
        | Command::ApplyPreview
        | Command::DiscardPreview
        | Command::SetHoles { .. }
        | Command::HolePreview { .. }
        | Command::ApplyHolePreview { .. }
        | Command::DiscardHolePreview { .. }
        | Command::TankCleaning { .. }
        | Command::InsertTankGrip { .. }
        | Command::OpenFile { .. } => unreachable!("answered above"),
        Command::Scene {
            title,
            platform,
            models,
            rotation_deg,
            supports,
            preview,
            support_set,
        } => {
            let support_set = support_set.and_then(parse_support_set);
            // Meshes im Listener-Thread laden, damit die UI nicht stockt
            let mut loaded = Vec::new();
            for m in models {
                let file = File::open(&m.path)
                    .with_context(|| format!("open {}", m.path.display()))?;
                let des = ReaderDeserializer::new(BufReader::new(file));
                let mesh = load_mesh(des, Format::Stl, &Progress::new())?;
                loaded.push(SceneObject {
                    name: m.name,
                    mesh: Mesh::new_boxed(mesh.verts, mesh.faces),
                    color: m.color,
                    role: LiveRole::parse(m.role.as_deref()),
                    replaces: m.replaces,
                    points: m.points.map(|p| p.into_iter().map(Vector3::from).collect()),
                });
            }
            Message::Scene {
                title,
                platform,
                models: loaded,
                rotation_deg,
                supports,
                preview,
                support_set,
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
        .map_err(|_| anyhow::anyhow!("ORSA did not answer in time (window minimised or busy?)"))?
        .map_err(anyhow::Error::msg)?;
    Ok(live_query::finish(reply)?.to_string())
}

/// Szene des Assistenten, wie sie zuletzt geschickt wurde (Meshes teilen sich die Daten).
#[derive(Clone)]
struct SceneData {
    title: Option<String>,
    platform: Option<Platform>,
    models: Vec<SceneObject>,
    rotation_deg: Option<[f32; 3]>,
    supports: Option<usize>,
    /// nur Vorschau einer Lage (bis „Übernehmen“)
    preview: bool,
    /// Stützen als Daten (am Original übernommen)
    support_set: Option<supportgen::SupportSet>,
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
            Message::Log(text, level) => {
                info!("Live channel: {text}");
                app.live.as_mut().unwrap().push_log_level(text, level);
            }
            Message::Notice(text, level) => {
                info!("Live channel: {text}");
                app.assistant_chat.push_system(text.clone());
                app.live.as_mut().unwrap().push_log_level(text, level);
            }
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
                    let resolves_preview = actions.iter().flatten().any(|a| matches!(a, TipAction::ApplyPreview | TipAction::DiscardPreview));
                    app.assistant_chat.push_tip(&tab, &title, &kind, &text, options, actions);
                    if resolves_preview {
                        let index = app.assistant_chat.entries().len().saturating_sub(1);
                        app.live.as_mut().unwrap().preview_tip = Some(index);
                    }
                    // eine Rückfrage braucht eine Antwort: eingeklappte Leiste aufklappen
                    app.config.ui.assistant_collapsed = false;
                }
            }
            Message::Query(query, reply) => live_query::answer_to(app, query, reply),
            Message::Card(tab, card) => {
                if !card.blocks.is_empty() {
                    app.assistant_chat.push_card(&tab, &card.title);
                }
                app.live.as_mut().unwrap().cards.insert(tab, card);
            }
            Message::Clear { from } => {
                remember_current(app.live.as_mut().unwrap());
                app.live.as_mut().unwrap().last_preview = None;
                app.live.as_mut().unwrap().cards.clear();
                let mark = app.history.state();
                tracked(app, &[], |app| remove_live_models(app, false));
                let text = format!("{} {from}", tr!("Scene cleared by"));
                let step = step_since(app, mark);
                app.assistant_chat.push_system_step(match is_chat(&from) {
                    true => tr!("Scene cleared").to_owned(),
                    false => text.clone(),
                }, step);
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
                preview,
                support_set,
                from,
            } => {
                let count = models.iter().filter(|o| o.role != LiveRole::Marker).count();
                let scene = SceneData { title, platform, models, rotation_deg, supports, preview, support_set };
                remember_current(app.live.as_mut().unwrap());
                let ids = replaced_ids(&scene);
                let mark = app.history.state();
                tracked(app, &ids, |app| apply_scene(app, scene));
                let text = match preview {
                    true => format!("{} {from}", tr!("Placement preview by")),
                    false => format!("{} {from} ({})", tr!("Scene updated by"), crate::i18n::count(count, tr!("object"), tr!("objects"))),
                };
                let step = step_since(app, mark);
                app.assistant_chat.push_system_step(match (is_chat(&from), preview) {
                    (true, true) => tr!("Placement preview – apply or discard").to_owned(),
                    (true, false) => format!("{} ({})", tr!("Scene updated"), crate::i18n::count(count, tr!("object"), tr!("objects"))),
                    (false, _) => text.clone(),
                }, step);
                app.live.as_mut().unwrap().push_log(text);
            }
        }
    }
}

/// Verlaufsschritt, den eine Änderung seit Stand `mark` ([`History::state`]) angelegt bzw.
/// erweitert hat – für die Systemzeile dazu, die nach ⌘Z als zurückgenommen erscheint (U5).
///
/// [`History::state`]: crate::core::history::History::state
fn step_since(app: &App, mark: u64) -> Option<u64> {
    (app.history.state() != mark).then(|| app.history.last_step()).flatten()
}

/// Kennung des eingebauten Chats („mslicer-chat…“)?
fn is_chat(client: &str) -> bool {
    client.starts_with(CHAT_CLIENT_PREFIX)
}

/// Statuszeile, die vom eigenen Chat-Prozess stammt bzw. nur ihn betrifft: „mslicer-chat: …“
/// (als Nicht-Besitzer) oder ungekennzeichnet, solange der Chat Besitzer ist. (Verbunden,
/// Getrennt und Ablehnungen kommen als [`Message::Log`] bzw. [`Message::Notice`].)
fn from_own_chat(clients: &Mutex<Clients>, text: &str) -> bool {
    if is_chat(text) {
        return true;
    }
    let c = lock(clients);
    // Statuszeilen anderer Clients tragen „<Kennung>: “ vorn
    let foreign = c.conns.iter().any(|(_, n)| text.starts_with(&format!("{n}: ")));
    !foreign && c.owner_name().is_some_and(|o| is_chat(&o))
}

/// Merkt die aktuelle Szene samt Karten als vorige (vor einer neuen Szene oder dem Leeren).
/// Eine noch offene Lage-Vorschau wird nicht gemerkt („Verwerfen“ bzw. „Vorige Szene“ führen
/// zur Szene davor).
fn remember_current(live: &mut Live) {
    if let Some(current) = live.memory.current.take()
        && !(current.preview && live.preview.is_some())
    {
        live.memory.previous = Some((Some(current), live.cards.clone()));
    }
}

/// „Vorige Szene“: stellt die Szene vor der letzten Änderung des Assistenten samt ihren Karten
/// wieder her (ein Schritt); die ersetzte Szene wird zur vorigen, ein zweiter Aufruf geht also
/// wieder vor. Drehte die ersetzte Szene ein eigenes Modell (`replaces`) und die wiederhergestellte
/// nicht, kehrt es in seine Lage beim Export zurück.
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
    let was_linked = live.linked;
    let ids: Vec<ModelId> = was_linked.into_iter().chain(scene.as_ref().map(replaced_ids).unwrap_or_default()).collect();
    let mark = app.history.state();
    tracked(app, &ids, |app| {
        match scene {
            Some(scene) => apply_scene(app, scene),
            None => remove_live_models(app, false),
        }
        if let Some(id) = was_linked
            && app.live.as_ref().unwrap().linked != Some(id)
        {
            restore_export_placement(app, id);
        }
    });
    let text = tr!("Previous scene restored");
    app.assistant_chat.push_system_step(text, step_since(app, mark));
    app.live.as_mut().unwrap().push_log(text);
}

/// Setzt ein eigenes Modell auf seine Lage beim Export zurück (Verlaufseintrag über [`tracked`]).
fn restore_export_placement(app: &mut App, id: ModelId) {
    let live = app.live.as_mut().unwrap();
    let Some(base) = live.exports.get(&id).copied() else {
        return;
    };
    live.placed.remove(&id);
    let platform = app.project.slice_config.platform_size;
    let Some(model) = app.project.models.iter_mut().find(|m| m.id == id) else {
        return;
    };
    let old = (model.mesh.position(), model.mesh.rotation());
    if old == (base.position, base.rotation) {
        return;
    }
    model.set_rotation(&platform, base.rotation);
    model.set_position(&platform, base.position);
}

/// Originale, die eine Szene ersetzt (`replaces`).
fn replaced_ids(scene: &SceneData) -> Vec<ModelId> {
    scene.models.iter().filter_map(|o| o.replaces.map(ModelId::from_raw)).collect()
}

/// ORSA: Änderungen des Assistenten an eigenen Modellen (Lage, übernommene Stützen) während `f`
/// werden EIN Verlaufsschritt je Modell – bzw. gehen im offenen Schritt „Übernehmen“ auf (siehe
/// `History::track_state`). Beobachtet werden `ids`, das verknüpfte Modell und das mit
/// übernommenen Stützen; Auswahl, Farben und Live-Objekte erzeugen keinen Schritt.
fn tracked<R>(app: &mut App, ids: &[ModelId], f: impl FnOnce(&mut App) -> R) -> R {
    let live = app.live.as_ref();
    let mut watch: Vec<ModelId> = Vec::new();
    let extra = [live.and_then(|l| l.adopted.map(|(id, _)| id)), live.and_then(|l| l.linked)];
    for id in ids.iter().copied().chain(extra.into_iter().flatten()) {
        if !watch.contains(&id) {
            watch.push(id);
        }
    }
    let before: Vec<(ModelId, ModelState)> = (watch.into_iter())
        .filter_map(|id| Some((id, ModelState::of(app.project.models.iter().find(|m| m.id == id)?))))
        .collect();
    let out = f(app);
    for (id, state) in before {
        let Some(after) = app.project.models.iter().find(|m| m.id == id).map(ModelState::of) else { continue };
        if after != state {
            let kind = AssistantChange::between(&state, &after);
            app.history.track_state(id, StateChange::Assistant(kind), state, false);
        }
    }
    out
}

/// Ergebnis von [`place_linked`].
#[derive(Debug, PartialEq)]
struct Linked {
    /// Verschiebung der übrigen Szenen-Objekte (Stützen, Marker) zur Lage des Modells
    shift: Vector3<f32>,
    /// Lage vorher, falls geändert (für den Verlauf)
    before: Option<(Vector3<f32>, Vector3<f32>)>,
    /// Drehung geändert (dann „Alles anzeigen“)
    rotated: bool,
}

/// Dreht und verschiebt ein eigenes Modell so, wie der Assistent es in seiner Szene zeigt
/// (`sent`: Netz der Szene in Plattform-Koordinaten, `rotation_deg`: Drehung relativ zur Lage beim
/// Export `base`, R = Rz·Ry·Rx). Die XY-Mitte des Modells bleibt, wo sie ist; die Höhe kommt aus
/// der Szene (Anhebung durch Stützen). Ohne Stützen und ohne neue Drehung bleibt ein noch nicht
/// platziertes Modell unverändert (nur geladen). `None`, wenn das nicht passt (anderes Netz,
/// Skalierung seit dem Export geändert, ungleichmäßige Skalierung mit Drehung) – dann zeigt die
/// App wie bisher eine Kopie.
fn place_linked(
    model: &mut Model,
    base: Placement,
    sent: &Mesh,
    rotation_deg: Option<[f32; 3]>,
    has_supports: bool,
    placed: bool,
    platform: &Vector3<Milimeters>,
) -> Option<Linked> {
    if model.mesh.face_count() != sent.face_count() {
        return None;
    }
    let scale = model.mesh.scale();
    if (scale - base.scale).abs().max() > 1e-5 {
        return None;
    }
    let r = rotation_deg.unwrap_or_default().map(f32::to_radians);
    let turn = Rotation3::from_euler_angles(r[0], r[1], r[2]);
    let uniform = (scale.x - scale.y).abs() <= 1e-6 * scale.x.abs() && (scale.x - scale.z).abs() <= 1e-6 * scale.x.abs();
    if turn.angle() > 1e-6 && !uniform {
        return None;
    }
    let r0 = base.rotation;
    let (rx, ry, rz) = (turn * Rotation3::from_euler_angles(r0.x, r0.y, r0.z)).euler_angles();
    let rotation = Vector3::new(rx, ry, rz);
    let old = (model.mesh.position(), model.mesh.rotation());
    let current = Rotation3::from_euler_angles(old.1.x, old.1.y, old.1.z);
    let rotated = current.angle_to(&Rotation3::from_euler_angles(rx, ry, rz)) > 1e-4;
    let target = Bounds3D::from_mesh(sent);

    if rotated || has_supports || placed {
        let center = model.bounds.center();
        model.set_rotation(platform, rotation);
        let b = model.bounds.clone();
        let delta = Vector3::new(center.x - b.center().x, center.y - b.center().y, target.min.z - b.min.z);
        model.set_position(platform, model.mesh.position() + delta);
        // Probe: gleiche Maße wie das Netz des Assistenten, sonst passt die Drehung nicht
        let (have, want) = (model.bounds.size(), target.size());
        if (have - want).abs().max() > 0.05 + 0.005 * want.max() {
            model.set_rotation(platform, old.1);
            model.set_position(platform, old.0);
            return None;
        }
    }
    let b = &model.bounds;
    let shift = Vector3::new(
        b.center().x - target.center().x,
        b.center().y - target.center().y,
        b.min.z - target.min.z,
    );
    let now = (model.mesh.position(), model.mesh.rotation());
    let moved = (now.0 - old.0).abs().max() > 1e-5 || (now.1 - old.1).abs().max() > 1e-6;
    Some(Linked { shift, before: moved.then_some(old), rotated })
}

/// Ersetzt die Live-Modelle durch `scene` und merkt sie als aktuelle Szene. Ein Objekt mit
/// `replaces` (Modell-ID aus `export_model`) wird nicht als Kopie angelegt: Das Original wird
/// gedreht/verschoben ([`place_linked`]), die übrigen Objekte folgen ihm.
fn apply_scene(app: &mut App, scene: SceneData) {
    app.live.as_mut().unwrap().memory.current = Some(scene.clone());
    let SceneData { title, platform, models, rotation_deg, supports, preview, support_set } = scene;
    if let Some(p) = platform {
        let cfg = &mut app.project.slice_config;
        cfg.platform_resolution = Vector2::new(p.resolution_px[0], p.resolution_px[1]);
        cfg.platform_size = Vector3::from(p.size_mm).map(Milimeters::new);
    }
    // Kennung des bisherigen Live-Modells (Name, Flächen, Bounds), um bei bloßem
    // Stützen-Update die Kamera nicht zu verstellen
    let before = live_model_key(app);
    // Hülle einer offenen Lage-Vorschau: Lagewechsel (auch zurück zur Lage des Originals) passt
    // die Kamera an die neue Vorschau-Lage an
    let before_preview = app.live.as_ref().unwrap().preview.as_ref().map(|p| bounds_key(&p.bounds));
    // Vorschau: das Original bleibt unverändert – auch seine (übernommenen) Stützen
    remove_live_models(app, preview);
    let platform_size = app.project.slice_config.platform_size;

    // eigenes Modell an Stelle einer Kopie?
    let has_supports = models.iter().any(|o| o.role == LiveRole::Supports);
    let mut linked: Option<(ModelId, Linked)> = None;
    let mut orient_preview: Option<OrientPreview> = None;
    for obj in models.iter().filter(|o| o.role == LiveRole::Model) {
        let Some(id) = obj.replaces.map(ModelId::from_raw) else { continue };
        let live = app.live.as_ref().unwrap();
        let (Some(base), placed) = (live.exports.get(&id).copied(), live.placed.contains(&id)) else {
            continue;
        };
        let Some(model) = app.project.models.iter_mut().find(|m| m.id == id) else { continue };
        if preview {
            // Vorschau: Lage an einer Kopie bestimmen (auf der Platte), das Original bleibt
            let mut ghost = Model::from_mesh(model.mesh.clone());
            if let Some(result) = place_linked(&mut ghost, base, &obj.mesh, rotation_deg, false, true, &platform_size) {
                orient_preview = Some(OrientPreview {
                    model: id,
                    placement: Some((ghost.mesh.position(), ghost.mesh.rotation())),
                    transform: Some(*ghost.mesh.transformation_matrix()),
                    bounds: ghost.bounds.clone(),
                    rotation_deg,
                });
                linked = Some((id, result));
                break;
            }
            continue;
        }
        // Verlaufseintrag: `tracked` um `apply_scene`
        if let Some(result) = place_linked(model, base, &obj.mesh, rotation_deg, has_supports, placed, &platform_size) {
            if result.before.is_some() {
                app.live.as_mut().unwrap().placed.insert(id);
            }
            linked = Some((id, result));
            break;
        }
    }

    // ORSA: Stützen als Daten am Original statt als eigenes Netz (gleiche Geometrie)
    let adopted = match (&linked, support_set) {
        (Some((id, _)), Some(set)) if !preview => adopt_supports(app, *id, set),
        _ => false,
    };

    let mut ids = Vec::new();
    let mut roles = Vec::new();
    let mut markers = Vec::new();
    for obj in models {
        let SceneObject { name, mut mesh, color, role, points, .. } = obj;
        if adopted && role == LiveRole::Supports {
            continue;
        }
        let shift = match &linked {
            Some(_) if role == LiveRole::Model => continue, // das Original steht schon da
            Some((_, l)) => l.shift,
            None => Vector3::zeros(),
        };
        if role == LiveRole::Marker {
            // Hinweis, kein Objekt: nur die Punkte merken
            let points = points.unwrap_or_else(|| marker_points(&mesh));
            markers.push(MarkerGroup { name, points: points.into_iter().map(|p| p + shift).collect() });
            continue;
        }
        if shift != Vector3::zeros() {
            mesh.set_position(mesh.position() + shift);
        }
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
    // Modell gleich auswählen: das eigene (verknüpfte), sonst das mit Rolle „model“, sonst das erste
    let pick = roles.iter().position(|r| *r == LiveRole::Model).unwrap_or(0);
    if let Some(id) = linked.as_ref().map(|(id, _)| *id).or_else(|| ids.get(pick).copied()) {
        app.state.selected.clear();
        app.state.selected.model_clicked(id, false);
    }
    // Vorschau ohne eigenes Original: die Kopie des Assistenten ist die Vorschau
    if preview && orient_preview.is_none()
        && let Some(i) = roles.iter().position(|r| *r == LiveRole::Model)
        && let Some(model) = app.project.models.iter().find(|m| m.id == ids[i])
    {
        orient_preview = Some(OrientPreview {
            model: model.id,
            placement: None,
            transform: None,
            bounds: model.bounds.clone(),
            rotation_deg,
        });
    }
    let live = app.live.as_mut().unwrap();
    live.models = ids;
    live.roles = roles;
    live.markers = markers;
    live.preview = orient_preview;
    if live.preview.is_some() {
        live.last_preview = None; // neue Vorschau: noch nicht entschieden
    }
    live.linked = linked.as_ref().map(|(id, _)| *id);
    let preview_changed = live.preview.as_ref().map(|p| bounds_key(&p.bounds)) != before_preview;
    let view_all = preview_changed
        || match &linked {
            Some((_, l)) => l.rotated,
            None => live_model_key(app).is_some_and(|key| before.as_ref() != Some(&key)),
        };
    if view_all {
        app.state.pending_view_all = true;
    }
    let live = app.live.as_mut().unwrap();
    live.rotation_deg = rotation_deg;
    // übernommene Stützen zählen beim Modell selbst (sonst doppelt)
    live.supports = if adopted { None } else { supports };
    if title.is_some() {
        live.title = title;
    }
}

/// Kennung des Live-Modells (Rolle `Model`, sonst das erste Live-Objekt): Name, Flächenzahl und
/// Bounds auf 0,01 mm gerundet. Ändert sie sich, ist es ein anderes Modell (oder anders gedreht).
fn live_model_key(app: &App) -> Option<(String, usize, [i64; 6])> {
    let live = app.live.as_ref()?;
    let pick = live.roles.iter().position(|r| *r == LiveRole::Model).unwrap_or(0);
    let id = live.linked.or_else(|| live.models.get(pick).copied())?;
    let model = app.project.models.iter().find(|m| m.id == id)?;
    Some((model.name.clone(), model.mesh.face_count(), bounds_key(&model.bounds)))
}

/// Hülle auf 0,01 mm gerundet (zum Vergleich, ob sich Lage oder Größe geändert haben).
pub(crate) fn bounds_key(b: &Bounds3D) -> [i64; 6] {
    let q = |x: f32| (x * 100.0).round() as i64;
    [q(b.min.x), q(b.min.y), q(b.min.z), q(b.max.x), q(b.max.y), q(b.max.z)]
}

/// Entfernt die Live-Objekte des Assistenten; ein verknüpftes eigenes Modell bleibt (in seiner
/// Lage – zurück mit ⌘Z bzw. „Vorige Szene“). `keep_adopted`: übernommene Stützen bleiben am
/// Original (neue Szene ist nur eine Lage-Vorschau).
fn remove_live_models(app: &mut App, keep_adopted: bool) {
    let live = app.live.as_mut().unwrap();
    let ids = std::mem::take(&mut live.models);
    live.roles.clear();
    live.linked = None;
    live.rotation_deg = None;
    live.supports = None;
    live.markers.clear();
    live.preview = None;
    let adopted = if keep_adopted { None } else { live.adopted.take() };
    app.project.models.retain(|m| !ids.contains(&m.id));
    // übernommene Stützen gehören zur Szene, solange der Nutzer sie nicht geändert hat
    if let Some((id, rev)) = adopted
        && let Some(model) = app.project.model(id)
        && model.supports.stored().is_some_and(|(_, set)| set.rev == rev)
    {
        model.supports.clear();
    }
}

/// `support_set` einer Szene lesen; andere Geometrie-Version oder unlesbar: `None` (dann zeigt
/// ORSA wie bisher das Stützen-Netz).
fn parse_support_set(v: serde_json::Value) -> Option<supportgen::SupportSet> {
    if v.get("geometry").and_then(|g| g.as_u64()) != Some(supportgen::GEOMETRY_VERSION as u64) {
        warn!("Live scene: support geometry version differs – showing the support mesh instead");
        return None;
    }
    serde_json::from_value(v.get("set")?.clone()).ok()
}

/// Übernimmt die Stützen des Assistenten als `SupportSet` am Original `id` (das schon in der
/// Lage der Szene steht). Der Analyse-Rahmen der Engine ist die Hülle des gedrehten Modells
/// (XY-Mitte, Unterkante) – in ORSA dieselbe Hülle in Weltlage, Drehung 0.
///
/// Schickt der Assistent genau die Stützen zurück, die das Modell schon hat (z. B. eben über
/// `supports` aus dem Menüband geholt), bleibt der Stand unverändert und gehört weiter dem
/// Nutzer (kein `adopted`: eine spätere Szene ohne Stützen entfernt sie nicht).
fn adopt_supports(app: &mut App, id: ModelId, set: supportgen::SupportSet) -> bool {
    let Some(model) = app.project.model(id) else { return false };
    // ORSA: Werkzeugteile (Griff, Kalibrier-Testkörper) bekommen keine Stützen
    if model.is_tool_part() {
        tracing::info!("Supports for tool part \"{}\" ignored", model.name);
        return true;
    }
    if let Some(rev) = adopt_into(model, set) {
        app.live.as_mut().unwrap().adopted = Some((id, rev));
    }
    true
}

/// Setzt `set` (Rahmen von `export_model`) als Stützen an `model`; `None`, wenn es genau die
/// vorhandenen sind (unverändert), sonst `rev` des neuen Stands.
fn adopt_into(model: &mut Model, mut set: supportgen::SupportSet) -> Option<u64> {
    let b = &model.bounds;
    let corner = Vector3::new((b.min.x + b.max.x) * 0.5, (b.min.y + b.max.y) * 0.5, b.min.z);
    if let (Some(cur), Some((frame, dz))) = (model.supports.active(), model.supports.active_frame())
        && same_supports(&live_query::in_export_frame(cur, &frame, dz, model.mesh.position(), corner), &set)
    {
        return None;
    }
    let frame = crate::core::project::supports::Frame {
        rotation: model.mesh.rotation().into(),
        scale: model.mesh.scale().into(),
        anchor: (corner - model.mesh.position()).into(),
    };
    set.rotation_deg = [0.0; 3];
    let rev = set.rev;
    model.supports.replace(set, frame, crate::core::project::supports::Origin::Assistant, &model.mesh);
    model.supports.report = None;
    Some(rev)
}

/// Gleiche Stützen (Rotation und `rev` zählen nicht: die Engine führt ihre eigene Drehung).
fn same_supports(a: &supportgen::SupportSet, b: &supportgen::SupportSet) -> bool {
    a.supports == b.supports && a.braces == b.braces && a.raft == b.raft && a.next_id == b.next_id
}

/// Offene Lage-Vorschau für Modell `id` (zum Zeichnen und für „Alles anzeigen“).
pub fn preview_of(app: &App, id: ModelId) -> Option<&OrientPreview> {
    app.live.as_ref()?.preview.as_ref().filter(|p| p.model == id)
}

/// „Übernehmen“: dreht das Original in die Vorschau-Lage (Verlaufseintrag, ⌘Z) bzw. behält die
/// Kopie des Assistenten. Ohne offene Vorschau: `already`, falls eben übernommen, sonst Fehler.
pub fn apply_preview(app: &mut App) -> Result<serde_json::Value, String> {
    let live = app.live.as_mut().ok_or_else(|| tr!("Live link is not running").to_owned())?;
    let Some(preview) = live.preview.take() else {
        return match live.applied {
            Some(r) => Ok(serde_json::json!({"applied": true, "already": true, "rotation_deg": r})),
            None => Err(tr!("No placement preview open").to_owned()),
        };
    };
    let platform = app.project.slice_config.platform_size;
    let mut name = String::new();
    let mark = app.history.state();
    if let Some(model) = app.project.models.iter_mut().find(|m| m.id == preview.model) {
        name = model.name.clone();
        if let Some((position, rotation)) = preview.placement {
            apply_placement(model, &mut app.history, (position, rotation), &platform);
            live.placed.insert(preview.model);
        }
    } else if preview.placement.is_some() {
        return Err(tr!("The model is no longer in the scene").to_owned());
    }
    if let Some(current) = live.memory.current.as_mut() {
        current.preview = false;
    }
    let rotation = preview.rotation_deg.unwrap_or_default();
    live.applied = Some(rotation);
    live.last_preview = Some(true);
    // Karte „Lagevorschläge“: die übernommene Lage ist jetzt aktiv (sonst stünde bis zum
    // nächsten Senden des Assistenten weiter „Vorschau“ daran)
    if let Some(card) = live.cards.get_mut("orient") {
        for block in card.blocks.iter_mut().filter(|b| b.active) {
            block.tag = tr!("current").to_owned();
        }
    }
    let tip = live.preview_tip.take();
    let text = tr!("Placement applied");
    live.push_log_level(text, LogLevel::Ok);
    resolve_tip(app, tip, tr!("Apply"));
    // auch übernommen per Werkzeug bzw. Antwort im Chat: spätere „Übernehmen“-Fragen gelten als erledigt
    app.assistant_chat.set_preview_outcome(Some(true));
    app.assistant_chat.push_system_step(text, step_since(app, mark));
    Ok(serde_json::json!({"applied": true, "rotation_deg": rotation, "model": name}))
}

/// Dreht das Original in die übernommene Lage: EIN Verlaufsschritt mit Lage und Stützen vorher.
/// Die Stützen, die der Assistent danach für die neue Lage schickt, gehen im selben Schritt auf
/// (ein ⌘Z stellt Lage und Stützen von vor dem Übernehmen her).
fn apply_placement(
    model: &mut Model,
    history: &mut crate::core::history::History,
    (position, rotation): (Vector3<f32>, Vector3<f32>),
    platform: &Vector3<Milimeters>,
) {
    let before = ModelState::of(model);
    model.set_rotation(platform, rotation);
    model.set_position(platform, position);
    history.track_state(model.id, StateChange::ApplyPlacement, before, true);
}

/// „Verwerfen“: Vorschau schließen und die Szene davor wiederherstellen (Original unverändert).
pub fn discard_preview(app: &mut App) -> Result<serde_json::Value, String> {
    let live = app.live.as_mut().ok_or_else(|| tr!("Live link is not running").to_owned())?;
    if live.preview.take().is_none() {
        return Err(tr!("No placement preview open").to_owned());
    }
    live.memory.current = None;
    let tip = live.preview_tip.take();
    let mark = app.history.state();
    match live.memory.previous.take() {
        Some((scene, cards)) => {
            live.cards = cards;
            let ids = scene.as_ref().map(replaced_ids).unwrap_or_default();
            tracked(app, &ids, |app| match scene {
                Some(scene) => apply_scene(app, scene),
                None => remove_live_models(app, false),
            });
        }
        None => tracked(app, &[], |app| remove_live_models(app, false)),
    }
    app.state.pending_view_all = true;
    let text = tr!("Placement preview discarded");
    let live = app.live.as_mut().unwrap();
    live.push_log(text);
    live.last_preview = Some(false);
    resolve_tip(app, tip, tr!("Discard"));
    app.assistant_chat.set_preview_outcome(Some(false));
    app.assistant_chat.push_system_step(text, step_since(app, mark));
    Ok(serde_json::json!({"discarded": true}))
}

/// ORSA: Stand der Lage-Vorschau aus „offen“ und letzter Entscheidung ([`Live::preview_state`]).
pub(crate) fn preview_state(open: bool, last: Option<bool>) -> &'static str {
    match (open, last) {
        (true, _) => "pending",
        (false, Some(true)) => "applied",
        (false, Some(false)) => "discarded",
        (false, None) => "none",
    }
}

/// Antwort am Vorschlag `index` setzen, falls er noch offen ist (Klick in der Leiste statt im Chat).
fn resolve_tip(app: &mut App, index: Option<usize>, answer: &str) {
    use crate::system::assistant_chat::ChatEntry;
    if let Some(i) = index
        && let Some(ChatEntry::Tip { answer: None, .. }) = app.assistant_chat.entries().get(i)
    {
        app.assistant_chat.set_tip_answer(i, Some(answer.to_owned()));
    }
}

/// Mitte jedes zusammenhängenden Teils eines Netzes (Plattform-Koordinaten). Ecken an gleicher
/// Stelle gelten als verbunden (STL speichert jede Ecke je Dreieck einzeln).
fn marker_points(mesh: &Mesh) -> Vec<Vector3<f32>> {
    let transform = mesh.transformation_matrix();
    let verts: Vec<Vector3<f32>> = mesh.vertices().iter().map(|v| (transform * v.push(1.0)).xyz()).collect();
    // gleiche Lage (auf 1 µm) → gleicher Vertreter
    let mut first = HashMap::new();
    let key = |v: &Vector3<f32>| v.map(|x| (x * 1000.0).round() as i64);
    let rep: Vec<usize> = (0..verts.len()).map(|i| *first.entry(key(&verts[i])).or_insert(i)).collect();
    let mut parent: Vec<usize> = (0..verts.len()).collect();
    fn find(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    for face in mesh.faces() {
        let a = find(&mut parent, rep[face[0] as usize]);
        for &v in &face[1..] {
            let b = find(&mut parent, rep[v as usize]);
            parent[b] = a;
        }
    }
    let mut groups: HashMap<usize, Bounds3D> = HashMap::new();
    let mut order = Vec::new();
    for face in mesh.faces() {
        let root = find(&mut parent, rep[face[0] as usize]);
        let b = groups.entry(root).or_insert_with(|| {
            order.push(root);
            Bounds3D::empty()
        });
        for &v in face {
            b.expand_point(&verts[v as usize]);
        }
    }
    order.iter().map(|r| groups[r].center()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Projekt mit einem Modell (Haken mit Insel), flach, Stützen wie vom Assistenten übernommen.
    fn flat_with_supports() -> (crate::core::project::Project, ModelId) {
        use crate::core::project::{Project, supports::EngineInput};
        let mut project = Project::default();
        project.slice_config.platform_size = Vector3::repeat(Milimeters::new(500.0));
        let platform = project.slice_config.platform_size;
        let tm = testmodels::island_hook();
        let mut model = Model::from_mesh(Mesh::new(tm.vertices.clone(), tm.faces.clone()));
        model.set_position(&platform, Vector3::new(20.0, -5.0, 3.0));
        let input = EngineInput::new(&model.mesh, &[], None);
        let (set, _) = supportgen::generate(&input.mesh, [0.0; 3], &Default::default(), &Default::default());
        assert!(adopt_into(&mut model, set).is_some());
        let id = model.id;
        project.models.push(model);
        (project, id)
    }

    /// T3: „Übernehmen“ einer gekippten Lage, danach schickt der Assistent Stützen für die neue
    /// Lage – EIN ⌘Z stellt Lage und alle Stützen von vorher her, ⌘⇧Z/⌘Y wieder die neue.
    #[test]
    fn apply_preview_then_supports_is_one_undo_step() {
        use crate::core::{history::History, project::supports::EngineInput};
        let (mut project, id) = flat_with_supports();
        let platform = project.slice_config.platform_size;
        let mut history = History::default();
        let model = project.model(id).unwrap();
        let (count0, pos0, rot0) = (model.supports.count(), model.mesh.position(), model.mesh.rotation());
        assert!(count0 > 0);

        // Übernehmen: gekippt, alte Stützen passen nicht mehr (ausgeblendet)
        let rot1 = Vector3::new(0.5, 0.2, 0.0);
        apply_placement(model, &mut history, (pos0 + Vector3::new(0.0, 0.0, 4.0), rot1), &platform);
        assert_eq!(model.supports.count(), 0);

        // Szene des Assistenten mit Stützen für die neue Lage (wie `tracked` um `apply_scene`)
        let before = ModelState::of(model);
        let input = EngineInput::new(&model.mesh, &[], None);
        let (set, _) = supportgen::generate(&input.mesh, [0.0; 3], &Default::default(), &Default::default());
        assert!(adopt_into(model, set).is_some());
        assert!(ModelState::of(model) != before);
        history.track_state(id, StateChange::Assistant(AssistantChange::between(&before, &ModelState::of(model))), before, false);
        let (count1, pos1) = (model.supports.count(), model.mesh.position());
        assert!(count1 > 0 && count1 != count0);
        assert_eq!(history.history.len(), 1, "Übernehmen + Stützen = ein Schritt");

        // ⌘Z: flach mit allen Stützen wie vorher, Risikokarte wird neu berechnet
        assert!(history.undo_in(&mut project));
        let model = project.model(id).unwrap();
        assert_eq!(model.supports.count(), count0);
        assert_eq!((model.mesh.position(), model.mesh.rotation()), (pos0, rot0));
        assert!(model.supports.risks().is_none());
        assert!(model.supports.start_risks().is_some(), "Risikokarte neu rechnen");
        assert!(history.history.is_empty());

        // Wiederholen: gekippt mit den Stützen des Assistenten
        assert!(history.redo_in(&mut project));
        let model = project.model(id).unwrap();
        assert_eq!(model.supports.count(), count1);
        assert_eq!((model.mesh.position(), model.mesh.rotation()), (pos1, rot1));

        // ein späterer Schritt des Assistenten (Fenster geschlossen) ist ein eigener Schritt
        let before = ModelState::of(model);
        model.supports.clear();
        history.track_state(id, StateChange::Assistant(AssistantChange::between(&before, &ModelState::of(model))), before, false);
        assert_eq!(history.history.len(), 2);
    }

    /// Eine Lage-Vorschau lässt übernommene Stützen am Original stehen; ein erneut gesendeter
    /// gleicher Satz ist keine Änderung (kein Verlaufsschritt).
    #[test]
    fn same_supports_again_is_no_change() {
        use crate::core::project::supports::EngineInput;
        let (mut project, id) = flat_with_supports();
        let model = project.model(id).unwrap();
        let before = ModelState::of(model);
        let input = EngineInput::new(&model.mesh, &[], None);
        let (set, _) = supportgen::generate(&input.mesh, [0.0; 3], &Default::default(), &Default::default());
        assert!(adopt_into(model, set).is_none());
        assert!(ModelState::of(model) == before);
    }

    /// T10: Herkunft der Stützen. Vom Assistenten übernommen → „Assistent“: kein Hinweis
    /// „neu generieren“, Generieren fragt nach; Undo/Redo, manuelles Setzen und Projektdatei
    /// behalten die Herkunft; Menüband-Generieren macht sie wieder zu „Menüband“ (⌘Z holt die
    /// Stützen des Assistenten zurück). Verlaufstexte nennen die Art der Änderung.
    #[test]
    fn assistant_origin_of_supports() {
        use common::{progress::Progress, serde::{DynamicSerializer, SliceDeserializer}};
        use supportgen::{EditOp, Preset, SupportParams};
        use crate::{
            core::{history::History, project::{Project, supports::{EngineInput, Origin}}},
            interface::panels::supports::{GenerateAsk, generate_ask, settings_changed},
            task::{adopt_result, run_generate},
        };
        let mut project = Project::default();
        project.slice_config.platform_size = Vector3::repeat(Milimeters::new(500.0));
        let platform = project.slice_config.platform_size;
        let tm = testmodels::island_hook();
        let mut model = Model::from_mesh(Mesh::new(tm.vertices.clone(), tm.faces.clone()));
        model.set_position(&platform, Vector3::new(10.0, 0.0, 0.0));
        model.align_to_bed();
        model.update_oob(&platform);
        let id = model.id;
        project.models.push(model);
        let mut history = History::default();

        // Menüband: Stützen generieren → Herkunft Menüband, Hinweis bei geänderten Einstellungen
        let params = project.support_config.params.clone();
        let model = project.model(id).unwrap();
        let input = EngineInput::new(&model.mesh, &[], None);
        let (set, report) = run_generate(&input, None, &params, true);
        adopt_result(model, &mut history, StateChange::GenerateSupports, (set, &report, input.frame), &platform);
        assert_eq!(model.supports.origin(), Origin::Ribbon);
        assert!(!settings_changed(&project, 0));
        project.support_config.select(Preset::Heavy);
        assert!(settings_changed(&project, 0), "Menüband-Stützen: Hinweis „neu generieren“");
        assert_eq!(generate_ask(&project, 0), GenerateAsk::No);

        // Assistent: 10 Stützen verdickt (wie über den Live-Kanal, `tracked`)
        let model = project.model(id).unwrap();
        let (frame, dz) = model.supports.active_frame().unwrap();
        let b = &model.bounds;
        let corner = Vector3::new((b.min.x + b.max.x) * 0.5, (b.min.y + b.max.y) * 0.5, b.min.z);
        let mut set = live_query::in_export_frame(model.supports.active().unwrap(), &frame, dz, model.mesh.position(), corner);
        for s in set.supports.iter_mut().take(10) {
            s.shaft_diameter_mm *= 1.5;
        }
        let count = set.supports.len();
        let before = ModelState::of(model);
        assert!(adopt_into(model, set).is_some());
        let after = ModelState::of(model);
        let kind = AssistantChange::between(&before, &after);
        assert_eq!(kind, AssistantChange::SupportsChanged);
        history.track_state(id, StateChange::Assistant(kind), before, false);
        assert_eq!(history.history.back().unwrap().description().name, crate::i18n::tr("Changed Supports (Assistant)"));
        let model = project.model(id).unwrap();
        assert_eq!(model.supports.origin(), Origin::Assistant);
        assert_eq!(model.supports.count(), count);
        assert!(!settings_changed(&project, 0), "Assistent: kein „neu generieren“");
        assert_eq!(generate_ask(&project, 0), GenerateAsk::Assistant(None));

        // Undo: Menüband-Stand samt Herkunft; Redo: wieder Assistent
        assert!(history.undo_in(&mut project));
        assert_eq!(project.models[0].supports.origin(), Origin::Ribbon);
        assert!(settings_changed(&project, 0));
        assert!(history.redo_in(&mut project));
        assert_eq!(project.models[0].supports.origin(), Origin::Assistant);
        assert!(!settings_changed(&project, 0));

        // manuell eine Stütze setzen: Herkunft bleibt
        let model = project.model(id).unwrap();
        let (frame, _) = model.supports.active_frame().unwrap();
        let input = EngineInput::new(&model.mesh, &[], Some(&frame));
        let mut set = model.supports.active().unwrap().clone();
        let s0 = set.supports[0].contact;
        let ops = [EditOp::Add { x: s0[0] + 0.3, y: s0[1] + 0.3, z: None, tip_diameter_mm: None, shaft_diameter_mm: None }];
        if let Ok(report) = supportgen::apply_edits(&input.mesh, &mut set, &ops, &input.cosmetic, supportgen::Actor::User) {
            adopt_result(model, &mut history, StateChange::EditSupports, (set, &report, input.frame), &platform);
        } else {
            set.supports.pop();
            let report = supportgen::report(&input.mesh.oriented(set.rotation_deg).0, &set, 0);
            adopt_result(model, &mut history, StateChange::EditSupports, (set, &report, input.frame), &platform);
        }
        assert_eq!(model.supports.origin(), Origin::Assistant);

        // Projektdatei behält die Herkunft
        let mut ser = DynamicSerializer::new();
        project.serialize(&mut ser, Progress::new());
        let bytes = ser.into_inner();
        let back = Project::deserialize(&mut SliceDeserializer::new(&bytes), Progress::new()).unwrap();
        assert_eq!(back.models[0].supports.origin(), Origin::Assistant);
        assert!(!settings_changed(&back, 0));

        // Menüband generiert neu (nach Rückfrage): Herkunft Menüband, ⌘Z holt den Satz des
        // Assistenten zurück
        let model = project.model(id).unwrap();
        let assisted = model.supports.snapshot();
        let input = EngineInput::new(&model.mesh, &[], None);
        let (set, report) = run_generate(&input, None, &SupportParams::default(), true);
        adopt_result(model, &mut history, StateChange::GenerateSupports, (set, &report, input.frame), &platform);
        assert_eq!(model.supports.origin(), Origin::Ribbon);
        assert!(history.undo_in(&mut project));
        let model = project.model(id).unwrap();
        assert_eq!(model.supports.origin(), Origin::Assistant);
        assert!(model.supports.snapshot().same_set(&assisted));
    }

    /// Verlaufstexte für Änderungen des Assistenten aus Vorher/Nachher.
    #[test]
    fn assistant_change_kinds() {
        let (mut project, id) = flat_with_supports();
        let platform = project.slice_config.platform_size;
        let model = project.model(id).unwrap();
        let with = ModelState::of(model);
        model.supports.clear();
        let without = ModelState::of(model);
        assert_eq!(AssistantChange::between(&without, &with), AssistantChange::SupportsCreated);
        assert_eq!(AssistantChange::between(&with, &without), AssistantChange::SupportsRemoved);
        assert_eq!(AssistantChange::between(&with, &with), AssistantChange::Other);
        model.set_rotation(&platform, Vector3::new(0.4, 0.0, 0.0));
        let turned = ModelState::of(model);
        assert_eq!(AssistantChange::between(&without, &turned), AssistantChange::Placement);
        let names: Vec<_> = [AssistantChange::SupportsCreated, AssistantChange::Placement]
            .map(|k| crate::core::history::Action::ModelState { id, change: StateChange::Assistant(k), state: Box::new(with.clone()), merge_until: None }.description().name)
            .into();
        assert_eq!(names, [crate::i18n::tr("Created Supports (Assistant)"), crate::i18n::tr("Applied Placement (Assistant)")]);
    }

    #[test]
    fn owner_lock() {
        let mut c = Clients::default();
        let a = c.connect();
        let b = c.connect();
        assert_eq!(c.hello(a, "orsa (PID 1)"), Ok(()));
        // zweiter Client: hello und schreibende Befehle abgelehnt, Besitzer genannt
        assert_eq!(c.hello(b, "orsa (PID 2)"), Err("orsa (PID 1)".into()));
        assert_eq!(c.check_write(b), Err("orsa (PID 1)".into()));
        assert_eq!(c.owner_name().as_deref(), Some("orsa (PID 1)"));
        assert_eq!(c.pending.as_deref(), Some("orsa (PID 2)"));
        assert_eq!(c.check_write(a), Ok(()));

        // Besitzer getrennt: Platz frei, der nächste Schreibende übernimmt
        c.disconnect(a);
        assert_eq!(c.owner_name(), None);
        assert_eq!(c.check_write(b), Ok(()));
        assert_eq!(c.owner_name().as_deref(), Some("orsa (PID 2)"));
        assert_eq!(c.pending, None);

        // eingebauter Chat übernimmt beim hello sofort
        let chat = c.connect();
        assert_eq!(c.hello(chat, "orsa-chat"), Ok(()));
        assert_eq!(c.owner_name().as_deref(), Some("orsa-chat"));
        assert_eq!(c.check_write(b), Err("orsa-chat".into()));
        assert_eq!(c.pending.as_deref(), Some("orsa (PID 2)"));

        // „Übernehmen“-Knopf
        assert!(c.take_over("orsa (PID 2)"));
        assert_eq!(c.owner_name().as_deref(), Some("orsa (PID 2)"));
        assert_eq!(c.pending, None);
        assert!(!c.take_over("gibt es nicht"));

        // wartender Client getrennt: kein „möchte übernehmen“ mehr
        assert!(c.check_write(chat).is_err());
        assert_eq!(c.pending.as_deref(), Some("orsa-chat"));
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
        // Parallel laufende Tests können den freien Port kurz selbst belegen – daher mehrere Versuche
        let freed = (0..50).any(|_| bind(port).is_ok() || {
            std::thread::sleep(std::time::Duration::from_millis(10));
            false
        });
        assert!(freed, "Port {port} nach dem Freigeben nicht bindbar");
    }

    #[test]
    fn handle_rejects_second_client() {
        let clients = Mutex::new(Clients::default());
        let (tx, rx) = mpsc::channel();
        let mut a = Conn::new(lock(&clients).connect());
        let mut b = Conn::new(lock(&clients).connect());
        handle(r#"{"cmd":"hello","client":"A","pid":1}"#, &tx, &clients, &mut a).unwrap();
        let err = handle(r#"{"cmd":"hello","client":"B","pid":2}"#, &tx, &clients, &mut b).unwrap_err();
        assert_eq!(err.to_string(), format!("{BUSY_PREFIX}A"));
        let card = r#"{"cmd":"card","tab":"model","title":"x","blocks":[]}"#;
        assert!(handle(card, &tx, &clients, &mut b).is_err());
        handle(r#"{"cmd":"status","text":"hallo"}"#, &tx, &clients, &mut b).unwrap();
        // ältere Clients ohne hello heißen „unbekannt“
        let mut c = Conn::new(lock(&clients).connect());
        assert!(handle(r#"{"cmd":"clear"}"#, &tx, &clients, &mut c).is_err());
        // (Sprache kann ein paralleler i18n-Test umschalten)
        assert!(matches!(lock(&clients).name(c.id), Some("unknown" | "unbekannt")));

        let (mut status, mut logs, mut notices) = (Vec::new(), Vec::new(), Vec::new());
        for m in rx.try_iter() {
            match m {
                Message::Status(t, _) => status.push(t),
                Message::Log(t, _) => logs.push(t),
                Message::Notice(t, _) => notices.push(t),
                _ => {}
            }
        }
        assert!(status.iter().any(|t| t.ends_with(": hallo") && t.starts_with('B')), "{status:?}");
        // Ablehnung nur einmal je Verbindung protokolliert – nur im Protokoll
        assert_eq!(logs.iter().filter(|t| t.contains(" B ")).count(), 1, "{logs:?}");
        assert!(!status.iter().any(|t| t.contains(" B ")), "{status:?}");
        // im Chat nur der Hinweis, dass B schreiben wollte (einmal), bzw. der Client ohne hello
        assert_eq!(notices.len(), 2, "{notices:?}");
        assert!(notices[0].starts_with("B "), "{notices:?}");
    }

    /// T20: Verbinden, Trennen und abgelehnte hellos stehen nur im Protokoll; rein lesende
    /// Clients erzeugen nichts im Chat, ein fremder Schreibversuch einen Hinweis (einmal).
    #[test]
    fn read_only_clients_stay_out_of_the_chat() {
        let clients = Mutex::new(Clients::default());
        let (tx, rx) = mpsc::channel();
        let ui = thread::spawn(move || {
            let mut chat = Vec::new();
            for msg in rx {
                match msg {
                    Message::Query(_, reply) => reply.send(Ok(Reply::Json(serde_json::json!({})))).unwrap(),
                    // was der Chat zeigen würde
                    Message::Status(t, _) | Message::Notice(t, _) => chat.push(t),
                    _ => {}
                }
            }
            chat
        });
        let mut owner = Conn::new(lock(&clients).connect());
        handle(r#"{"cmd":"hello","client":"orsa-chat"}"#, &tx, &clients, &mut owner).unwrap();
        let mut diag = Conn::new(lock(&clients).connect());
        assert!(handle(r#"{"cmd":"hello","client":"diag-readonly"}"#, &tx, &clients, &mut diag).is_err());
        handle(r#"{"cmd":"list_models"}"#, &tx, &clients, &mut diag).unwrap();
        handle(r#"{"cmd":"supports"}"#, &tx, &clients, &mut diag).unwrap();
        let mut writer = Conn::new(lock(&clients).connect());
        assert!(handle(r#"{"cmd":"hello","client":"other"}"#, &tx, &clients, &mut writer).is_err());
        let clear = r#"{"cmd":"clear"}"#;
        assert!(handle(clear, &tx, &clients, &mut writer).is_err());
        assert!(handle(clear, &tx, &clients, &mut writer).is_err());
        drop(tx);
        let chat = ui.join().unwrap();
        assert_eq!(chat.len(), 1, "{chat:?}");
        assert!(chat[0].starts_with("other ") && chat[0].contains("orsa-chat"), "{chat:?}");
        assert!(!chat.iter().any(|t| t.contains("diag-readonly")), "{chat:?}");
    }

    /// Anfragen: die UI antwortet über den Kanal, der Client bekommt `ok <json>`; lesen darf
    /// jeder, `select_resin` nur der Besitzer. `tip`-Optionen als Text oder mit Aktion.
    #[test]
    fn queries_and_tip_actions() {
        let clients = Mutex::new(Clients::default());
        let (tx, rx) = mpsc::channel();
        let mut a = Conn::new(lock(&clients).connect());
        let mut b = Conn::new(lock(&clients).connect());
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
                            Query::Supports { id, name } => {
                                seen.push(format!("supports {id:?} {name:?}"));
                                Ok(Reply::Json(serde_json::json!({"model_id": 7, "hash": "none", "support_set": null})))
                            }
                            Query::ExportModel { name, .. } => {
                                seen.push(format!("export {name:?}"));
                                Err("Mehrere Modelle geöffnet: „A“, „B“".to_owned())
                            }
                            Query::ListResins => Ok(Reply::Json(serde_json::json!({"resins": []}))),
                            Query::SelectResin { name } => {
                                seen.push(format!("select {name}"));
                                Ok(Reply::Json(serde_json::json!({"id": name})))
                            }
                            Query::SaveResin { resin, id, overwrite } => {
                                seen.push(format!("save_resin {} {id:?} {overwrite}", resin["name"]));
                                Ok(Reply::Json(serde_json::json!({"ok": true, "id": "x", "created": true, "path": "/x"})))
                            }
                            Query::PickVisibleFaces { question, name } => {
                                seen.push(format!("pick {question:?} {name:?}"));
                                Ok(Reply::Json(serde_json::json!({"model": "Hook", "regions": 0})))
                            }
                            Query::VisibleFaces { name } => {
                                seen.push(format!("faces {name:?}"));
                                Ok(Reply::Json(serde_json::json!({"regions": [{"faces": [4, 5], "side": "vorne"}]})))
                            }
                            Query::ApplyPreview => {
                                seen.push("apply_preview".to_owned());
                                Ok(Reply::Json(serde_json::json!({"applied": true, "rotation_deg": [90, 0, 0]})))
                            }
                            Query::DiscardPreview => Err("Keine Lage-Vorschau offen".to_owned()),
                            Query::SetHoles { id, holes, regenerate_supports, effects } => {
                                seen.push(format!("set_holes {id} {} {regenerate_supports} {}", holes.len(), effects.len()));
                                Ok(Reply::Json(serde_json::json!({"holes": holes.len()})))
                            }
                            Query::HolePreview { id, holes, regenerate_supports, .. } => {
                                seen.push(format!("hole_preview {id} {} {regenerate_supports}", holes.len()));
                                Ok(Reply::Json(serde_json::json!({"preview": holes.len()})))
                            }
                            Query::ApplyHolePreview { id } => {
                                seen.push(format!("apply_hole_preview {id:?}"));
                                Ok(Reply::Json(serde_json::json!({"holes": 1})))
                            }
                            Query::DiscardHolePreview { .. } => Err("Keine Loch-Vorschau offen".to_owned()),
                            Query::ListPrinters | Query::SelectPrinter { .. } => Err("nicht im Test".to_owned()),
                            Query::OpenTankCleaning { tab } => {
                                seen.push(format!("tank_cleaning {tab:?}"));
                                Ok(Reply::Json(serde_json::json!({"opened": true})))
                            }
                            Query::InsertTankGrip(args) => {
                                seen.push(format!("insert_tank_grip {:?} {:?}", args.width_mm, args.count));
                                Ok(Reply::Json(serde_json::json!({"count": 1})))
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
        // ORSA: eigenes Harzprofil schreiben – nur der Besitzer, `id`/`overwrite` optional
        let save = r#"{"cmd":"save_resin","resin":{"name":"Grau","source":"Test"},"id":"grau","overwrite":true}"#;
        assert!(handle(save, &tx, &clients, &mut b).is_err());
        let saved = handle(save, &tx, &clients, &mut a).unwrap().unwrap();
        assert!(saved.contains("\"created\":true"), "{saved}");
        let minimal = r#"{"cmd":"save_resin","resin":{"name":"Grau","source":"Test"}}"#;
        assert!(handle(minimal, &tx, &clients, &mut a).unwrap().is_some());
        let tip = r#"{"cmd":"tip","tab":"slice","title":"Harz?","options":["Wie eingestellt",
            {"label":"Elegoo Grau","action":{"select_resin":"elegoo-grau"}},{"label":"Nur Text"}]}"#;
        assert_eq!(handle(tip, &tx, &clients, &mut a).unwrap(), None);
        // Sichtflächen: wählen lassen nur der Besitzer, lesen jeder
        let pick = r#"{"cmd":"pick_visible_faces","question":"Welche Seiten sollen schön werden?"}"#;
        assert!(handle(pick, &tx, &clients, &mut b).is_err());
        let picked = handle(pick, &tx, &clients, &mut a).unwrap().unwrap();
        assert!(picked.contains("Hook"), "{picked}");
        let faces = handle(r#"{"cmd":"visible_faces","name":"Hook"}"#, &tx, &clients, &mut b).unwrap().unwrap();
        let v: serde_json::Value = serde_json::from_str(&faces).unwrap();
        assert_eq!(v["regions"][0]["faces"], serde_json::json!([4, 5]));
        // Lage-Vorschau: nur der Besitzer; Antwort als JSON bzw. Fehler
        assert!(handle(r#"{"cmd":"apply_preview"}"#, &tx, &clients, &mut b).is_err());
        let applied = handle(r#"{"cmd":"apply_preview"}"#, &tx, &clients, &mut a).unwrap().unwrap();
        assert!(applied.contains("\"applied\":true"), "{applied}");
        assert!(handle(r#"{"cmd":"discard_preview"}"#, &tx, &clients, &mut a).is_err());
        // Stützen lesen darf jeder (auch ohne Schreibrecht)
        let sup = handle(r#"{"cmd":"supports","id":7}"#, &tx, &clients, &mut b).unwrap().unwrap();
        assert!(sup.contains("\"model_id\":7"), "{sup}");
        // Löcher: nur der Besitzer; Vorschau standardmäßig mit „Stützen neu erzeugen“
        let hole = r#"{"id":1,"at_mm":[0,0,0],"dir":[0,0,1],"diameter_mm":3,"depth_mm":3,"purpose":"vent"}"#;
        let set = format!(r#"{{"cmd":"set_holes","id":7,"holes":[{hole}]}}"#);
        assert!(handle(&set, &tx, &clients, &mut b).is_err());
        assert!(handle(&set, &tx, &clients, &mut a).unwrap().unwrap().contains("\"holes\":1"));
        let preview = format!(r#"{{"cmd":"hole_preview","id":7,"holes":[{hole},{hole}]}}"#);
        assert!(handle(&preview, &tx, &clients, &mut a).unwrap().unwrap().contains("\"preview\":2"));
        assert!(handle(r#"{"cmd":"apply_hole_preview"}"#, &tx, &clients, &mut a).is_ok());
        assert!(handle(r#"{"cmd":"discard_hole_preview","id":7}"#, &tx, &clients, &mut a).is_err());
        let tip = r#"{"cmd":"tip","tab":"orient","title":"Bohren?","options":[{"label":"Bohren","action":"apply_hole_preview"},
            {"label":"Verwerfen","action":"discard_hole_preview"}]}"#;
        assert_eq!(handle(tip, &tx, &clients, &mut a).unwrap(), None);
        // ORSA (Tankreinigung T5): Dialog öffnen und Griff einfügen – nur der Besitzer
        assert!(handle(r#"{"cmd":"tank_cleaning","tab":2}"#, &tx, &clients, &mut b).is_err());
        assert!(handle(r#"{"cmd":"tank_cleaning","tab":2}"#, &tx, &clients, &mut a).unwrap().unwrap().contains("opened"));
        assert!(handle(r#"{"cmd":"insert_tank_grip","width_mm":120,"count":2}"#, &tx, &clients, &mut b).is_err());
        assert!(handle(r#"{"cmd":"insert_tank_grip"}"#, &tx, &clients, &mut a).unwrap().is_some());
        let tip = r#"{"cmd":"tip","tab":"tools","title":"Griff?","options":[{"label":"Griff hinzufügen","action":{"insert_tank_grip":{"count":1}}},
            {"label":"Anleitung","action":"open_tank_cleaning"}]}"#;
        assert_eq!(handle(tip, &tx, &clients, &mut a).unwrap(), None);
        drop(tx);
        let seen = ui.join().unwrap();
        assert_eq!(seen[0], "list_models");
        assert_eq!(seen[1], "export None");
        assert_eq!(seen[2], "select grau");
        assert_eq!(seen[3], r#"save_resin "Grau" Some("grau") true"#);
        assert_eq!(seen[4], r#"save_resin "Grau" None false"#);
        assert_eq!(
            seen[5],
            r#"tip ["Wie eingestellt", "Elegoo Grau", "Nur Text"] [None, Some(SelectResin("elegoo-grau")), None]"#
        );
        assert_eq!(seen[6], r#"pick Some("Welche Seiten sollen schön werden?") None"#);
        assert_eq!(seen[7], r#"faces Some("Hook")"#);
        assert_eq!(seen[8], "apply_preview");
        assert_eq!(seen[9], "supports Some(7) None");
        assert_eq!(seen[10], "set_holes 7 1 false 0");
        assert_eq!(seen[11], "hole_preview 7 2 true");
        assert_eq!(seen[12], "apply_hole_preview None");
        assert_eq!(seen[13], r#"tip ["Bohren", "Verwerfen"] [Some(ApplyHolePreview), Some(DiscardHolePreview)]"#);
        assert_eq!(seen[14], "tank_cleaning Some(2)");
        assert_eq!(seen[15], "insert_tank_grip None None");
        assert_eq!(
            seen[16],
            r#"tip ["Griff hinzufügen", "Anleitung"] [Some(InsertTankGrip(GripArgs { width_mm: None, count: Some(1) })), Some(OpenTankCleaning)]"#
        );
    }

    fn cube_mesh(size: f32) -> Mesh {
        let verts = [
            [0., 0., 0.], [1., 0., 0.], [1., 1., 0.], [0., 1., 0.],
            [0., 0., 1.], [1., 0., 1.], [1., 1., 1.], [0., 1., 1.],
        ]
        .map(|[x, y, z]| Vector3::new(x * 2.0, y, z * 3.0) * size)
        .to_vec();
        let faces = vec![
            [0, 2, 1], [0, 3, 2], [4, 5, 6], [4, 6, 7], [0, 1, 5], [0, 5, 4],
            [1, 2, 6], [1, 6, 5], [2, 3, 7], [2, 7, 6], [3, 0, 4], [3, 4, 7],
        ];
        Mesh::new(verts, faces)
    }

    /// Markierungen ohne `points`: Mitte je zusammenhängendem Teil, auch bei STL-Dreieckssuppe
    /// (jede Ecke einzeln gespeichert).
    #[test]
    fn marker_points_per_part() {
        let soup = |m: &Mesh, offset: Vector3<f32>| -> (Vec<Vector3<f32>>, Vec<[u32; 3]>) {
            let mut verts = Vec::new();
            let mut faces = Vec::new();
            for f in m.faces() {
                let n = verts.len() as u32;
                verts.extend(f.iter().map(|&i| m.vertices()[i as usize] + offset));
                faces.push([n, n + 1, n + 2]);
            }
            (verts, faces)
        };
        let cube = cube_mesh(1.0);
        let (mut verts, mut faces) = soup(&cube, Vector3::zeros());
        let (v2, f2) = soup(&cube, Vector3::new(10.0, 0.0, 5.0));
        let n = verts.len() as u32;
        verts.extend(v2);
        faces.extend(f2.into_iter().map(|f| f.map(|i| i + n)));
        let points = marker_points(&Mesh::new(verts, faces));
        assert_eq!(points.len(), 2, "{points:?}");
        assert!((points[0] - Vector3::new(1.0, 0.5, 1.5)).norm() < 1e-4, "{points:?}");
        assert!((points[1] - Vector3::new(11.0, 0.5, 6.5)).norm() < 1e-4, "{points:?}");
    }

    /// Szene mit Vorschau und Markierungen: `preview`, Rolle `marker` und `points` kommen an.
    #[test]
    fn scene_preview_and_marker_parse() {
        let cmd: Command = serde_json::from_str(
            r#"{"cmd":"scene","preview":true,"models":[{"name":"M","path":"/x.stl","role":"model","replaces":3},
            {"name":"Inseln","path":"/y.stl","role":"marker","points":[[1,2,3]]}]}"#,
        )
        .unwrap();
        let Command::Scene { preview, models, .. } = cmd else { panic!() };
        assert!(preview);
        assert_eq!(LiveRole::parse(models[1].role.as_deref()), LiveRole::Marker);
        assert_eq!(models[1].points.as_deref(), Some(&[[1.0, 2.0, 3.0]][..]));
        // ältere Clients ohne `preview`
        let cmd: Command = serde_json::from_str(r#"{"cmd":"scene","models":[]}"#).unwrap();
        assert!(matches!(cmd, Command::Scene { preview: false, .. }));
    }

    /// Szene des Assistenten mit `replaces`: das Original wird gedreht (R = Rz·Ry·Rx relativ zur
    /// Lage beim Export), seine XY-Mitte bleibt, die Höhe folgt der Szene; Stützen folgen über
    /// `shift`. Ohne Drehung und Stützen bleibt es unverändert.
    #[test]
    fn linked_model_follows_scene() {
        let platform = Vector3::new(200.0, 120.0, 220.0).map(Milimeters::new);
        // Quader 20 × 10 × 30, liegt bei x = 40 auf der Plattform
        let mut model = Model::from_mesh(cube_mesh(10.0));
        model.set_position(&platform, Vector3::new(30.0, -5.0, 0.0));
        let base = Placement::of(&model.mesh);
        let center = model.bounds.center();

        // nur geladen: Szene zeigt das Netz zentriert, ohne Drehung → nichts ändert sich
        let mut sent = cube_mesh(10.0);
        sent.set_position(Vector3::new(-10.0, -5.0, 0.0));
        let r = place_linked(&mut model, base, &sent, Some([0.0; 3]), false, false, &platform).unwrap();
        assert_eq!(r.before, None);
        assert!(!r.rotated);
        assert!((r.shift - Vector3::new(40.0, 0.0, 0.0)).norm() < 1e-4, "{:?}", r.shift);

        // um X um 90° gedreht und 5 mm angehoben (Stützen): Maße 20 × 30 × 10
        let mut sent = Mesh::new(
            cube_mesh(10.0).vertices().iter().map(|v| Rotation3::from_euler_angles(90f32.to_radians(), 0.0, 0.0) * v).collect(),
            cube_mesh(10.0).faces().to_vec(),
        );
        let b = Bounds3D::from_mesh(&sent);
        sent.set_position(Vector3::new(-b.center().x, -b.center().y, 5.0 - b.min.z));
        let r = place_linked(&mut model, base, &sent, Some([90.0, 0.0, 0.0]), true, false, &platform).unwrap();
        assert!(r.rotated);
        assert_eq!(r.before, Some((base.position, base.rotation)));
        let size = model.bounds.size();
        assert!((size - Vector3::new(20.0, 30.0, 10.0)).norm() < 1e-3, "{size:?}");
        assert!((model.bounds.center().xy() - center.xy()).norm() < 1e-3);
        assert!((model.bounds.min.z - 5.0).abs() < 1e-4);
        assert!((r.shift - Vector3::new(40.0, 0.0, 0.0)).norm() < 1e-3, "{:?}", r.shift);

        // passt nicht (andere Drehung als das Netz) → unverändert, Kopie
        let before = Placement::of(&model.mesh);
        assert!(place_linked(&mut model, base, &sent, Some([0.0, 90.0, 0.0]), true, true, &platform).is_none());
        assert_eq!(Placement::of(&model.mesh), before);
        // anderes Netz
        assert!(place_linked(&mut model, base, &Mesh::new(vec![], vec![]), None, false, false, &platform).is_none());
    }
}
