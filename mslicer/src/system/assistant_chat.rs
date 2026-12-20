//! mslicer-ai: eingebauter Chat mit Claude über die lokal installierte Claude-Code-CLI.
//!
//! Kein API-Schlüssel, keine HTTP-API: mslicer startet `claude -p` im stream-json-Modus als
//! langlebigen Kindprozess, schreibt Nutzernachrichten zeilenweise auf stdin und liest die
//! Ereignisse zeilenweise von stdout (Lese-Thread → mpsc → [`AssistantChat::poll`]).
//! Abgerechnet wird über das Claude-Abo der angemeldeten CLI; Umgebungsvariablen, die auf
//! API-Abrechnung umstellen, werden aus der Kind-Umgebung entfernt, und meldet die CLI trotzdem
//! eine API-Schlüssel-Quelle, wird der Lauf abgebrochen.
//!
//! Die UI ruft pro Frame [`process`] auf (Abgleich mit dem Projekt + [`AssistantChat::poll`]) und
//! liest [`AssistantChat::entries`], [`AssistantChat::status`] und [`AssistantChat::auth`].

use std::{
    collections::{HashMap, HashSet},
    env::consts::EXE_SUFFIX,
    ffi::OsString,
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        Arc,
        mpsc::{self, Receiver, Sender, TryRecvError},
    },
    thread,
    time::{Duration, Instant},
};

use parking_lot::Mutex;
use serde_json::{Value, json};
use tracing::{info, warn};

use crate::{
    core::App,
    system::{chat_attachments, child_process, live_query::TipAction},
};

pub use crate::system::chat_attachments::Attachment;

/// Umgebungsvariable mit dem Ordner des MCP-Servers (Arbeitsverzeichnis des Chats: CLAUDE.md,
/// `prompts/chat.md`, `target/release/orsa-mcp`), falls `assistant_cwd` nicht gesetzt ist.
pub const MCP_DIR_ENV: &str = "ORSA_MCP_DIR";
/// Konfigurationsordner von ORSA für den MCP-Server (Harzprofile, Auswahl). Ohne ihn nähme der
/// Server den Systemstandard – eine Instanz mit eigenem `ORSA_CONFIG_HOME` läse sonst die
/// Konfiguration des Nutzers.
const CONFIG_DIR_ENV: &str = "ORSA_CONFIG_DIR";
/// Ordnernamen des MCP-Repos, die neben der App (in ihren übergeordneten Ordnern) gesucht werden.
const MCP_DIR_NAMES: &[&str] = &["orsa-mcp", "orsa-ai", "mslicer-ai"];
/// Einziger MCP-Server des Chats (Werkzeuge `mcp__orsa__*`).
const MCP_SERVER: &str = "orsa";
/// Früherer Name des Servers; ein so in `~/.claude.json` registrierter Eintrag gilt weiter.
const LEGACY_MCP_SERVER: &str = "mslicer-ai";
/// Binary des MCP-Servers (und sein früherer Name).
const MCP_BINARY: &str = "orsa-mcp";
const LEGACY_MCP_BINARY: &str = "mslicer-mcp";
/// Nur die Werkzeuge des ORSA-MCP-Servers sind erlaubt (ohne Rückfrage).
const ALLOWED_TOOLS: &str = "mcp__orsa__*";
/// Zweite Sicherung neben `--tools ""`: eingebaute Werkzeuge als Deny-Regeln mit bloßem Namen
/// (entfernt sie aus dem Kontext; deny schlägt jede allow-Regel aus jeder Quelle).
const DENIED_TOOLS: &str = "Bash,BashOutput,KillShell,PowerShell,Monitor,Edit,MultiEdit,Write,\
NotebookEdit,Read,Glob,Grep,LS,WebFetch,WebSearch,Task,Agent,TodoWrite,Skill,SlashCommand,\
ExitPlanMode,EnterWorktree,ExitWorktree,ToolSearch,ListMcpResourcesTool,ReadMcpResourceTool";
/// Variablen, die die CLI auf API-/Cloud-Abrechnung umstellen (oder eine verschachtelte
/// Claude-Code-Sitzung vortäuschen) – werden im Kind entfernt.
const REMOVED_ENV: &[&str] = &[
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_BASE_URL",
    "ANTHROPIC_BEDROCK_BASE_URL",
    "ANTHROPIC_VERTEX_BASE_URL",
    "ANTHROPIC_VERTEX_PROJECT_ID",
    "ANTHROPIC_FOUNDRY_API_KEY",
    "ANTHROPIC_FOUNDRY_BASE_URL",
    "ANTHROPIC_FOUNDRY_RESOURCE",
    "AWS_BEARER_TOKEN_BEDROCK",
    "CLAUDE_CODE_USE_BEDROCK",
    "CLAUDE_CODE_USE_VERTEX",
    "CLAUDE_CODE_USE_FOUNDRY",
    "CLAUDE_CODE_SKIP_BEDROCK_AUTH",
    "CLAUDE_CODE_SKIP_VERTEX_AUTH",
    "CLAUDECODE",
    "CLAUDE_CODE_ENTRYPOINT",
];
/// Wartezeit nach einem Interrupt, bevor der Prozess hart beendet wird.
const CANCEL_GRACE: Duration = Duration::from_secs(3);
const TOOL_INPUT_MAX: usize = 160;
const TOOL_RESULT_MAX: usize = 400;
const STDERR_MAX: usize = 4000;
/// Höchstdauer von `claude auth status`, danach gilt die Anmeldung als unbekannt.
const AUTH_CHECK_TIMEOUT: Duration = Duration::from_secs(20);

// ---------------------------------------------------------------------------------------------
// Öffentliche Datentypen für die UI
// ---------------------------------------------------------------------------------------------

/// Ein Eintrag im Chatverlauf.
#[derive(Clone, Debug, PartialEq)]
pub enum ChatEntry {
    /// Nachricht des Nutzers; `via_button` = über einen Assistenten-Knopf im Menüband gesendet.
    User {
        text: String,
        via_button: bool,
        /// Angezeigter Text, falls er vom gesendeten abweicht: bei der Antwort auf eine Rückfrage
        /// nur die gewählte Antwort, Claude bekommt die Frage dazu (bezieht sich die Antwort auf
        /// eine ältere Frage oder kam Text dazwischen, bleibt sie so eindeutig).
        shown: Option<String>,
        /// ORSA: angehängte Dateien (Kopien in `uploads/`), als Chips über der Blase
        attachments: Vec<Attachment>,
    },
    /// Antworttext von Claude; wird beim Streamen fortlaufend verlängert.
    Assistant(String),
    /// Werkzeugaufruf (voller Name, z. B. `mcp__mslicer-ai__render`, und gekürzte Eingabe).
    ToolCall {
        id: String,
        name: String,
        input: String,
    },
    /// Werkzeugergebnis (gekürzt).
    ToolResult {
        id: String,
        content: String,
        is_error: bool,
    },
    /// Ende eines Zuges.
    TurnEnd {
        duration: Duration,
        is_error: bool,
    },
    /// Systemereignis (Live-Ereignisse der App, „fortgesetzt“, „abgebrochen“ …), mit
    /// vorangestellter Uhrzeit „HH:MM · …“.
    System(String),
    Error(ChatError),
    /// Ergebnis-Karte des Assistenten (Live-Kanal `card`); im Chat nur als Verweis auf den Reiter.
    Card {
        tab: String,
        title: String,
    },
    /// Vorschlag oder Rückfrage des Assistenten (Live-Kanal `tip`) mit Antwortknöpfen;
    /// `answer` = gewählte Antwort, danach nur noch Anzeige.
    Tip {
        tab: String,
        title: String,
        kind: String,
        text: String,
        options: Vec<String>,
        /// Aktion je Option (parallel zu `options`), z. B. Harz wählen
        actions: Vec<Option<TipAction>>,
        answer: Option<String>,
        /// Stand der Szene, als die Frage erschien ([`crate::core::history::History::revision`]);
        /// `None` bis zum Ende des Frames (siehe [`AssistantChat::bind_tip_scene`]).
        scene: Option<u64>,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum ChatError {
    /// CLI nicht angemeldet (oder Anmeldung abgelaufen).
    NotLoggedIn(String),
    /// Abo-Limit erreicht; `resets` = „wieder ab …“, falls die Meldung es nennt.
    UsageLimit {
        message: String,
        resets: Option<String>,
    },
    /// Die CLI würde über einen API-Schlüssel abrechnen (Quelle aus der Init-Nachricht).
    ApiKeyBilling(String),
    /// Claude-Code-CLI nicht gefunden.
    CliMissing,
    /// Arbeitsverzeichnis fehlt.
    WorkingDir(PathBuf),
    /// Kindprozess unerwartet beendet (Exit-Code, Ende von stderr).
    ProcessExited {
        code: Option<i32>,
        stderr: String,
    },
    Other(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum ChatStatus {
    Idle,
    /// Prozess gestartet, Init-Nachricht steht noch aus (Nachricht ist bereits unterwegs).
    Starting,
    Working {
        since: Instant,
        task: String,
    },
    Error(ChatError),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Auth {
    /// Init meldet `apiKeySource: "none"` → Abo-Anmeldung (OAuth).
    Subscription,
    /// Init meldet eine API-Schlüssel-Quelle (z. B. `apiKeyHelper`, `/login managed key`).
    ApiKey(String),
    NotLoggedIn,
    Unknown,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SendError {
    Empty,
    /// Es läuft bereits ein Zug.
    Busy,
    Failed(ChatError),
}

#[allow(dead_code)] // mslicer-ai: nutzt erst die Chat-Oberfläche
impl ChatError {
    /// Erklärung für die UI (übersetzt).
    pub fn message(&self) -> String {
        match self {
            Self::NotLoggedIn(detail) => with_detail(
                tr!("Claude Code is not logged in. Run `claude` in a terminal and log in with your Claude subscription (/login)."),
                detail,
            ),
            Self::UsageLimit { message, resets } => {
                let mut out = tr!("Claude usage limit reached.").to_string();
                if let Some(resets) = resets {
                    out = format!("{out} {} {resets}", tr!("Available again from"));
                }
                with_detail(&out, message)
            }
            Self::ApiKeyBilling(source) => tr!("Claude Code would bill via an API key (source: {}). The chat only runs with the Claude subscription: remove the key (e.g. apiKeyHelper) and log in with /login.")
                .replace("{}", source),
            Self::CliMissing => tr!("Claude Code CLI not found. Install it or set its path in the settings.").into(),
            Self::WorkingDir(path) => {
                format!("{} {}", tr!("Working directory not found:"), path.display())
            }
            Self::ProcessExited { code, stderr } => {
                let mut out = tr!("Claude process exited.").to_string();
                if let Some(code) = code {
                    out = format!("{out} (exit {code})");
                }
                with_detail(&out, stderr)
            }
            Self::Other(text) => text.clone(),
        }
    }
}

#[allow(dead_code)]
fn with_detail(text: &str, detail: &str) -> String {
    let detail = detail.trim();
    if detail.is_empty() || text.contains(detail) {
        text.to_string()
    } else {
        format!("{text}\n{detail}")
    }
}

// ---------------------------------------------------------------------------------------------
// Parser für stream-json-Zeilen
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
enum BlockKind {
    Text,
    Thinking,
    ToolUse(String),
    Other,
}

#[derive(Clone, Debug, PartialEq)]
enum Block {
    Text(String),
    ToolUse {
        id: String,
        name: String,
        input: String,
    },
}

/// Ereignis aus einer stdout-Zeile der CLI.
#[derive(Clone, Debug, PartialEq)]
enum CliEvent {
    Init {
        session_id: Option<String>,
        api_key_source: Option<String>,
        third_party: bool,
        /// Tatsächlich verwendetes Modell.
        model: Option<String>,
    },
    MessageStart {
        id: String,
    },
    BlockStart(BlockKind),
    TextDelta(String),
    BlockStop,
    Assistant {
        id: Option<String>,
        blocks: Vec<Block>,
        /// Fehlerklasse bei synthetischen Fehlermeldungen (`authentication_failed`, `rate_limit` …)
        error: Option<String>,
    },
    ToolResult {
        id: String,
        content: String,
        is_error: bool,
    },
    ApiRetry {
        attempt: u64,
        max: u64,
    },
    Result {
        session_id: Option<String>,
        duration_ms: u64,
        is_error: bool,
        subtype: String,
        text: Option<String>,
        /// `user_message_uuids`: Nachrichten, die dieser Zug aufgenommen hat (auch solche, die
        /// zwischen zwei Werkzeugrunden dazukamen); `None` bei älteren CLIs.
        consumed: Option<Vec<String>>,
        /// `queued_turn_count`: noch wartende Nachrichten (je ein weiterer Zug folgt).
        queued: Option<u64>,
    },
    ControlResponse {
        request_id: String,
        error: Option<String>,
        /// Antwort auf einen Interrupt mit `cancel_queued`: verworfene wartende Nachrichten.
        cancelled: Option<Vec<String>>,
    },
}

fn str_list(v: Option<&Value>) -> Option<Vec<String>> {
    Some(v?.as_array()?.iter().filter_map(Value::as_str).map(str::to_owned).collect())
}

fn str_field(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(str::to_string)
}

/// Zerlegt eine stdout-Zeile in Ereignisse. Unbekanntes und Nachrichten von Unteragenten
/// (`parent_tool_use_id` gesetzt) werden übergangen.
fn parse_line(line: &str) -> Vec<CliEvent> {
    let Ok(v) = serde_json::from_str::<Value>(line.trim()) else {
        return Vec::new();
    };
    if v.get("parent_tool_use_id").is_some_and(|p| !p.is_null()) {
        return Vec::new();
    }
    let ty = v.get("type").and_then(Value::as_str).unwrap_or_default();
    let subtype = v.get("subtype").and_then(Value::as_str).unwrap_or_default();
    match (ty, subtype) {
        ("system", "init") => vec![CliEvent::Init {
            session_id: str_field(&v, "session_id"),
            api_key_source: str_field(&v, "apiKeySource"),
            third_party: v.get("served_by_anthropic").and_then(Value::as_bool) == Some(false),
            model: str_field(&v, "model").filter(|m| !m.is_empty()),
        }],
        ("system", "api_retry") => vec![CliEvent::ApiRetry {
            attempt: v.get("attempt").and_then(Value::as_u64).unwrap_or(0),
            max: v.get("max_retries").and_then(Value::as_u64).unwrap_or(0),
        }],
        ("stream_event", _) => parse_stream_event(v.get("event").unwrap_or(&Value::Null)),
        ("assistant", _) => {
            let msg = v.get("message").unwrap_or(&Value::Null);
            let blocks = content_blocks(msg)
                .iter()
                .filter_map(|b| match b.get("type").and_then(Value::as_str)? {
                    "text" => Some(Block::Text(str_field(b, "text")?)),
                    "tool_use" => Some(Block::ToolUse {
                        id: str_field(b, "id").unwrap_or_default(),
                        name: str_field(b, "name").unwrap_or_default(),
                        input: summarize_input(b.get("input").unwrap_or(&Value::Null)),
                    }),
                    _ => None,
                })
                .collect();
            let error = str_field(&v, "error").or_else(|| {
                (v.get("is_api_error_message").and_then(Value::as_bool) == Some(true))
                    .then(|| "unknown".to_string())
            });
            vec![CliEvent::Assistant {
                id: str_field(msg, "id"),
                blocks,
                error,
            }]
        }
        ("user", _) => content_blocks(v.get("message").unwrap_or(&Value::Null))
            .iter()
            .filter(|b| b.get("type").and_then(Value::as_str) == Some("tool_result"))
            .map(|b| CliEvent::ToolResult {
                id: str_field(b, "tool_use_id").unwrap_or_default(),
                content: truncate(&tool_result_text(b.get("content")), TOOL_RESULT_MAX),
                is_error: b.get("is_error").and_then(Value::as_bool).unwrap_or(false),
            })
            .collect(),
        ("result", _) => vec![CliEvent::Result {
            session_id: str_field(&v, "session_id"),
            duration_ms: v.get("duration_ms").and_then(Value::as_u64).unwrap_or(0),
            is_error: v.get("is_error").and_then(Value::as_bool).unwrap_or(false),
            subtype: subtype.to_string(),
            text: str_field(&v, "result"),
            consumed: str_list(v.get("user_message_uuids")),
            queued: v.get("queued_turn_count").and_then(Value::as_u64),
        }],
        ("control_response", _) => {
            let resp = v.get("response").unwrap_or(&Value::Null);
            vec![CliEvent::ControlResponse {
                request_id: str_field(resp, "request_id").unwrap_or_default(),
                error: (resp.get("subtype").and_then(Value::as_str) == Some("error"))
                    .then(|| str_field(resp, "error").unwrap_or_default()),
                cancelled: str_list(resp.get("response").and_then(|r| r.get("cancelled"))),
            }]
        }
        _ => Vec::new(),
    }
}

fn parse_stream_event(ev: &Value) -> Vec<CliEvent> {
    match ev.get("type").and_then(Value::as_str).unwrap_or_default() {
        "message_start" => ev
            .get("message")
            .and_then(|m| str_field(m, "id"))
            .map(|id| vec![CliEvent::MessageStart { id }])
            .unwrap_or_default(),
        "content_block_start" => {
            let block = ev.get("content_block").unwrap_or(&Value::Null);
            let kind = match block
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or_default()
            {
                "text" => BlockKind::Text,
                "thinking" | "redacted_thinking" => BlockKind::Thinking,
                "tool_use" | "server_tool_use" => {
                    BlockKind::ToolUse(str_field(block, "name").unwrap_or_default())
                }
                _ => BlockKind::Other,
            };
            vec![CliEvent::BlockStart(kind)]
        }
        "content_block_delta" => {
            let delta = ev.get("delta").unwrap_or(&Value::Null);
            match delta.get("type").and_then(Value::as_str) {
                Some("text_delta") => str_field(delta, "text")
                    .map(|t| vec![CliEvent::TextDelta(t)])
                    .unwrap_or_default(),
                _ => Vec::new(),
            }
        }
        "content_block_stop" => vec![CliEvent::BlockStop],
        _ => Vec::new(),
    }
}

fn content_blocks(msg: &Value) -> Vec<Value> {
    match msg.get("content") {
        Some(Value::Array(blocks)) => blocks.clone(),
        Some(Value::String(text)) => vec![json!({"type": "text", "text": text})],
        _ => Vec::new(),
    }
}

fn tool_result_text(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(parts)) => parts
            .iter()
            .map(|p| match p.get("type").and_then(Value::as_str) {
                Some("text") => str_field(p, "text").unwrap_or_default(),
                Some("image") => "[image]".into(),
                Some(other) => format!("[{other}]"),
                None => String::new(),
            })
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n"),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

fn summarize_input(input: &Value) -> String {
    match input {
        Value::Null => String::new(),
        Value::Object(map) if map.is_empty() => String::new(),
        other => truncate(&other.to_string(), TOOL_INPUT_MAX),
    }
}

/// Kürzt auf höchstens `max` Zeichen (mit „…“).
fn truncate(text: &str, max: usize) -> String {
    let text = text.trim();
    match text.char_indices().nth(max) {
        Some((pos, _)) => format!("{}…", text[..pos].trim_end()),
        None => text.to_string(),
    }
}

// ---------------------------------------------------------------------------------------------
// Fehlerklassifikation
// ---------------------------------------------------------------------------------------------

/// Ordnet eine Fehlermeldung der CLI (Text + optionale Fehlerklasse) einer [`ChatError`] zu.
fn classify_error(text: &str, code: Option<&str>) -> ChatError {
    let lower = text.to_ascii_lowercase();
    let login = matches!(
        code,
        Some("authentication_failed" | "oauth_org_not_allowed")
    ) || [
        "not logged in",
        "/login",
        "failed to authenticate",
        "please log in",
        "oauth",
        "invalid api key",
        "authentication_error",
    ]
    .iter()
    .any(|p| lower.contains(p));
    if login {
        return ChatError::NotLoggedIn(text.trim().to_string());
    }
    let limit = code == Some("rate_limit")
        || [
            "usage limit",
            "limit reached",
            "hit your limit",
            "rate limit",
            "rate_limit",
            "limit will reset",
        ]
        .iter()
        .any(|p| lower.contains(p))
        || (lower.contains("limit") && lower.contains("reset"));
    if limit {
        return ChatError::UsageLimit {
            message: text.trim().to_string(),
            resets: extract_reset(text),
        };
    }
    ChatError::Other(text.trim().to_string())
}

/// Liest „wieder ab …“ aus einer Limit-Meldung: Unix-Zeitstempel nach `|` (ältere CLI) oder
/// der Text nach „resets“/„reset at“/„try again at“/„wieder ab“.
fn extract_reset(text: &str) -> Option<String> {
    if let Some((_, ts)) = text.rsplit_once('|') {
        let ts = ts.trim();
        if ts.len() >= 9
            && ts.chars().all(|c| c.is_ascii_digit())
            && let Ok(secs) = ts.parse::<i64>()
            && let Some(time) = chrono::DateTime::from_timestamp(secs, 0)
        {
            return Some(
                time.with_timezone(&chrono::Local)
                    .format("%d.%m. %H:%M")
                    .to_string(),
            );
        }
    }
    // ASCII-Kleinschreibung erhält die Byte-Positionen
    let lower = text.to_ascii_lowercase();
    for key in [
        "resets at ",
        "reset at ",
        "resets ",
        "try again at ",
        "try again after ",
        "available again at ",
        "wieder ab ",
    ] {
        if let Some(pos) = lower.find(key) {
            let rest = &text[pos + key.len()..];
            let end = rest
                .find(['\n', '·', '|', '∙'])
                .or_else(|| rest.find(". "))
                .unwrap_or(rest.len());
            let value = rest[..end].trim().trim_end_matches('.').trim();
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------------------------
// CLI suchen und Prozess bauen
// ---------------------------------------------------------------------------------------------

/// Dateinamen der CLI: macOS/Linux `claude`; Windows `claude.exe` (nativer Installer) vor dem
/// npm-Shim `claude.cmd` (das ebenfalls angelegte Shell-Skript `claude` ohne Endung läuft dort
/// nicht).
const CLI_NAMES: &[&str] = if cfg!(windows) { &["claude.exe", "claude.cmd"] } else { &["claude"] };

/// `which claude` über PATH, dann die üblichen Installationsorte ([`cli_fallbacks`]).
pub fn find_cli() -> Option<PathBuf> {
    let path: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    let from_path = CLI_NAMES
        .iter()
        .flat_map(|name| path.iter().map(move |dir| dir.join(name)))
        .find(|p| is_executable(p));
    from_path.or_else(|| cli_fallbacks().into_iter().find(|p| is_executable(p)))
}

/// Installationsorte außerhalb von PATH (aus dem Finder/Startmenü gestartete Apps sehen den PATH
/// der Shell nicht): `~/.local/bin/claude` (nativer Installer); Windows:
/// `%USERPROFILE%\.local\bin\claude.exe`, `%APPDATA%\npm\claude.cmd` (npm global).
fn cli_fallbacks() -> Vec<PathBuf> {
    let home = dirs::home_dir();
    if cfg!(windows) {
        let native = home.map(|h| h.join(".local").join("bin").join("claude.exe"));
        let npm = dirs::data_dir().map(|appdata| appdata.join("npm").join("claude.cmd"));
        [native, npm].into_iter().flatten().collect()
    } else {
        home.map(|h| h.join(".local").join("bin").join("claude")).into_iter().collect()
    }
}

fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

fn resolve_cli(configured: Option<&Path>) -> Option<PathBuf> {
    match configured {
        Some(path) if is_executable(path) => Some(path.to_path_buf()),
        _ => find_cli(),
    }
}

/// PATH der Kind-Umgebung: aus dem Finder gestartete Apps haben nur einen minimalen PATH,
/// MCP-Server (node, uv …) und die CLI selbst brauchen aber die üblichen Verzeichnisse.
fn child_path(cli: &Path) -> OsString {
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    let mut extra: Vec<PathBuf> = cli.parent().map(Path::to_path_buf).into_iter().collect();
    if let Some(home) = dirs::home_dir() {
        extra.push(home.join(".local").join("bin"));
    }
    if !cfg!(windows) {
        extra.extend(["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin"].map(PathBuf::from));
    }
    for dir in extra {
        if !dirs.contains(&dir) {
            dirs.push(dir);
        }
    }
    std::env::join_paths(dirs).unwrap_or_default()
}

/// Windows: `claude` in einem neuen Konsolenfenster (`cmd /c start "" "<cli>"`; cmd selbst
/// bleibt unsichtbar, Pfade mit `"` gibt es unter Windows nicht).
#[cfg(windows)]
fn open_console_windows(cli: &Path) -> bool {
    use std::os::windows::process::CommandExt;
    let mut cmd = Command::new("cmd");
    cmd.raw_arg(format!("/c start \"\" \"{}\"", cli.display()));
    for var in REMOVED_ENV {
        cmd.env_remove(var);
    }
    cmd.env("PATH", child_path(cli));
    child_process::hide_console(&mut cmd);
    cmd.spawn().is_ok()
}

#[cfg(not(windows))]
fn open_console_windows(_cli: &Path) -> bool {
    false
}

/// Kommandozeile der CLI. Der Chat ist hart auf die mslicer-ai-MCP-Werkzeuge begrenzt:
/// - `--tools ""` schaltet alle eingebauten Werkzeuge ab (Bash, Edit, Read, WebFetch, Agent …),
/// - `--disallowedTools` sperrt sie zusätzlich per Deny-Regel,
/// - `--permission-mode dontAsk` lehnt alles ab, was nicht vorab erlaubt ist (keine Rückfrage,
///   die im stream-json-Modus ohnehin niemand beantworten könnte; nie bypass/acceptEdits),
/// - `--setting-sources ""` ignoriert Nutzer-/Projekt-/lokale Settings (deren allow-Regeln,
///   Hooks, Plugins, `defaultMode`),
/// - `--strict-mcp-config --mcp-config` lädt genau den Server `orsa`, keine anderen.
///
/// Ohne Setting-Quelle `project` lädt die CLI die CLAUDE.md des Arbeitsverzeichnisses nicht
/// zuverlässig (die Doku nennt nur, dass Projekt-Regeln und CLAUDE.local.md dann entfallen);
/// deshalb wird `<cwd>/CLAUDE.md`, falls vorhanden, per `--append-system-prompt-file`
/// mitgegeben. Da auch `~/.claude/settings.json` nicht gelesen wird, kommt das Modell über
/// `--model` (siehe [`default_model`]).
fn build_command(
    cli: &Path,
    cwd: &Path,
    resume: Option<&str>,
    mcp_config: &str,
    model: Option<&str>,
) -> Command {
    let mut cmd = Command::new(cli);
    cmd.args([
        "-p",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
        "--include-partial-messages",
        "--tools",
        "",
        "--disallowedTools",
        DENIED_TOOLS,
        "--allowedTools",
        ALLOWED_TOOLS,
        "--permission-mode",
        "dontAsk",
        "--setting-sources",
        "",
        "--strict-mcp-config",
        "--mcp-config",
        mcp_config,
    ]);
    if let Some(prompt) = system_prompt_file(cwd) {
        cmd.arg("--append-system-prompt-file").arg(prompt);
    }
    if let Some(model) = model.map(str::trim).filter(|m| !m.is_empty()) {
        cmd.args(["--model", model]);
    }
    if let Some(id) = resume {
        cmd.args(["--resume", id]);
    }
    for var in REMOVED_ENV {
        cmd.env_remove(var);
    }
    if let Ok(dir) = crate::system::config_dir_path() {
        cmd.env(CONFIG_DIR_ENV, dir);
    }
    cmd.env("PATH", child_path(cli))
        .env("MSLICER_LIVE_CLIENT", crate::system::live::CHAT_CLIENT_PREFIX)
        .current_dir(cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    child_process::hide_console(&mut cmd);
    cmd
}

/// Leitfaden für den eingebauten Chat im mslicer-ai-Repo (zusätzlich zu `CLAUDE.md`).
const CHAT_PROMPT: &str = "prompts/chat.md";

/// ORSA: Sprachvorgabe für alle Antworten – Sprache der Oberfläche. Deckt auch kurze
/// Ereignismeldungen der App ab („Vorschlag verworfen“, Antworten auf Rückfragen) und
/// Werkzeugergebnisse mit englischen Feldnamen, die sonst die Antwortsprache kippen lassen.
pub(crate) fn language_instruction(language: crate::i18n::Language) -> &'static str {
    match language {
        crate::i18n::Language::German => {
            "## Sprache\n\nAntworte immer auf Deutsch – das ist die Sprache der ORSA-Oberfläche. Das gilt auch \
             für kurze Meldungen der App (z. B. „Vorschlag verworfen“, „Lage übernommen“, Antworten auf \
             Rückfragen) und nach Werkzeugergebnissen mit englischen Feldnamen. Werkzeug- und Feldnamen \
             nicht übersetzen."
        }
        crate::i18n::Language::English => {
            "## Language\n\nAlways reply in English – the language of the ORSA interface. This also applies \
             to short app event messages (e.g. \"Suggestion discarded\", answers to questions) and after \
             tool results."
        }
    }
}

/// Zusätzlicher Systemprompt: `CLAUDE.md` und `prompts/chat.md` des Arbeitsverzeichnisses und
/// die Sprachvorgabe ([`language_instruction`], Sprache der Oberfläche) zusammen in einer Datei
/// im Temp-Verzeichnis (die CLI nimmt die Option nur einmal).
fn system_prompt_file(cwd: &Path) -> Option<PathBuf> {
    let parts: Vec<PathBuf> = [cwd.join("CLAUDE.md"), cwd.join(CHAT_PROMPT)]
        .into_iter()
        .filter(|p| p.is_file())
        .collect();
    let mut text = String::new();
    for part in &parts {
        match std::fs::read_to_string(part) {
            Ok(t) => {
                text.push_str(t.trim_end());
                text.push_str("\n\n");
            }
            Err(err) => warn!("{}: {err}", part.display()),
        }
    }
    text.push_str(language_instruction(crate::i18n::language()));
    text.push('\n');
    // Name nach Inhalt: gleichzeitige Starts (Tests) überschreiben sich nicht gegenseitig
    let hash = {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        text.hash(&mut h);
        h.finish()
    };
    let path = std::env::temp_dir()
        .join(format!("orsa-chat-{}", std::process::id()))
        .join(format!("system-prompt-{hash:016x}.md"));
    let written = std::fs::create_dir_all(path.parent().unwrap())
        .and_then(|()| std::fs::write(&path, text));
    match written {
        Ok(()) => Some(path),
        Err(err) => {
            warn!("Writing system prompt: {err}");
            parts.into_iter().next()
        }
    }
}

/// Ergebnis von `claude auth status --json` (CLI 2.1: `loggedIn`, `authMethod` = `claude.ai`,
/// `oauth_token`, `api_key`, `api_key_helper`, `third_party` oder `none`, ggf. `apiKeySource`).
/// `None`, wenn die Ausgabe kein solches JSON ist (ältere CLI ohne `auth status`).
fn parse_auth_status(json: &str) -> Option<Auth> {
    let v: Value = serde_json::from_str(json.trim()).ok()?;
    if !v.get("loggedIn")?.as_bool()? {
        return Some(Auth::NotLoggedIn);
    }
    let method = str_field(&v, "authMethod").unwrap_or_default();
    Some(match method.as_str() {
        "claude.ai" | "oauth_token" => Auth::Subscription,
        "third_party" => Auth::ApiKey("third-party provider".into()),
        "api_key" | "api_key_helper" => Auth::ApiKey(str_field(&v, "apiKeySource").unwrap_or(method)),
        _ => Auth::Unknown,
    })
}

/// Ergebnis der Anmeldeprüfung (Hintergrund-Thread → [`AssistantChat::poll`]).
struct AuthCheck {
    auth: Auth,
    /// `auth status` lieferte kein auswertbares JSON (ältere CLI)
    unsupported: bool,
    /// Anmeldung abgelaufen (Textausgabe „Login: Expired“)
    expired: bool,
    /// `claude --version`, nur bei der ersten Prüfung
    version: Option<String>,
    /// Technischer Text für „Technische Details“
    detail: String,
}

/// Führt `cli args…` mit der Umgebung des Chat-Prozesses aus (höchstens
/// [`AUTH_CHECK_TIMEOUT`]); liefert stdout und stderr.
fn run_cli(cli: &Path, args: &[&str]) -> Result<(String, String), String> {
    let mut cmd = Command::new(cli);
    cmd.args(args);
    for var in REMOVED_ENV {
        cmd.env_remove(var);
    }
    cmd.env("PATH", child_path(cli))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    child_process::hide_console(&mut cmd);
    let mut child = cmd.spawn().map_err(|err| err.to_string())?;
    let _tree = child_process::ProcessTree::adopt(&child);
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if start.elapsed() < AUTH_CHECK_TIMEOUT => {
                thread::sleep(Duration::from_millis(30))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("claude {}: timeout", args.join(" ")));
            }
        }
    }
    let (mut out, mut err) = (String::new(), String::new());
    if let Some(mut stdout) = child.stdout.take() {
        let _ = stdout.read_to_string(&mut out);
    }
    if let Some(mut stderr) = child.stderr.take() {
        let _ = stderr.read_to_string(&mut err);
    }
    Ok((out, err))
}

/// Liest den Anmeldestatus: `claude auth status --json` (kostenlos, keine Anfrage an das
/// Modell, startet keine Anmeldung); ist die CLI nicht angemeldet, zusätzlich die Textausgabe
/// (sie nennt eine abgelaufene Anmeldung). Bei der ersten Prüfung auch `claude --version`.
fn run_auth_status(cli: &Path, want_version: bool) -> AuthCheck {
    let version = want_version
        .then(|| run_cli(cli, &["--version"]).ok())
        .flatten()
        .map(|(out, _)| out.trim().trim_end_matches("(Claude Code)").trim().to_string())
        .filter(|v| !v.is_empty());
    let (out, err) = match run_cli(cli, &["auth", "status", "--json"]) {
        Ok(output) => output,
        Err(err) => {
            return AuthCheck {
                auth: Auth::Unknown,
                unsupported: false,
                expired: false,
                version,
                detail: err,
            };
        }
    };
    let parsed = parse_auth_status(&out);
    let mut detail = format!("$ claude auth status --json\n{}\n{}", out.trim(), err.trim());
    let mut expired = false;
    if parsed == Some(Auth::NotLoggedIn)
        && let Ok((text, _)) = run_cli(cli, &["auth", "status", "--text"])
    {
        expired = text.to_ascii_lowercase().contains("expired");
        detail = format!("$ claude auth status --text\n{}\n\n{detail}", text.trim());
    }
    AuthCheck {
        auth: parsed.clone().unwrap_or(Auth::Unknown),
        unsupported: parsed.is_none(),
        expired,
        version,
        detail: truncate(detail.trim(), 2000),
    }
}

/// Laufende Anmeldung `claude auth login --claudeai` (öffnet selbst den Browser und wartet auf
/// die Rückmeldung der Anmeldeseite).
struct Login {
    child: Child,
    /// offen halten, damit die CLI nicht auf das Ende der Eingabe reagiert
    _stdin: Option<ChildStdin>,
    /// beendet beim Verwerfen auch Enkel (Windows: node hinter `claude.cmd`)
    _tree: child_process::ProcessTree,
    output: Arc<Mutex<String>>,
}

/// Verbindungszustand für Kopf und Verbinden-Karte.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Connection {
    /// Prüfung läuft bzw. steht noch aus
    Checking,
    /// Claude Code nicht gefunden
    Missing,
    /// Nicht angemeldet bzw. Anmeldung abgelaufen
    SignedOut { expired: bool },
    /// Angemeldet, aber über einen API-Schlüssel (Quelle)
    ApiKey(String),
    /// Angemeldet über das Abo
    Connected,
    /// Anmeldung unklar (ältere CLI) – der erste Zug zeigt es
    Unknown,
}

impl Connection {
    /// Zustände 1–3: Verbinden-Karte statt Leerzustand, Eingabe gesperrt.
    pub fn needs_setup(&self) -> bool {
        matches!(self, Self::Missing | Self::SignedOut { .. } | Self::ApiKey(_))
    }
}

/// Installationsseite von Claude Code.
pub const INSTALL_URL: &str = "https://docs.anthropic.com/en/docs/claude-code/setup";

/// Standardmodell des Chats: das Feld `model` aus `~/.claude/settings.json` (nur dieses Feld
/// wird gelesen), sonst `None` (Standard der CLI).
pub fn default_model() -> Option<String> {
    let text = std::fs::read_to_string(dirs::home_dir()?.join(".claude/settings.json")).ok()?;
    model_from_settings(&text)
}

fn model_from_settings(text: &str) -> Option<String> {
    let settings = serde_json::from_str::<Value>(text).ok()?;
    let model = settings.get("model")?.as_str()?.trim();
    (!model.is_empty()).then(|| model.to_string())
}

/// MCP-Konfiguration für `--mcp-config` mit genau dem Server `orsa`: Eintrag aus
/// `~/.claude.json` (Projekt-Scope für `cwd` vor Nutzer-Scope, `orsa` vor dem früheren
/// `mslicer-ai`), sonst [`mcp_binary`] mit `MSLICER_LIVE=1`. `MSLICER_LIVE_CLIENT` und
/// `ORSA_CONFIG_DIR` (Konfigurationsordner von ORSA) werden immer gesetzt.
fn mcp_config(cwd: &Path) -> String {
    let registered = dirs::home_dir()
        .and_then(|home| std::fs::read_to_string(home.join(".claude.json")).ok())
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|cfg| registered_server(&cfg, cwd));
    mcp_config_from(registered, cwd, crate::system::config_dir_path().ok().as_deref())
}

fn registered_server(cfg: &Value, cwd: &Path) -> Option<Value> {
    let project = cfg
        .get("projects")
        .and_then(|p| p.get(&*cwd.to_string_lossy()))
        .and_then(|p| p.get("mcpServers"));
    let user = cfg.get("mcpServers");
    [MCP_SERVER, LEGACY_MCP_SERVER]
        .iter()
        .flat_map(|name| [project, user].map(|scope| scope.and_then(|s| s.get(name))))
        .flatten()
        .find(|s| s.is_object())
        .cloned()
        .map(upgrade_legacy_command)
}

/// Zeigt ein (alter) Eintrag auf `…/mslicer-mcp` und liegt daneben schon `orsa-mcp`, wird das
/// neue Binary genommen (das alte baut niemand mehr).
fn upgrade_legacy_command(mut server: Value) -> Value {
    let renamed = (server.get("command").and_then(Value::as_str))
        .map(Path::new)
        .filter(|cmd| cmd.file_stem().is_some_and(|n| n == LEGACY_MCP_BINARY))
        .map(|cmd| cmd.with_file_name(MCP_BINARY).with_extension(cmd.extension().unwrap_or_default()))
        .filter(|cmd| cmd.is_file());
    if let Some(cmd) = renamed {
        server["command"] = json!(cmd);
    }
    server
}

/// MCP-Server, wenn er nicht in `~/.claude.json` registriert ist: `cwd/target/release/orsa-mcp`,
/// sonst `orsa-mcp` neben der App (z. B. im Bundle unter `Contents/MacOS`); gibt es keins,
/// der Pfad im cwd (die CLI meldet den Fehler dann).
fn mcp_binary(cwd: &Path) -> PathBuf {
    mcp_binary_for(cwd, std::env::current_exe().ok().as_deref())
}

fn mcp_binary_for(cwd: &Path, exe: Option<&Path>) -> PathBuf {
    let in_cwd = cwd.join("target").join("release").join(mcp_binary_file(EXE_SUFFIX));
    let beside_app = exe.and_then(AppLayout::of).map(|app| app.mcp_binary);
    [Some(in_cwd.clone()), beside_app]
        .into_iter()
        .flatten()
        .find(|p| p.is_file())
        .unwrap_or(in_cwd)
}

/// Ordner der mitgelieferten Assistenten-Dateien (siehe [`AppLayout`]) und Name ihrer Kopie im
/// Konfigurationsordner.
const BUNDLED_MCP_DIR: &str = "orsa-mcp";

/// Dateiname des MCP-Binaries (`orsa-mcp`, unter Windows `orsa-mcp.exe`).
fn mcp_binary_file(exe_suffix: &str) -> String {
    format!("{MCP_BINARY}{exe_suffix}")
}

/// Wo eine ausgelieferte App ihre Assistenten-Dateien und den MCP-Server mitbringt – die eine
/// Stelle mit dem Layout je Plattform:
/// - macOS-Bundle: `ORSA.app/Contents/Resources/orsa-mcp/` und `ORSA.app/Contents/MacOS/orsa-mcp`
///   (neben `Contents/MacOS/orsa`),
/// - Windows (ZIP): `orsa-mcp\` und `orsa-mcp.exe` neben `orsa.exe` (der Name der App-exe
///   spielt keine Rolle).
struct AppLayout {
    /// Assistenten-Dateien (CLAUDE.md, `prompts/chat.md`, Lizenz)
    resources: PathBuf,
    /// MCP-Server-Binary
    mcp_binary: PathBuf,
}

impl AppLayout {
    fn of(exe: &Path) -> Option<Self> {
        Self::for_platform(exe, cfg!(target_os = "macos"), EXE_SUFFIX)
    }

    fn for_platform(exe: &Path, mac_bundle: bool, exe_suffix: &str) -> Option<Self> {
        let dir = exe.parent()?;
        let resources = match mac_bundle {
            true => dir.parent()?.join("Resources").join(BUNDLED_MCP_DIR),
            false => dir.join(BUNDLED_MCP_DIR),
        };
        let mcp_binary = dir.join(mcp_binary_file(exe_suffix));
        Some(Self { resources, mcp_binary })
    }
}

/// Arbeitsverzeichnis des Chats, wenn `assistant_cwd` nicht gesetzt ist (in dieser Reihenfolge):
/// 1. `$ORSA_MCP_DIR`,
/// 2. das MCP-Repo neben der App (ein übergeordneter Ordner der App enthält `orsa-mcp/`,
///    `orsa-ai/` oder `mslicer-ai/` mit CLAUDE.md bzw. `prompts/chat.md`; Entwickler-Checkout),
/// 3. die mitgelieferten Assistenten-Dateien ([`AppLayout`]: `Contents/Resources/orsa-mcp`,
///    unter Windows `orsa-mcp\` neben der exe) – nie direkt: das signierte Bundle bzw. der
///    Programmordner darf sich nicht ändern, Claude Code kann aber im Arbeitsverzeichnis
///    schreiben. Sie werden nach `<Konfigurationsordner>/orsa-mcp` kopiert (nur geänderte
///    Dateien; die Kopie gehört der App) und die Kopie ist das Arbeitsverzeichnis,
/// 4. der Konfigurationsordner (auch wenn das Kopieren scheitert), sonst das Temp-Verzeichnis.
pub fn default_cwd() -> PathBuf {
    static CWD: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    CWD.get_or_init(|| {
        let env = std::env::var_os(MCP_DIR_ENV).filter(|d| !d.is_empty()).map(PathBuf::from);
        let exe = std::env::current_exe().ok();
        let config = crate::system::config_dir().ok().map(|(dir, _)| dir);
        resolve_cwd(env, exe.as_deref(), config).unwrap_or_else(std::env::temp_dir)
    })
    .clone()
}

/// [`default_cwd`] ohne Umgebung: `env` = `$ORSA_MCP_DIR`, `config` = Konfigurationsordner.
fn resolve_cwd(env: Option<PathBuf>, exe: Option<&Path>, config: Option<PathBuf>) -> Option<PathBuf> {
    if env.is_some() {
        return env;
    }
    if let Some(dir) = exe.and_then(mcp_dir_near) {
        return Some(dir);
    }
    let config = config?;
    let Some(bundled) = exe.and_then(bundled_mcp_dir) else {
        return Some(config);
    };
    let copy = config.join(BUNDLED_MCP_DIR);
    match sync_dir(&bundled, &copy) {
        Ok(written) => {
            if written > 0 {
                info!("Assistant files: {written} updated in `{}` from the app bundle", copy.display());
            }
            Some(copy)
        }
        Err(err) => {
            warn!(
                "Copying assistant files from `{}` to `{}` failed: {err:#}; using `{}`",
                bundled.display(),
                copy.display(),
                config.display()
            );
            Some(config)
        }
    }
}

/// MCP-Repo in einem übergeordneten Ordner der App (Entwickler-Checkout). Die mitgelieferten
/// Assistenten-Dateien zählen nicht (unter Windows liegt `orsa-mcp\` direkt neben der exe):
/// sie werden kopiert, siehe [`default_cwd`].
fn mcp_dir_near(exe: &Path) -> Option<PathBuf> {
    let bundled = AppLayout::of(exe).map(|app| app.resources);
    exe.ancestors().skip(1).find_map(|dir| {
        (MCP_DIR_NAMES.iter())
            .map(|name| dir.join(name))
            .filter(|d| bundled.as_ref() != Some(d))
            .find(|d| has_assistant_files(d))
    })
}

fn has_assistant_files(dir: &Path) -> bool {
    dir.join("CLAUDE.md").is_file() || dir.join(CHAT_PROMPT).is_file()
}

/// Mitgelieferte Assistenten-Dateien ([`AppLayout::resources`]), wenn dort CLAUDE.md bzw.
/// `prompts/chat.md` liegt.
fn bundled_mcp_dir(exe: &Path) -> Option<PathBuf> {
    let dir = AppLayout::of(exe)?.resources;
    has_assistant_files(&dir).then_some(dir)
}

/// Kopiert die Dateien unter `from` rekursiv nach `to`; eine Datei wird nur geschrieben, wenn sie
/// fehlt oder ihr Inhalt abweicht (Änderungen in der Kopie werden dabei überschrieben). Andere
/// Dateien in `to` bleiben. Liefert die Zahl der geschriebenen Dateien.
fn sync_dir(from: &Path, to: &Path) -> anyhow::Result<usize> {
    use anyhow::Context;
    std::fs::create_dir_all(to).with_context(|| format!("Creating {}", to.display()))?;
    let mut written = 0;
    let entries = std::fs::read_dir(from).with_context(|| format!("Reading {}", from.display()))?;
    for entry in entries {
        let entry = entry?;
        let (src, dst) = (entry.path(), to.join(entry.file_name()));
        if entry.file_type()?.is_dir() {
            written += sync_dir(&src, &dst)?;
            continue;
        }
        let bytes = std::fs::read(&src).with_context(|| format!("Reading {}", src.display()))?;
        if std::fs::read(&dst).is_ok_and(|old| old == bytes) {
            continue;
        }
        std::fs::write(&dst, &bytes).with_context(|| format!("Writing {}", dst.display()))?;
        written += 1;
    }
    Ok(written)
}

/// Wie [`mcp_config`]; `config_dir` (Konfigurationsordner von ORSA) geht als `ORSA_CONFIG_DIR`
/// in die Umgebung des Servers und ersetzt einen dort eingetragenen Wert.
fn mcp_config_from(registered: Option<Value>, cwd: &Path, config_dir: Option<&Path>) -> String {
    let mut server = registered.unwrap_or_else(|| {
        json!({
            "type": "stdio",
            "command": mcp_binary(cwd),
            "args": [],
            "env": {"MSLICER_LIVE": "1"},
        })
    });
    if let Some(obj) = server.as_object_mut() {
        let env = obj.entry("env").or_insert_with(|| json!({}));
        if let Some(env) = env.as_object_mut() {
            env.insert(
                "MSLICER_LIVE_CLIENT".into(),
                json!(crate::system::live::CHAT_CLIENT_PREFIX),
            );
            if let Some(dir) = config_dir {
                env.insert(CONFIG_DIR_ENV.into(), json!(dir));
            }
        }
    }
    json!({"mcpServers": {MCP_SERVER: server}}).to_string()
}

#[cfg(test)]
fn user_line(text: &str) -> String {
    user_message(vec![json!({"type": "text", "text": text})])
}

/// Nutzernachricht mit beliebigen Inhaltsblöcken (Text, `document`, `image`).
fn user_message(content: Vec<Value>) -> String {
    json!({
        "type": "user",
        "message": {"role": "user", "content": content},
    })
    .to_string()
}

/// ORSA: Ereignis der App (z. B. „Lage übernommen“) während eines laufenden Zuges. Die CLI nimmt
/// die Nachricht an der nächsten Werkzeugrunde in den Zug auf; endet der Zug vorher, folgt ein
/// eigener Zug dafür. `uuid` findet sich im `user_message_uuids` des Ergebnisses wieder.
fn event_line(text: &str, uuid: &str) -> String {
    json!({
        "type": "user",
        "message": {"role": "user", "content": [{"type": "text", "text": text}]},
        "uuid": uuid,
        "priority": "next",
    })
    .to_string()
}

/// Zufällige UUID (Version 4) für Ereignis-Nachrichten.
fn new_uuid() -> String {
    let n = (rand::random::<u128>() & !(0xf << 76) & !(0x3 << 62)) | (0x4 << 76) | (0x2 << 62);
    let h = format!("{n:032x}");
    format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..])
}

/// Interrupt; `cancel_queued` (Fähigkeit `interrupt_cancel_queued_v1`, ältere CLIs übergehen
/// das Feld) verwirft auch wartende Nachrichten – sonst liefe nach „Stopp“ ein neuer Zug für ein
/// eben gemeldetes Ereignis an. Solche Ereignisse gehen mit der nächsten Nachricht mit.
fn interrupt_line(request_id: &str) -> String {
    json!({
        "type": "control_request",
        "request_id": request_id,
        "request": {"subtype": "interrupt", "cancel_queued": true},
    })
    .to_string()
}

/// ORSA: Ereignis, das während eines Zuges an Claude ging (siehe [`AssistantChat::notify`]).
#[derive(Clone, Debug)]
struct QueuedEvent {
    uuid: String,
    text: String,
    /// steht schon als eigene Nachricht im Verlauf (eigener Zug dafür)
    shown: bool,
}

/// Wie [`AssistantChat::notify`] ein Ereignis an Claude gebracht hat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Notified {
    /// Als neue Nachricht gesendet (Claude war frei; steht als eigene Blase im Verlauf)
    Sent,
    /// In den laufenden Zug geschrieben: Claude sieht es beim nächsten Werkzeugaufruf
    Queued,
    /// Geht mit der nächsten Nachricht mit (Abbruch läuft bzw. kein Prozess)
    Deferred,
}

// ---------------------------------------------------------------------------------------------
// AssistantChat
// ---------------------------------------------------------------------------------------------

enum Msg {
    Events(Vec<CliEvent>),
    Eof,
}

struct Proc {
    child: Child,
    /// Beendet beim Verwerfen auch Enkel (Windows: node hinter `claude.cmd`, MCP-Server)
    _tree: child_process::ProcessTree,
    stdin: Option<ChildStdin>,
    stderr: Arc<Mutex<String>>,
    stderr_thread: Option<thread::JoinHandle<()>>,
    resumed: bool,
    got_init: bool,
}

impl Proc {
    fn write_line(&mut self, line: &str) -> std::io::Result<()> {
        let stdin = (self.stdin.as_mut()).ok_or(std::io::ErrorKind::BrokenPipe)?;
        stdin.write_all(line.as_bytes())?;
        stdin.write_all(b"\n")?;
        stdin.flush()
    }

    fn kill(mut self) -> Option<i32> {
        drop(self.stdin.take());
        if let Ok(Some(status)) = self.child.try_wait() {
            return status.code();
        }
        let _ = self.child.kill();
        self.child.wait().ok().and_then(|s| s.code())
    }
}

pub struct AssistantChat {
    entries: Vec<ChatEntry>,
    status: ChatStatus,
    auth: Auth,
    session_id: Option<String>,

    configured_cli: Option<PathBuf>,
    configured_cwd: Option<PathBuf>,
    /// Modell aus den Einstellungen (`None` = Standard der CLI).
    configured_model: Option<String>,
    /// Modell laut Init-Nachricht des laufenden Prozesses.
    running_model: Option<String>,
    cli: Option<PathBuf>,

    proc: Option<Proc>,
    /// Prozess-Generation; Nachrichten älterer Prozesse werden verworfen.
    generation: u64,
    tx: Sender<(u64, Msg)>,
    rx: Receiver<(u64, Msg)>,

    // Zustand des laufenden Zuges
    turn_started: Instant,
    current_message: Option<String>,
    streamed_messages: HashSet<String>,
    text_open: bool,
    /// Ein Denkblock (`thinking`/`redacted_thinking`) läuft: dessen Inhalt erscheint nie im Chat,
    /// auch nicht, falls er als `text_delta` käme.
    in_thinking: bool,
    turn_error: Option<ChatError>,
    /// Nachricht (fertige stream-json-Zeile), die vor der Init-Nachricht geschickt wurde (für
    /// Neustart ohne `--resume`).
    pending: Option<String>,
    /// ORSA: Ereignisse der App, die während eines Zuges an die CLI gingen und noch nicht als
    /// aufgenommen gemeldet sind
    queued_events: Vec<QueuedEvent>,
    /// ORSA: Ereignisse, die Claude noch nicht erreicht haben (Abbruch, Prozessende) – gehen der
    /// nächsten Nachricht voran
    deferred_events: Vec<String>,
    /// Ein Interrupt-Beleg hat die verworfenen Ereignisse schon genannt
    cancel_receipt: bool,
    /// ORSA: Wie die letzte Lage-Vorschau entschieden wurde (`true` übernommen, `false`
    /// verworfen); `None`, solange eine Vorschau offen ist oder nichts bekannt ist
    preview_outcome: Option<bool>,
    cancel_deadline: Option<Instant>,
    next_request: u64,

    /// Token des Projekts, mit dem zuletzt abgeglichen wurde (siehe [`process`]).
    synced_token: Option<u64>,

    /// ORSA: Systemzeilen (Index in `entries`), die zu einem Verlaufsschritt gehören
    /// ([`crate::core::history::History::last_step`]) – zurückgenommen wird die Zeile gekennzeichnet.
    steps: HashMap<usize, u64>,

    /// Laufende Anmeldeprüfung (`claude auth status`); nie zwei gleichzeitig
    auth_rx: Option<Receiver<AuthCheck>>,
    /// Anmeldung wurde für die aktuelle CLI schon geprüft
    auth_checked: bool,
    /// Ende der letzten Anmeldeprüfung
    auth_checked_at: Option<Instant>,
    /// `auth status` liefert kein JSON (ältere CLI) → kein Nachprüfen, Senden bleibt möglich
    auth_unsupported: bool,
    auth_expired: bool,
    cli_version: Option<String>,
    /// Technischer Text der letzten Anmeldeprüfung
    auth_detail: String,
    login: Option<Login>,
    /// `claude auth login` ließ sich nicht starten oder endete mit Fehler
    login_failed: bool,
    /// Aktionen angeklickter Antwortoptionen, die [`process`] ausführt
    tip_actions: Vec<TipAction>,
    /// Rückfragen ohne gemerkten Szenen-Stand vorhanden ([`Self::bind_tip_scene`])
    unbound_tips: bool,
}

#[allow(dead_code)] // mslicer-ai: Teile der API nutzt erst die Chat-Oberfläche
impl AssistantChat {
    pub fn new(
        cli: Option<PathBuf>,
        cwd: Option<PathBuf>,
        model: Option<String>,
        session_id: Option<String>,
    ) -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            entries: Vec::new(),
            status: ChatStatus::Idle,
            auth: Auth::Unknown,
            session_id,
            cli: resolve_cli(cli.as_deref()),
            configured_cli: cli,
            configured_cwd: cwd,
            configured_model: model,
            running_model: None,
            proc: None,
            generation: 0,
            tx,
            rx,
            turn_started: Instant::now(),
            current_message: None,
            streamed_messages: HashSet::new(),
            text_open: false,
            in_thinking: false,
            turn_error: None,
            pending: None,
            queued_events: Vec::new(),
            deferred_events: Vec::new(),
            cancel_receipt: false,
            preview_outcome: None,
            cancel_deadline: None,
            next_request: 0,
            synced_token: None,
            steps: HashMap::new(),
            auth_rx: None,
            auth_checked: false,
            auth_checked_at: None,
            auth_unsupported: false,
            auth_expired: false,
            cli_version: None,
            auth_detail: String::new(),
            login: None,
            login_failed: false,
            tip_actions: Vec::new(),
            unbound_tips: false,
        }
    }

    // --- Abfragen ---

    pub fn entries(&self) -> &[ChatEntry] {
        &self.entries
    }

    pub fn status(&self) -> &ChatStatus {
        &self.status
    }

    pub fn auth(&self) -> &Auth {
        &self.auth
    }

    /// Läuft gerade eine Anmeldeprüfung?
    pub fn auth_checking(&self) -> bool {
        self.auth_rx.is_some()
    }

    /// Wurde die Anmeldung für die aktuelle CLI schon (mindestens einmal) geprüft?
    pub fn auth_checked(&self) -> bool {
        self.auth_checked
    }

    /// Zeit seit dem Ende der letzten Anmeldeprüfung.
    pub fn since_auth_check(&self) -> Option<Duration> {
        self.auth_checked_at.map(|t| t.elapsed())
    }

    /// Lässt sich die Anmeldung ohne Zug prüfen (`claude auth status`)?
    pub fn auth_checkable(&self) -> bool {
        !self.auth_unsupported
    }

    /// Version der CLI (`claude --version`), sobald geprüft.
    pub fn cli_version(&self) -> Option<&str> {
        self.cli_version.as_deref()
    }

    /// Technischer Text zur Anmeldung (Ausgabe von `claude auth status` bzw. der Anmeldung).
    pub fn auth_detail(&self) -> String {
        let login = self.login.as_ref().map(|l| l.output.lock().trim().to_string());
        match login.filter(|l| !l.is_empty()) {
            Some(login) => format!("$ claude auth login --claudeai\n{login}\n\n{}", self.auth_detail),
            None => self.auth_detail.clone(),
        }
    }

    pub fn connection(&self) -> Connection {
        if self.cli.is_none() {
            return Connection::Missing;
        }
        match (&self.status, &self.auth) {
            (ChatStatus::Error(ChatError::CliMissing), _) => Connection::Missing,
            (ChatStatus::Error(ChatError::NotLoggedIn(_)), _) | (_, Auth::NotLoggedIn) => {
                Connection::SignedOut {
                    expired: self.auth_expired,
                }
            }
            (ChatStatus::Error(ChatError::ApiKeyBilling(source)), _) | (_, Auth::ApiKey(source)) => {
                Connection::ApiKey(source.clone())
            }
            (_, Auth::Subscription) => Connection::Connected,
            (_, Auth::Unknown) if self.auth_rx.is_some() || !self.auth_checked => {
                Connection::Checking
            }
            (_, Auth::Unknown) => Connection::Unknown,
        }
    }

    /// Darf das Eingabefeld senden? Nicht in den Zuständen 1–3 – außer die CLI kann die
    /// Anmeldung nicht ohne Zug melden (dann zeigt erst der nächste Zug, ob es geht).
    pub fn can_send(&self) -> bool {
        self.cli.is_some() && (!self.connection().needs_setup() || self.auth_unsupported)
    }

    /// Läuft `claude auth login`?
    pub fn login_running(&self) -> bool {
        self.login.is_some()
    }

    /// Anmeldung im Browser ließ sich nicht starten oder schlug fehl (→ Terminal).
    pub fn login_failed(&self) -> bool {
        self.login_failed
    }

    /// Adresse der Anmeldeseite, falls die CLI sie ausgegeben hat („If the browser didn't
    /// open, visit: …“).
    pub fn login_url(&self) -> Option<String> {
        let login = self.login.as_ref()?;
        let output = login.output.lock();
        (output.split_whitespace())
            .find(|w| w.starts_with("https://"))
            .map(str::to_string)
    }

    /// CLI gefunden.
    pub fn available(&self) -> bool {
        self.cli.is_some()
    }

    pub fn cli_path(&self) -> Option<&Path> {
        self.cli.as_deref()
    }

    pub fn session_id(&self) -> Option<&str> {
        self.session_id.as_deref()
    }

    pub fn is_busy(&self) -> bool {
        matches!(
            self.status,
            ChatStatus::Starting | ChatStatus::Working { .. }
        )
    }

    /// Modell für die Anzeige: das tatsächlich laufende (Init-Nachricht), sonst das
    /// eingestellte; `None` = Standard der CLI.
    pub fn model(&self) -> Option<&str> {
        (self.running_model.as_deref()).or(self.configured_model.as_deref())
    }

    pub fn working_dir(&self) -> PathBuf {
        (self.configured_cwd.clone()).unwrap_or_else(default_cwd)
    }

    // --- Aktionen ---

    /// Startet `claude auth status` im Hintergrund (nie zwei gleichzeitig); das Ergebnis
    /// übernimmt [`Self::poll`]. Fehlt die CLI, wird sie erneut gesucht (nach Installation).
    pub fn check_auth(&mut self) {
        if self.auth_rx.is_some() {
            return;
        }
        if self.cli.is_none() {
            self.cli = resolve_cli(self.configured_cli.as_deref());
        }
        self.auth_checked = true;
        let Some(cli) = self.cli.clone() else {
            self.auth_checked_at = Some(Instant::now());
            return;
        };
        if self.status == ChatStatus::Error(ChatError::CliMissing) {
            self.status = ChatStatus::Idle;
        }
        let want_version = self.cli_version.is_none();
        let (tx, rx) = mpsc::channel();
        self.auth_rx = Some(rx);
        thread::spawn(move || {
            let _ = tx.send(run_auth_status(&cli, want_version));
        });
    }

    /// Startet die Anmeldung mit dem Claude-Abo (`claude auth login --claudeai`); die CLI
    /// öffnet den Browser selbst. `false`, wenn das nicht ging (→ Terminal mit `claude`).
    pub fn start_login(&mut self) -> bool {
        if self.login.is_some() {
            return true;
        }
        let Some(cli) = self.cli.clone() else {
            return false;
        };
        let mut cmd = Command::new(&cli);
        cmd.args(["auth", "login", "--claudeai"]);
        for var in REMOVED_ENV {
            cmd.env_remove(var);
        }
        cmd.env("PATH", child_path(&cli))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        child_process::hide_console(&mut cmd);
        let mut child = match cmd.spawn() {
            Ok(child) => child,
            Err(err) => {
                warn!("Assistant chat: `claude auth login` failed to start: {err}");
                self.login_failed = true;
                return false;
            }
        };
        info!("Assistant chat: started `claude auth login --claudeai`");
        let output = Arc::new(Mutex::new(String::new()));
        for pipe in [
            child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>),
            child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>),
        ]
        .into_iter()
        .flatten()
        {
            let output = output.clone();
            thread::spawn(move || {
                for line in BufReader::new(pipe).lines() {
                    let Ok(line) = line else { break };
                    let mut out = output.lock();
                    if out.len() < STDERR_MAX {
                        out.push_str(&line);
                        out.push('\n');
                    }
                }
            });
        }
        self.login = Some(Login {
            _stdin: child.stdin.take(),
            _tree: child_process::ProcessTree::adopt(&child),
            child,
            output,
        });
        self.login_failed = false;
        true
    }

    /// Öffnet ein Terminal mit `claude` (dort `/login`): Ersatz, wenn die Anmeldung im
    /// Browser nicht startet. macOS: Terminal.app über ein temporäres `.command`-Skript, also
    /// ohne Automatisierungs-Freigabe. Windows: neues Konsolenfenster (`start`). Sonst `false`.
    pub fn open_login_terminal(&self) -> bool {
        let cli = self.cli.clone().unwrap_or_else(|| PathBuf::from("claude"));
        if cfg!(windows) {
            return open_console_windows(&cli);
        }
        if !cfg!(target_os = "macos") {
            return false;
        }
        let quoted = format!("'{}'", cli.to_string_lossy().replace('\'', "'\\''"));
        let script = std::env::temp_dir().join("orsa-claude-login.command");
        let body = format!("#!/bin/sh\nclear\nexec {quoted}\n");
        let written = std::fs::write(&script, body).and_then(|()| {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700))?;
            }
            Ok(())
        });
        if let Err(err) = written {
            warn!("Assistant chat: login script: {err}");
            return false;
        }
        Command::new("open")
            .args(["-a", "Terminal"])
            .arg(&script)
            .spawn()
            .is_ok()
    }

    /// Schickt eine Nutzernachricht. Startet beim ersten Mal (bzw. nach Abbruch/Ende) den
    /// Kindprozess, mit `--resume`, falls eine Session-ID bekannt ist.
    pub fn send(&mut self, text: &str) -> Result<(), SendError> {
        self.send_with(text, false)
    }

    /// Wie [`Self::send`]; `via_button` markiert die Nachricht als über einen Assistenten-Knopf
    /// gesendet (nur Anzeige).
    pub fn send_with(&mut self, text: &str, via_button: bool) -> Result<(), SendError> {
        self.send_shown(text, via_button, None)
    }

    /// Wie [`Self::send_with`]; im Verlauf steht `shown` statt `text` (z. B. nur die gewählte
    /// Antwort einer Rückfrage, siehe [`ChatEntry::User`]).
    pub fn send_shown(&mut self, text: &str, via_button: bool, shown: Option<&str>) -> Result<(), SendError> {
        self.send_message(text, via_button, shown, &[])
    }

    /// ORSA: Wie [`Self::send_shown`], mit angehängten Dateien ([`chat_attachments`]): Verweise
    /// „[Datei angehängt: uploads/…]“ vor dem Text, der Inhalt als eigene Blöcke. Ohne Text
    /// genügt ein Anhang. Noch nicht zugestellte Ereignisse ([`Self::notify`]) gehen voran.
    pub fn send_message(
        &mut self,
        text: &str,
        via_button: bool,
        shown: Option<&str>,
        attachments: &[Attachment],
    ) -> Result<(), SendError> {
        let text = text.trim();
        if text.is_empty() && attachments.is_empty() {
            return Err(SendError::Empty);
        }
        if self.is_busy() {
            return Err(SendError::Busy);
        }

        let mut sent_text = text.to_owned();
        if !self.deferred_events.is_empty() {
            let events = self.deferred_events.join("\n");
            sent_text = match text.is_empty() {
                true => events,
                false => format!("{events}\n\n{text}"),
            };
        }
        let content = chat_attachments::message_content(&sent_text, attachments)
            .map_err(|err| self.fail(ChatError::Other(err.message())))?;
        let started = self.ensure_process().map_err(|err| self.fail(err))?;
        let line = user_message(content);
        let written = self.proc.as_mut().map(|p| p.write_line(&line));
        let started = match written {
            Some(Ok(())) => started,
            _ => {
                // Prozess war schon beendet (Broken Pipe) → einmal neu starten
                self.stop_process();
                self.ensure_process().map_err(|err| self.fail(err))?;
                match self.proc.as_mut().map(|p| p.write_line(&line)) {
                    Some(Ok(())) => {}
                    other => {
                        let err = other.and_then(Result::err).map(|e| e.to_string());
                        self.stop_process();
                        return Err(self.fail(ChatError::Other(err.unwrap_or_default())));
                    }
                }
                true
            }
        };

        self.deferred_events.clear();
        self.entries.push(ChatEntry::User {
            text: text.to_string(),
            via_button,
            shown: shown.map(str::trim).filter(|s| !s.is_empty() && *s != text).map(str::to_owned),
            attachments: attachments.to_vec(),
        });
        self.begin_turn();
        if started {
            self.pending = Some(line);
            self.status = ChatStatus::Starting;
        } else {
            self.status = self.working(tr!("Thinking…"));
        }
        Ok(())
    }

    /// ORSA: Meldet Claude ein Ereignis der App (Lage übernommen/verworfen, Sichtflächen gewählt)
    /// in der Sprache der Oberfläche – sofort, auch während Claude arbeitet:
    /// - frei: als neue Nachricht (eigene Blase „über Knopf“, wie bisher),
    /// - während eines Zuges: als wartende Nachricht auf stdin; die CLI nimmt sie an der
    ///   nächsten Werkzeugrunde in den Zug auf (Claude sieht sie vor seiner Schlussantwort) bzw.
    ///   startet nach dem Zug einen eigenen dafür,
    /// - während eines Abbruchs bzw. ohne Prozess: mit der nächsten Nachricht.
    pub fn notify(&mut self, text: &str) -> Result<Notified, SendError> {
        let text = text.trim();
        if text.is_empty() {
            return Err(SendError::Empty);
        }
        if !self.is_busy() {
            return self.send_with(text, true).map(|()| Notified::Sent);
        }
        if self.cancel_deadline.is_none() {
            let uuid = new_uuid();
            if let Some(Ok(())) = self.proc.as_mut().map(|p| p.write_line(&event_line(text, &uuid))) {
                info!("Assistant chat: event sent during the turn: {text}");
                self.queued_events.push(QueuedEvent { uuid, text: text.to_owned(), shown: false });
                return Ok(Notified::Queued);
            }
        }
        self.deferred_events.push(text.to_owned());
        Ok(Notified::Deferred)
    }

    /// ORSA: Entscheidung über die Lage-Vorschau merken (für Vorschläge, die danach noch
    /// „Übernehmen“ anbieten); `None`, sobald eine neue Vorschau offen ist.
    pub fn set_preview_outcome(&mut self, outcome: Option<bool>) {
        self.preview_outcome = outcome;
    }

    pub fn preview_outcome(&self) -> Option<bool> {
        self.preview_outcome
    }

    /// Bricht den laufenden Zug ab: Interrupt per Control-Request, nach kurzer Frist (oder wenn
    /// noch keine Init kam) wird der Prozess beendet; der nächste `send` setzt mit `--resume` fort.
    pub fn cancel(&mut self) {
        if !self.is_busy() {
            return;
        }
        let initialized = self.proc.as_ref().is_some_and(|p| p.got_init);
        if initialized && self.cancel_deadline.is_none() {
            self.next_request += 1;
            let id = format!("mslicer_interrupt_{}", self.next_request);
            if let Some(Ok(())) = self
                .proc
                .as_mut()
                .map(|p| p.write_line(&interrupt_line(&id)))
            {
                self.cancel_deadline = Some(Instant::now() + CANCEL_GRACE);
                self.status = self.working(tr!("Cancelling…"));
                return;
            }
        }
        self.stop_process();
        self.finish_cancel();
    }

    /// Beendet den Kindprozess (z. B. Assistent ausgeschaltet); Verlauf und Session-ID bleiben,
    /// der nächste `send` setzt mit `--resume` fort.
    pub fn shutdown(&mut self) {
        if self.proc.is_none() {
            return;
        }
        let busy = self.is_busy();
        self.stop_process();
        if busy {
            self.finish_cancel();
        }
    }

    /// Neue Unterhaltung: Prozess beenden, Verlauf und Session-ID verwerfen.
    pub fn reset(&mut self) {
        self.switch_session(None);
    }

    /// Wechselt auf eine andere (gespeicherte) Unterhaltung, z. B. beim Projektwechsel.
    pub fn switch_session(&mut self, session_id: Option<String>) {
        self.stop_process();
        self.entries.clear();
        self.steps.clear();
        self.queued_events.clear();
        self.deferred_events.clear();
        self.preview_outcome = None;
        self.session_id = session_id;
        self.status = ChatStatus::Idle;
        self.begin_turn();
    }

    /// Systemereignis in den Verlauf (Live-Ereignisse der App).
    pub fn push_system(&mut self, text: impl Into<String>) {
        self.text_open = false;
        let time = chrono::Local::now().format("%H:%M");
        self.entries
            .push(ChatEntry::System(format!("{time} · {}", text.into())));
    }

    /// Systemereignis, das zu Verlaufsschritt `step` gehört („Löcher gebohrt: 1“, „Lage
    /// übernommen“): nach ⌘Z wird die Zeile als zurückgenommen gekennzeichnet. Ohne Schritt wie
    /// [`Self::push_system`].
    pub fn push_system_step(&mut self, text: impl Into<String>, step: Option<u64>) {
        self.push_system(text);
        if let Some(step) = step {
            self.steps.insert(self.entries.len() - 1, step);
        }
    }

    /// Verlaufsschritt der Systemzeile `index` ([`Self::push_system_step`]).
    pub fn step_of(&self, index: usize) -> Option<u64> {
        self.steps.get(&index).copied()
    }

    /// Verweis auf eine Ergebnis-Karte des Assistenten (gleicher Verweis direkt hintereinander
    /// nur einmal).
    pub fn push_card(&mut self, tab: &str, title: &str) {
        let entry = ChatEntry::Card {
            tab: tab.to_string(),
            title: title.to_string(),
        };
        if self.entries.last() != Some(&entry) {
            self.text_open = false;
            self.entries.push(entry);
        }
    }

    /// Vorschlag bzw. Rückfrage des Assistenten in den Verlauf.
    pub fn push_tip(
        &mut self,
        tab: &str,
        title: &str,
        kind: &str,
        text: &str,
        options: Vec<String>,
        actions: Vec<Option<TipAction>>,
    ) {
        self.text_open = false;
        self.entries.push(ChatEntry::Tip {
            tab: tab.to_string(),
            title: title.to_string(),
            kind: kind.to_string(),
            text: text.to_string(),
            options,
            actions,
            answer: None,
            scene: None,
        });
        self.unbound_tips = true;
    }

    /// Merkt neuen Rückfragen den Stand `revision` der Szene ([`crate::core::history::History::state`]). Erst nach dem Abholen aller
    /// Live-Nachrichten des Frames: Ändert Claude die Szene und fragt gleich danach, zählt die
    /// Änderung noch zum Stand der Frage.
    pub fn bind_tip_scene(&mut self, revision: u64) {
        if !std::mem::take(&mut self.unbound_tips) {
            return;
        }
        for e in &mut self.entries {
            if let ChatEntry::Tip { scene: scene @ None, .. } = e {
                *scene = Some(revision);
            }
        }
    }

    /// Merkt die gewählte Antwort am Vorschlag `index` (der Block wird dann grau). Trägt die
    /// Option eine Aktion (z. B. Harz wählen), führt [`process`] sie im selben Frame aus.
    pub fn answer_tip(&mut self, index: usize, choice: &str) {
        if let Some(ChatEntry::Tip { options, actions, answer, .. }) = self.entries.get_mut(index) {
            if answer.is_none()
                && let Some(i) = options.iter().position(|o| o == choice)
                && let Some(Some(action)) = actions.get(i)
            {
                self.tip_actions.push(action.clone());
            }
            *answer = Some(choice.to_string());
        }
    }

    /// Aktion hinter Option `choice` des Vorschlags `index` (falls er noch offen ist).
    pub fn tip_action(&self, index: usize, choice: &str) -> Option<TipAction> {
        match self.entries.get(index) {
            Some(ChatEntry::Tip { options, actions, answer: None, .. }) => {
                let i = options.iter().position(|o| o == choice)?;
                actions.get(i).cloned().flatten()
            }
            _ => None,
        }
    }

    /// Setzt bzw. löscht die angezeigte Antwort eines Vorschlags, ohne eine Aktion auszulösen
    /// (Sichtflächen: „wird gewählt …“, Ergebnis, bei Abbruch wieder offen).
    pub fn set_tip_answer(&mut self, index: usize, text: Option<String>) {
        if let Some(ChatEntry::Tip { answer, .. }) = self.entries.get_mut(index) {
            *answer = text;
        }
    }

    /// Ausstehende Aktionen angeklickter Antwortoptionen (leert die Liste).
    pub fn take_tip_actions(&mut self) -> Vec<TipAction> {
        std::mem::take(&mut self.tip_actions)
    }

    /// Pfade und Modell ändern (Einstellungen). Ein laufender Prozess bleibt bis zum nächsten
    /// Start; bei geändertem Modell wird ein ruhender Prozess beendet, damit die nächste
    /// Nachricht (mit `--resume`) schon das neue Modell nutzt.
    pub fn configure(&mut self, cli: Option<PathBuf>, cwd: Option<PathBuf>, model: Option<String>) {
        if cli != self.configured_cli {
            self.cli = resolve_cli(cli.as_deref());
            self.configured_cli = cli;
            self.auth_checked = false;
            self.auth_unsupported = false;
            self.cli_version = None;
        }
        self.configured_cwd = cwd;
        if model != self.configured_model {
            self.configured_model = model;
            if !self.is_busy() {
                self.shutdown();
            }
        }
    }

    /// Pro Frame aufrufen; blockiert nicht.
    pub fn poll(&mut self) {
        if let Some(rx) = &self.auth_rx {
            match rx.try_recv() {
                Ok(check) => {
                    self.auth_rx = None;
                    self.apply_auth_check(check);
                }
                Err(TryRecvError::Disconnected) => self.auth_rx = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(login) = &mut self.login
            && let Ok(Some(status)) = login.child.try_wait()
        {
            let output = login.output.lock().trim().to_string();
            info!("Assistant chat: `claude auth login` ended ({status})");
            self.login = None;
            if !status.success() {
                self.login_failed = true;
                self.auth_detail =
                    format!("$ claude auth login --claudeai\n{output}\n\n{}", self.auth_detail);
            }
            self.check_auth();
        }
        while let Ok((generation, msg)) = self.rx.try_recv() {
            if generation != self.generation {
                continue;
            }
            match msg {
                Msg::Events(events) => events.into_iter().for_each(|e| self.apply(e)),
                Msg::Eof => self.process_exited(),
            }
        }
        if self.cancel_deadline.is_some_and(|d| Instant::now() >= d) {
            self.stop_process();
            self.finish_cancel();
        }
    }

    // --- intern ---

    /// Ergebnis der Anmeldeprüfung übernehmen. Angemeldet (oder unklar) → ein Fehler
    /// „nicht angemeldet“ verschwindet aus dem Status, die Leiste ist wieder bereit.
    fn apply_auth_check(&mut self, check: AuthCheck) {
        self.auth_checked_at = Some(Instant::now());
        self.auth_detail = check.detail;
        self.auth_unsupported = check.unsupported;
        if check.version.is_some() {
            self.cli_version = check.version;
        }
        if check.auth == Auth::Unknown {
            return; // nichts Neues: bisherigen Stand behalten
        }
        let was_setup = self.connection().needs_setup();
        if check.auth != self.auth {
            info!("Assistant chat: auth status {:?}", check.auth);
        }
        self.auth = check.auth;
        self.auth_expired = check.expired;
        if self.auth == Auth::Subscription {
            if matches!(
                self.status,
                ChatStatus::Error(
                    ChatError::NotLoggedIn(_) | ChatError::ApiKeyBilling(_) | ChatError::CliMissing
                )
            ) {
                self.status = ChatStatus::Idle;
            }
            if let Some(mut login) = self.login.take() {
                let _ = login.child.kill(); // im Terminal angemeldet
                let _ = login.child.wait();
            }
            self.login_failed = false;
            if was_setup {
                self.push_system(tr!("Connected to Claude"));
            }
        }
    }

    fn working(&self, task: &str) -> ChatStatus {
        ChatStatus::Working {
            since: self.turn_started,
            task: task.to_string(),
        }
    }

    fn set_task(&mut self, task: &str) {
        if matches!(self.status, ChatStatus::Working { .. }) && self.cancel_deadline.is_none() {
            self.status = self.working(task);
        }
    }

    fn begin_turn(&mut self) {
        self.turn_started = Instant::now();
        self.current_message = None;
        self.streamed_messages.clear();
        self.text_open = false;
        self.in_thinking = false;
        self.turn_error = None;
        self.cancel_deadline = None;
    }

    fn fail(&mut self, err: ChatError) -> SendError {
        self.entries.push(ChatEntry::Error(err.clone()));
        self.status = ChatStatus::Error(err.clone());
        SendError::Failed(err)
    }

    fn finish_cancel(&mut self) {
        self.cancel_deadline = None;
        self.pending = None;
        // Ereignisse, die der Abbruch verworfen hat (bzw. ohne Beleg alle noch offenen): mit
        // der nächsten Nachricht
        if !std::mem::take(&mut self.cancel_receipt) {
            let events = std::mem::take(&mut self.queued_events);
            self.deferred_events.extend(events.into_iter().map(|e| e.text));
        }
        self.queued_events.clear();
        self.push_system(tr!("Cancelled"));
        self.status = ChatStatus::Idle;
    }

    /// Startet den Prozess, falls keiner läuft. `Ok(true)` = neu gestartet.
    fn ensure_process(&mut self) -> Result<bool, ChatError> {
        if let Some(proc) = &mut self.proc {
            if matches!(proc.child.try_wait(), Ok(None)) {
                return Ok(false);
            }
            self.stop_process();
        }
        let resume = self.session_id.clone();
        self.spawn(resume.as_deref())?;
        Ok(true)
    }

    fn spawn(&mut self, resume: Option<&str>) -> Result<(), ChatError> {
        let cli = self.cli.clone().ok_or(ChatError::CliMissing)?;
        let cwd = self.working_dir();
        if !cwd.is_dir() {
            return Err(ChatError::WorkingDir(cwd));
        }

        let model = self.configured_model.clone();
        let mut child = build_command(&cli, &cwd, resume, &mcp_config(&cwd), model.as_deref())
            .spawn()
            .map_err(|err| match err.kind() {
                std::io::ErrorKind::NotFound => ChatError::CliMissing,
                _ => ChatError::Other(err.to_string()),
            })?;
        info!(
            "Assistant chat: started `{}` in `{}`{}",
            cli.display(),
            cwd.display(),
            resume
                .map(|id| format!(" (resume {id})"))
                .unwrap_or_default()
        );

        self.generation += 1;
        let generation = self.generation;
        self.running_model = None;

        let stdout = child.stdout.take().expect("stdout piped");
        let tx = self.tx.clone();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                let events = parse_line(&line);
                if !events.is_empty() && tx.send((generation, Msg::Events(events))).is_err() {
                    return;
                }
            }
            let _ = tx.send((generation, Msg::Eof));
        });

        let stderr_buf = Arc::new(Mutex::new(String::new()));
        let stderr_thread = child.stderr.take().map(|stderr| {
            let buf = stderr_buf.clone();
            thread::spawn(move || {
                for line in BufReader::new(stderr).lines() {
                    let Ok(line) = line else { break };
                    let mut buf = buf.lock();
                    buf.push_str(&line);
                    buf.push('\n');
                    if buf.len() > STDERR_MAX {
                        let cut = buf.len() - STDERR_MAX;
                        let cut = (cut..buf.len()).find(|&i| buf.is_char_boundary(i)).unwrap();
                        buf.drain(..cut);
                    }
                }
            })
        });

        self.proc = Some(Proc {
            stdin: child.stdin.take(),
            _tree: child_process::ProcessTree::adopt(&child),
            child,
            stderr: stderr_buf,
            stderr_thread,
            resumed: resume.is_some(),
            got_init: false,
        });
        Ok(())
    }

    fn stop_process(&mut self) {
        if let Some(proc) = self.proc.take() {
            proc.kill();
        }
        // Nachrichten des alten Prozesses ab jetzt ignorieren
        self.generation += 1;
        self.cancel_deadline = None;
    }

    fn apply(&mut self, event: CliEvent) {
        match event {
            CliEvent::Init {
                session_id,
                api_key_source,
                third_party,
                model,
            } => {
                if session_id.is_some() {
                    self.session_id = session_id;
                }
                if model.is_some() {
                    self.running_model = model;
                }
                self.auth = match api_key_source.as_deref() {
                    _ if third_party => Auth::ApiKey("third-party provider".into()),
                    None | Some("none") => Auth::Subscription,
                    Some(source) => Auth::ApiKey(source.to_string()),
                };
                if let Auth::ApiKey(source) = &self.auth {
                    let err = ChatError::ApiKeyBilling(source.clone());
                    warn!("Assistant chat: aborted, CLI uses API key source `{source}`");
                    self.stop_process();
                    self.pending = None;
                    self.fail(err);
                    return;
                }
                let first = self
                    .proc
                    .as_mut()
                    .is_some_and(|p| !std::mem::replace(&mut p.got_init, true));
                if first && self.proc.as_ref().is_some_and(|p| p.resumed) {
                    self.push_system(tr!(
                        "Conversation resumed – scene will be reloaded if needed"
                    ));
                }
                self.pending = None;
                if self.status == ChatStatus::Starting {
                    self.status = self.working(tr!("Thinking…"));
                }
            }
            CliEvent::MessageStart { id } => {
                // ORSA: Zug ohne eigene Nachricht – die CLI bearbeitet ein Ereignis, das nach dem
                // letzten Zug noch wartete (ältere CLIs ohne `user_message_uuids`)
                if !self.is_busy() && self.cancel_deadline.is_none() {
                    self.begin_turn();
                    self.announce_queued();
                    self.status = self.working(tr!("Thinking…"));
                }
                self.current_message = Some(id);
                self.text_open = false;
                self.in_thinking = false;
            }
            CliEvent::BlockStart(kind) => {
                self.text_open = false;
                self.in_thinking = kind == BlockKind::Thinking;
                match kind {
                    BlockKind::Text => self.set_task(tr!("Writing…")),
                    BlockKind::Thinking => self.set_task(tr!("Thinking…")),
                    BlockKind::ToolUse(name) => {
                        let task = format!("{} {}", tr!("Using tool"), short_tool_name(&name));
                        self.set_task(&task)
                    }
                    BlockKind::Other => {}
                }
            }
            CliEvent::TextDelta(_) if self.in_thinking => {}
            CliEvent::TextDelta(text) => {
                if let Some(id) = &self.current_message {
                    self.streamed_messages.insert(id.clone());
                }
                match self.entries.last_mut() {
                    Some(ChatEntry::Assistant(existing)) if self.text_open => {
                        existing.push_str(&text)
                    }
                    _ => self.entries.push(ChatEntry::Assistant(text)),
                }
                self.text_open = true;
            }
            CliEvent::BlockStop => {
                self.text_open = false;
                self.in_thinking = false;
            }
            CliEvent::Assistant { id, blocks, error } => {
                self.text_open = false;
                if let Some(code) = error {
                    let text = blocks
                        .iter()
                        .filter_map(|b| match b {
                            Block::Text(t) => Some(t.as_str()),
                            _ => None,
                        })
                        .collect::<Vec<_>>()
                        .join("\n");
                    self.turn_failed(classify_error(&text, Some(&code)));
                    return;
                }
                let streamed = id
                    .as_ref()
                    .is_some_and(|id| self.streamed_messages.contains(id));
                for block in blocks {
                    match block {
                        Block::Text(text) if !streamed && !text.trim().is_empty() => {
                            self.entries.push(ChatEntry::Assistant(text))
                        }
                        Block::Text(_) => {}
                        Block::ToolUse { id, name, input } => {
                            let task = format!("{} {}", tr!("Using tool"), short_tool_name(&name));
                            self.set_task(&task);
                            self.entries.push(ChatEntry::ToolCall { id, name, input });
                        }
                    }
                }
            }
            CliEvent::ToolResult {
                id,
                content,
                is_error,
            } => {
                self.text_open = false;
                self.entries.push(ChatEntry::ToolResult {
                    id,
                    content,
                    is_error,
                });
                self.set_task(tr!("Thinking…"));
            }
            CliEvent::ApiRetry { attempt, max } => {
                let task = format!("{} ({attempt}/{max})", tr!("Retrying"));
                self.set_task(&task);
            }
            CliEvent::Result {
                session_id,
                duration_ms,
                is_error,
                subtype,
                text,
                consumed,
                queued,
            } => {
                if session_id.is_some() {
                    self.session_id = session_id;
                }
                self.text_open = false;
                let follow_up = self.settle_queued(consumed.as_deref(), queued);
                if self.cancel_deadline.is_some() {
                    self.finish_cancel();
                    self.begin_turn();
                    return;
                }
                if is_error && self.turn_error.is_none() {
                    let text = text.filter(|t| !t.trim().is_empty()).unwrap_or(subtype);
                    self.turn_failed(classify_error(&text, None));
                }
                self.entries.push(ChatEntry::TurnEnd {
                    duration: Duration::from_millis(duration_ms),
                    is_error,
                });
                self.status = match self.turn_error.take() {
                    Some(err) => ChatStatus::Error(err),
                    None => ChatStatus::Idle,
                };
                self.begin_turn();
                // ORSA: ein Ereignis kam erst nach der letzten Werkzeugrunde an – die CLI hängt
                // einen eigenen Zug dafür an
                if follow_up && self.status == ChatStatus::Idle {
                    self.announce_queued();
                    self.status = self.working(tr!("Thinking…"));
                }
            }
            CliEvent::ControlResponse { request_id, error, cancelled } => {
                if let Some(cancelled) = cancelled.filter(|_| self.cancel_deadline.is_some()) {
                    let (dropped, kept): (Vec<_>, Vec<_>) =
                        std::mem::take(&mut self.queued_events).into_iter().partition(|e| cancelled.contains(&e.uuid));
                    self.deferred_events.extend(dropped.into_iter().map(|e| e.text));
                    self.queued_events = kept;
                    self.cancel_receipt = true;
                }
                if let Some(error) = error {
                    warn!("Assistant chat: control request {request_id} failed: {error}");
                    if self.cancel_deadline.is_some() {
                        self.cancel_deadline = Some(Instant::now());
                    }
                }
            }
        }
    }

    /// ORSA: Ende eines Zuges – aufgenommene Ereignisse austragen. `true`: es warten noch
    /// Ereignisse, die CLI hängt dafür einen Zug an.
    fn settle_queued(&mut self, consumed: Option<&[String]>, queued: Option<u64>) -> bool {
        if self.queued_events.is_empty() {
            return false;
        }
        match consumed {
            Some(ids) => {
                self.queued_events.retain(|e| !ids.contains(&e.uuid));
                !self.queued_events.is_empty()
            }
            // ältere CLI: nur die Zahl der wartenden Nachrichten (sonst als aufgenommen werten;
            // ein späterer Zug wird an `message_start` erkannt)
            None => {
                let more = queued.unwrap_or(0) > 0;
                if !more {
                    self.queued_events.clear();
                }
                more
            }
        }
    }

    /// Wartende Ereignisse, für die die CLI einen eigenen Zug beginnt, als Nachricht „über
    /// Knopf“ in den Verlauf (einmal).
    fn announce_queued(&mut self) {
        let mut texts = Vec::new();
        for e in self.queued_events.iter_mut().filter(|e| !e.shown) {
            e.shown = true;
            texts.push(e.text.clone());
        }
        if !texts.is_empty() {
            self.entries.push(ChatEntry::User {
                text: texts.join("\n"),
                via_button: true,
                shown: None,
                attachments: Vec::new(),
            });
        }
    }

    fn turn_failed(&mut self, err: ChatError) {
        if matches!(err, ChatError::NotLoggedIn(_)) {
            self.auth = Auth::NotLoggedIn;
        }
        self.entries.push(ChatEntry::Error(err.clone()));
        self.turn_error = Some(err);
    }

    fn process_exited(&mut self) {
        let Some(mut proc) = self.proc.take() else {
            return;
        };
        let resumed = proc.resumed;
        let got_init = proc.got_init;
        let stderr = proc.stderr.clone();
        let stderr_thread = proc.stderr_thread.take();
        let code = proc.kill();
        // stderr-Thread kurz zu Ende lesen lassen (höchstens 200 ms, falls Enkelprozesse die
        // Pipe offen halten)
        if let Some(handle) = stderr_thread {
            let start = Instant::now();
            while !handle.is_finished() && start.elapsed() < Duration::from_millis(200) {
                thread::sleep(Duration::from_millis(5));
            }
        }
        let stderr = stderr.lock().trim().to_string();
        self.generation += 1;

        if !self.is_busy() {
            // Ruhiges Ende zwischen zwei Zügen: der nächste `send` startet mit `--resume` neu.
            return;
        }
        if self.cancel_deadline.is_some() {
            self.finish_cancel();
            return;
        }

        // Gespeicherte Session existiert nicht mehr → neu beginnen und Nachricht erneut senden.
        if !got_init
            && resumed
            && stderr
                .to_ascii_lowercase()
                .contains("no conversation found")
        {
            self.session_id = None;
            self.push_system(tr!("Previous conversation not found – starting a new one"));
            if let Some(line) = self.pending.take() {
                let ok = self.spawn(None).and_then(|()| {
                    let proc = self.proc.as_mut().expect("just spawned");
                    proc.write_line(&line)
                        .map_err(|e| ChatError::Other(e.to_string()))
                });
                match ok {
                    Ok(()) => {
                        // Ereignisse gingen an den alten Prozess: mit der nächsten Nachricht
                        let events = std::mem::take(&mut self.queued_events);
                        self.deferred_events.extend(events.into_iter().map(|e| e.text));
                        self.pending = Some(line);
                        self.status = ChatStatus::Starting;
                    }
                    Err(err) => {
                        self.stop_process();
                        self.fail(err);
                    }
                }
                return;
            }
        }

        self.pending = None;
        let events = std::mem::take(&mut self.queued_events);
        self.deferred_events.extend(events.into_iter().map(|e| e.text));
        let err = match self.turn_error.take() {
            Some(err) => err,
            None => match classify_error(&stderr, None) {
                ChatError::Other(_) => ChatError::ProcessExited {
                    code,
                    stderr: truncate(&stderr, 600),
                },
                err => err,
            },
        };
        if matches!(err, ChatError::NotLoggedIn(_)) {
            self.auth = Auth::NotLoggedIn;
        }
        if self.entries.last() != Some(&ChatEntry::Error(err.clone())) {
            self.entries.push(ChatEntry::Error(err.clone()));
        }
        self.status = ChatStatus::Error(err);
    }
}

impl Drop for AssistantChat {
    fn drop(&mut self) {
        self.stop_process();
        if let Some(mut login) = self.login.take() {
            let _ = login.child.kill();
        }
    }
}

/// `mcp__orsa__render` → `render`.
pub fn short_tool_name(name: &str) -> &str {
    match name.strip_prefix("mcp__") {
        Some(rest) => rest.split_once("__").map_or(rest, |(_, tool)| tool),
        None => name,
    }
}

/// Pro Frame: Projektwechsel erkennen (eigene Unterhaltung pro Projekt), Einstellungen
/// übernehmen, Ereignisse abholen und eine neue Session-ID ins Projekt schreiben.
pub fn process(app: &mut App) {
    // läuft nach `live::process`: neue Rückfragen dieses Frames bekommen den Stand danach
    // Inhalts-Stand: nach ⌘Z ⇧⌘Z gilt die Frage wieder (T17)
    app.assistant_chat.bind_tip_scene(app.history.state());
    // ORSA: eine offene Lage-Vorschau ist noch nicht entschieden
    if app.live.as_ref().is_some_and(|l| l.preview().is_some()) {
        app.assistant_chat.set_preview_outcome(None);
    }
    for action in app.assistant_chat.take_tip_actions() {
        crate::system::live_query::run_action(app, action);
    }
    let chat = &mut app.assistant_chat;
    let ui = &app.config.ui;
    if ui.assistant_cli != chat.configured_cli
        || ui.assistant_cwd != chat.configured_cwd
        || ui.assistant_model != chat.configured_model
    {
        chat.configure(
            ui.assistant_cli.clone(),
            ui.assistant_cwd.clone(),
            ui.assistant_model.clone(),
        );
    }

    let project = &mut app.project.assistant;
    if chat.synced_token != Some(project.token()) {
        // anderes Projekt geladen/neu angelegt → dessen Unterhaltung
        if chat.synced_token.is_some() || chat.session_id != project.session_id {
            chat.switch_session(project.session_id.clone());
        }
        chat.synced_token = Some(project.token());
    }

    chat.poll();

    if chat.session_id != project.session_id {
        project.session_id = chat.session_id.clone();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ORSA (N): Die Sprachvorgabe folgt der Oberfläche und steht im Systemprompt jedes Starts;
    /// die Ereignismeldungen, die die App an Claude schickt, sind übersetzt (kein Englisch, das
    /// die Antwortsprache kippt).
    #[test]
    fn replies_follow_ui_language() {
        use crate::i18n::Language;
        assert!(language_instruction(Language::German).contains("Antworte immer auf Deutsch"));
        assert!(language_instruction(Language::English).contains("Always reply in English"));
        let de: std::collections::HashMap<_, _> = crate::i18n::german_catalog().collect();
        for event in ["{} applied", "{} discarded", "Placement applied", "Suggestion discarded", "Suggestion", "Context", "Tab", "Model"] {
            let german = de.get(event).unwrap_or_else(|| panic!("keine Übersetzung für {event:?}"));
            assert_ne!(german, &event, "{event:?} bliebe englisch");
        }
    }

    // Zeilen aus einem echten Lauf von Claude Code 2.1.337 (gekürzt, ohne persönliche Daten);
    // dieser Lauf endete mit abgelaufener Anmeldung.
    const INIT: &str = r#"{"type":"system","subtype":"init","cwd":"/tmp/x","session_id":"b258292a-0000-0000-0000-000000000000","tools":["Task","Bash","Read"],"mcp_servers":[{"name":"orsa","status":"connected","source":"user"}],"model":"claude-opus-5-5","permissionMode":"default","apiKeySource":"none","claude_code_version":"2.1.337","output_style":"default","capabilities":["interrupt_receipt_v1","interrupt_cancel_queued_v1"],"served_by_anthropic":true,"uuid":"1ae22517-0000-0000-0000-000000000000"}"#;
    const STATUS: &str = r#"{"type":"system","subtype":"status","status":"requesting","session_id":"b258292a-0000-0000-0000-000000000000","uuid":"a5e10769-0000-0000-0000-000000000000"}"#;
    const AUTH_FAILED: &str = r#"{"type":"assistant","message":{"id":"a12e3329-0000-0000-0000-000000000000","model":"<synthetic>","role":"assistant","stop_reason":"stop_sequence","type":"message","usage":{"input_tokens":0,"output_tokens":0},"content":[{"type":"text","text":"Failed to authenticate: OAuth session expired and could not be refreshed"}]},"parent_tool_use_id":null,"session_id":"b258292a-0000-0000-0000-000000000000","uuid":"d460a195-0000-0000-0000-000000000000","error":"authentication_failed","is_api_error_message":true}"#;
    const AUTH_RESULT: &str = r#"{"duration_api_ms":0,"stop_reason":"stop_sequence","session_id":"b258292a-0000-0000-0000-000000000000","total_cost_usd":0,"permission_denials":[],"terminal_reason":"api_error","is_error":true,"num_turns":1,"subtype":"success","api_error_status":null,"result":"Failed to authenticate: OAuth session expired and could not be refreshed","type":"result","duration_ms":91,"uuid":"e32b924d-0000-0000-0000-000000000000"}"#;

    // Format laut Doku (stream_event mit Anthropic-Streaming-Ereignissen, Werkzeugblöcke)
    const MSG_START: &str = r#"{"type":"stream_event","event":{"type":"message_start","message":{"id":"msg_01","type":"message","role":"assistant","content":[]}},"session_id":"s1","parent_tool_use_id":null,"uuid":"u1"}"#;
    const TEXT_START: &str = r#"{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}},"session_id":"s1","parent_tool_use_id":null,"uuid":"u2"}"#;
    const DELTA_1: &str = r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Ich rendere "}},"session_id":"s1","parent_tool_use_id":null,"uuid":"u3"}"#;
    const DELTA_2: &str = r#"{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"die Szene."}},"session_id":"s1","parent_tool_use_id":null,"uuid":"u4"}"#;
    const BLOCK_STOP: &str = r#"{"type":"stream_event","event":{"type":"content_block_stop","index":0},"session_id":"s1","parent_tool_use_id":null,"uuid":"u5"}"#;
    const TOOL_START: &str = r#"{"type":"stream_event","event":{"type":"content_block_start","index":1,"content_block":{"type":"tool_use","id":"toolu_01","name":"mcp__orsa__render","input":{}}},"session_id":"s1","parent_tool_use_id":null,"uuid":"u6"}"#;
    const ASSISTANT_TEXT: &str = r#"{"type":"assistant","message":{"id":"msg_01","role":"assistant","content":[{"type":"text","text":"Ich rendere die Szene."}]},"parent_tool_use_id":null,"session_id":"s1","uuid":"u7"}"#;
    const ASSISTANT_TOOL: &str = r#"{"type":"assistant","message":{"id":"msg_01","role":"assistant","content":[{"type":"tool_use","id":"toolu_01","name":"mcp__orsa__render","input":{"view":"iso","overlays":["islands"]}}]},"parent_tool_use_id":null,"session_id":"s1","uuid":"u8"}"#;
    const TOOL_RESULT: &str = r#"{"type":"user","message":{"role":"user","content":[{"tool_use_id":"toolu_01","type":"tool_result","content":[{"type":"text","text":"3 Inseln"},{"type":"image","source":{"type":"base64","media_type":"image/png","data":"AAAA"}}],"is_error":false}]},"parent_tool_use_id":null,"session_id":"s1","uuid":"u9"}"#;
    const SUBAGENT: &str = r#"{"type":"assistant","message":{"id":"msg_02","role":"assistant","content":[{"type":"text","text":"intern"}]},"parent_tool_use_id":"toolu_99","session_id":"s1","uuid":"u10"}"#;
    const RESULT_OK: &str = r#"{"type":"result","subtype":"success","is_error":false,"duration_ms":4210,"duration_api_ms":3900,"num_turns":2,"result":"Ich rendere die Szene.","session_id":"s1","total_cost_usd":0.01,"uuid":"u11"}"#;

    fn chat() -> AssistantChat {
        AssistantChat::new(None, None, None, None)
    }

    #[test]
    fn parses_init_from_real_run() {
        assert_eq!(
            parse_line(INIT),
            vec![CliEvent::Init {
                session_id: Some("b258292a-0000-0000-0000-000000000000".into()),
                api_key_source: Some("none".into()),
                third_party: false,
                model: Some("claude-opus-5-5".into()),
            }]
        );
        assert!(parse_line(STATUS).is_empty());
        assert!(parse_line("not json").is_empty());
        assert!(parse_line(SUBAGENT).is_empty());
    }

    #[test]
    fn auth_failure_from_real_run_is_not_logged_in() {
        let mut chat = chat();
        chat.status = ChatStatus::Working {
            since: Instant::now(),
            task: String::new(),
        };
        for line in [INIT, STATUS, AUTH_FAILED, AUTH_RESULT] {
            parse_line(line).into_iter().for_each(|e| chat.apply(e));
        }
        assert_eq!(chat.auth(), &Auth::NotLoggedIn);
        assert!(matches!(
            chat.status(),
            ChatStatus::Error(ChatError::NotLoggedIn(_))
        ));
        let errors = (chat.entries().iter())
            .filter(|e| matches!(e, ChatEntry::Error(_)))
            .count();
        assert_eq!(errors, 1, "{:?}", chat.entries());
        assert!(matches!(
            chat.entries().last(),
            Some(ChatEntry::TurnEnd { is_error: true, .. })
        ));
        assert_eq!(
            chat.session_id(),
            Some("b258292a-0000-0000-0000-000000000000")
        );
    }

    #[test]
    fn streamed_turn_with_tool() {
        let mut chat = chat();
        chat.status = ChatStatus::Starting;
        for line in [
            INIT,
            MSG_START,
            TEXT_START,
            DELTA_1,
            DELTA_2,
            BLOCK_STOP,
            ASSISTANT_TEXT,
            TOOL_START,
        ] {
            parse_line(line).into_iter().for_each(|e| chat.apply(e));
        }
        assert_eq!(chat.auth(), &Auth::Subscription);
        match chat.status() {
            ChatStatus::Working { task, .. } => assert!(task.ends_with("render"), "{task}"),
            other => panic!("{other:?}"),
        }
        for line in [ASSISTANT_TOOL, TOOL_RESULT, SUBAGENT, RESULT_OK] {
            parse_line(line).into_iter().for_each(|e| chat.apply(e));
        }
        assert_eq!(
            chat.entries(),
            &[
                ChatEntry::Assistant("Ich rendere die Szene.".into()),
                ChatEntry::ToolCall {
                    id: "toolu_01".into(),
                    name: "mcp__orsa__render".into(),
                    input: r#"{"overlays":["islands"],"view":"iso"}"#.into(),
                },
                ChatEntry::ToolResult {
                    id: "toolu_01".into(),
                    content: "3 Inseln\n[image]".into(),
                    is_error: false,
                },
                ChatEntry::TurnEnd {
                    duration: Duration::from_millis(4210),
                    is_error: false,
                },
            ]
        );
        assert_eq!(chat.status(), &ChatStatus::Idle);
        assert_eq!(chat.session_id(), Some("s1"));
    }

    /// Denkblöcke (auch verschlüsselte und deren Signatur) erscheinen nie als Text im Chat –
    /// weder gestreamt noch aus der fertigen Nachricht.
    #[test]
    fn thinking_never_becomes_text() {
        let ev = |event: &str| {
            format!(r#"{{"type":"stream_event","event":{event},"session_id":"s1","parent_tool_use_id":null}}"#)
        };
        let lines = [
            ev(r#"{"type":"message_start","message":{"id":"msg_t","content":[]}}"#),
            ev(r#"{"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}}"#),
            ev(r#"{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"Supports generated; check risks."}}"#),
            ev(r#"{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"intern"}}"#),
            ev(r#"{"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"abc"}}"#),
            ev(r#"{"type":"content_block_stop","index":0}"#),
            ev(r#"{"type":"content_block_start","index":1,"content_block":{"type":"redacted_thinking","data":"xyz"}}"#),
            ev(r#"{"type":"content_block_stop","index":1}"#),
            ev(r#"{"type":"content_block_start","index":2,"content_block":{"type":"text","text":""}}"#),
            ev(r#"{"type":"content_block_delta","index":2,"delta":{"type":"text_delta","text":"Fertig."}}"#),
            ev(r#"{"type":"content_block_stop","index":2}"#),
            r#"{"type":"assistant","message":{"id":"msg_t","content":[{"type":"thinking","thinking":"Supports generated","signature":"abc"},{"type":"redacted_thinking","data":"xyz"},{"type":"text","text":"Fertig."}]},"parent_tool_use_id":null,"session_id":"s1"}"#.to_string(),
            r#"{"type":"assistant","message":{"id":"msg_u","content":[{"type":"thinking","thinking":"check risks","signature":"abc"},{"type":"redacted_thinking","data":"xyz"}]},"parent_tool_use_id":null,"session_id":"s1"}"#.to_string(),
        ];
        let mut chat = chat();
        for line in &lines {
            parse_line(line).into_iter().for_each(|e| chat.apply(e));
        }
        assert_eq!(chat.entries(), &[ChatEntry::Assistant("Fertig.".into())]);
    }

    #[test]
    fn unstreamed_text_is_taken_from_assistant_message() {
        let mut chat = chat();
        parse_line(ASSISTANT_TEXT)
            .into_iter()
            .for_each(|e| chat.apply(e));
        assert_eq!(
            chat.entries(),
            &[ChatEntry::Assistant("Ich rendere die Szene.".into())]
        );
    }

    #[test]
    fn api_key_source_aborts() {
        let mut chat = chat();
        chat.status = ChatStatus::Starting;
        let line = INIT.replace(
            r#""apiKeySource":"none""#,
            r#""apiKeySource":"apiKeyHelper""#,
        );
        parse_line(&line).into_iter().for_each(|e| chat.apply(e));
        assert_eq!(chat.auth(), &Auth::ApiKey("apiKeyHelper".into()));
        assert_eq!(
            chat.status(),
            &ChatStatus::Error(ChatError::ApiKeyBilling("apiKeyHelper".into()))
        );
    }

    #[test]
    fn classifies_errors() {
        assert!(matches!(
            classify_error("Not logged in · Please run /login", None),
            ChatError::NotLoggedIn(_)
        ));
        assert_eq!(
            classify_error("Claude AI usage limit reached|1700000000", None),
            ChatError::UsageLimit {
                message: "Claude AI usage limit reached|1700000000".into(),
                resets: Some(
                    chrono::DateTime::from_timestamp(1_700_000_000, 0)
                        .unwrap()
                        .with_timezone(&chrono::Local)
                        .format("%d.%m. %H:%M")
                        .to_string()
                ),
            }
        );
        assert_eq!(
            extract_reset("You've hit your limit · resets 3pm (Europe/Berlin)"),
            Some("3pm (Europe/Berlin)".into())
        );
        assert_eq!(
            extract_reset("5-hour limit reached. Your limit will reset at 10:00 PM. Upgrade?"),
            Some("10:00 PM".into())
        );
        assert!(matches!(
            classify_error("anything", Some("rate_limit")),
            ChatError::UsageLimit { resets: None, .. }
        ));
        assert!(matches!(classify_error("boom", None), ChatError::Other(_)));
    }

    #[test]
    fn command_line_and_env() {
        let dir = std::env::temp_dir().join(format!("mslicer-chat-cmd-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let cmd = build_command(Path::new("/x/claude"), &dir, Some("abc"), "{}", None);
        let mut args: Vec<_> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        // ORSA: Systemprompt (Sprachvorgabe) immer dabei – hier ohne den Pfad vergleichen
        let p = args.iter().position(|a| a == "--append-system-prompt-file").expect("Sprachvorgabe");
        args.drain(p..p + 2);
        assert_eq!(
            args,
            [
                "-p",
                "--input-format",
                "stream-json",
                "--output-format",
                "stream-json",
                "--verbose",
                "--include-partial-messages",
                "--tools",
                "",
                "--disallowedTools",
                DENIED_TOOLS,
                "--allowedTools",
                "mcp__orsa__*",
                "--permission-mode",
                "dontAsk",
                "--setting-sources",
                "",
                "--strict-mcp-config",
                "--mcp-config",
                "{}",
                "--resume",
                "abc"
            ]
        );
        // Sperren: keine Umgehung der Rechteprüfung, eingebaute Werkzeuge per Deny gesperrt.
        assert!(!args.iter().any(|a| a.contains("dangerously")));
        for bad in ["bypassPermissions", "acceptEdits", "auto"] {
            assert!(!args.iter().any(|a| a == bad), "{bad}");
        }
        let denied: Vec<_> = DENIED_TOOLS.split(',').collect();
        for tool in [
            "Bash",
            "Edit",
            "Write",
            "NotebookEdit",
            "Read",
            "Glob",
            "Grep",
            "WebFetch",
            "WebSearch",
            "Task",
            "Agent",
            "TodoWrite",
        ] {
            assert!(denied.contains(&tool), "{tool}");
        }
        assert!(!denied.iter().any(|t| t.starts_with("mcp__")));
        let removed: Vec<_> = cmd
            .get_envs()
            .filter(|(_, v)| v.is_none())
            .map(|(k, _)| k.to_string_lossy().into_owned())
            .collect();
        for var in [
            "ANTHROPIC_API_KEY",
            "ANTHROPIC_AUTH_TOKEN",
            "ANTHROPIC_BASE_URL",
        ] {
            assert!(removed.iter().any(|r| r == var), "{var}");
        }
        assert_eq!(
            user_line("hi"),
            r#"{"message":{"content":[{"text":"hi","type":"text"}],"role":"user"},"type":"user"}"#
        );
        assert_eq!(short_tool_name("mcp__orsa__render"), "render");
        assert_eq!(short_tool_name("Bash"), "Bash");
        assert_eq!(truncate("abcdef", 3), "abc…");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn command_line_claude_md_and_model() {
        let args = |cmd: &Command| -> Vec<String> {
            cmd.get_args()
                .map(|a| a.to_string_lossy().into_owned())
                .collect()
        };
        let dir = std::env::temp_dir().join(format!("mslicer-chat-md-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let cli = Path::new("/x/claude");

        let prompt = |a: &[String]| {
            let i = a.iter().position(|x| x == "--append-system-prompt-file").expect("append-system-prompt-file");
            std::fs::read_to_string(&a[i + 1]).unwrap()
        };
        // ohne CLAUDE.md, ohne Modell: nur die Sprachvorgabe, kein Modell
        let plain = args(&build_command(cli, &dir, None, "{}", None));
        assert_eq!(plain.iter().filter(|a| a.starts_with("--append-system-prompt")).count(), 1);
        assert!(prompt(&plain).contains(language_instruction(crate::i18n::language())));
        assert!(!plain.iter().any(|a| a == "--model"));
        // leeres Modell zählt nicht
        let blank = args(&build_command(cli, &dir, None, "{}", Some("  ")));
        assert!(!blank.iter().any(|a| a == "--model"));

        // mit CLAUDE.md und Modell
        std::fs::write(dir.join("CLAUDE.md"), "# Regeln").unwrap();
        let full = args(&build_command(cli, &dir, None, "{}", Some("opus")));
        let text = prompt(&full);
        assert!(text.starts_with("# Regeln") && text.contains(language_instruction(crate::i18n::language())), "{text}");
        let i = full.iter().position(|a| a == "--model").expect("--model");
        assert_eq!(full[i + 1], "opus");

        // mit Chat-Leitfaden: beide zusammen in einer Datei, CLAUDE.md zuerst
        std::fs::create_dir_all(dir.join("prompts")).unwrap();
        std::fs::write(dir.join("prompts/chat.md"), "# Chat").unwrap();
        let both = args(&build_command(cli, &dir, None, "{}", None));
        let flags = both.iter().filter(|a| *a == "--append-system-prompt-file").count();
        assert_eq!(flags, 1);
        let i = both.iter().position(|a| a == "--append-system-prompt-file").unwrap();
        let text = std::fs::read_to_string(&both[i + 1]).unwrap();
        assert!(text.starts_with("# Regeln") && text.contains("# Chat"), "{text}");
        // nur der Leitfaden
        std::fs::remove_file(dir.join("CLAUDE.md")).unwrap();
        let only = args(&build_command(cli, &dir, None, "{}", None));
        let text = prompt(&only);
        assert!(text.starts_with("# Chat") && !text.contains("# Regeln"), "{text}");
        // Projekt-Settings bleiben aus
        let i = full.iter().position(|a| a == "--setting-sources").unwrap();
        assert_eq!(full[i + 1], "");
        let _ = std::fs::remove_dir_all(&dir);

        assert_eq!(
            model_from_settings(r#"{"model":"opus[1m]","env":{"X":"1"}}"#).as_deref(),
            Some("opus[1m]")
        );
        assert_eq!(model_from_settings(r#"{"model":""}"#), None);
        assert_eq!(model_from_settings(r#"{"theme":"dark"}"#), None);
        assert_eq!(model_from_settings("kaputt"), None);
    }

    #[test]
    fn mcp_config_only_orsa() {
        let cwd = Path::new("/w/orsa-mcp");
        let cfg = json!({
            "mcpServers": {
                "orsa": {"type": "stdio", "command": "/u/mcp", "args": [], "env": {"MSLICER_LIVE": "1"}},
                "other": {"type": "stdio", "command": "/u/other"},
            },
            "projects": {"/w/orsa-mcp": {"mcpServers": {}}},
        });
        let parsed: Value =
            serde_json::from_str(&mcp_config_from(registered_server(&cfg, cwd), cwd, None)).unwrap();
        let servers = parsed["mcpServers"].as_object().unwrap();
        assert_eq!(servers.len(), 1);
        let server = &servers["orsa"];
        assert_eq!(server["command"], "/u/mcp");
        assert_eq!(server["env"]["MSLICER_LIVE"], "1");
        assert_eq!(server["env"]["MSLICER_LIVE_CLIENT"], "orsa-chat");

        // Projekt-Scope vor Nutzer-Scope
        let cfg = json!({
            "mcpServers": {"orsa": {"command": "/u/mcp"}},
            "projects": {"/w/orsa-mcp": {"mcpServers": {"orsa": {"command": "/p/mcp"}}}},
        });
        assert_eq!(registered_server(&cfg, cwd).unwrap()["command"], "/p/mcp");

        // früherer Name „mslicer-ai“ gilt weiter, „orsa“ hat Vorrang
        let cfg = json!({"mcpServers": {"mslicer-ai": {"command": "/u/old"}}});
        assert_eq!(registered_server(&cfg, cwd).unwrap()["command"], "/u/old");
        let cfg = json!({
            "mcpServers": {"mslicer-ai": {"command": "/u/old"}},
            "projects": {"/w/orsa-mcp": {"mcpServers": {"orsa": {"command": "/p/new"}}}},
        });
        assert_eq!(registered_server(&cfg, cwd).unwrap()["command"], "/p/new");
        let parsed: Value = serde_json::from_str(&mcp_config_from(
            registered_server(&json!({"mcpServers": {"mslicer-ai": {"command": "/u/old"}}}), cwd),
            cwd,
            None,
        ))
        .unwrap();
        assert!(parsed["mcpServers"].get("mslicer-ai").is_none());
        assert_eq!(parsed["mcpServers"]["orsa"]["command"], "/u/old");

        // Nicht registriert: Binary im cwd
        let parsed: Value = serde_json::from_str(&mcp_config_from(None, cwd, None)).unwrap();
        let server = &parsed["mcpServers"]["orsa"];
        assert_eq!(server["command"], "/w/orsa-mcp/target/release/orsa-mcp");
        assert_eq!(server["env"]["MSLICER_LIVE"], "1");
        assert_eq!(server["env"]["MSLICER_LIVE_CLIENT"], "orsa-chat");
    }

    /// ORSA_CONFIG_HOME allein genügt für Testinstanzen: Chat (CLI-Prozess, den der MCP-Server
    /// beerbt) und MCP-Konfiguration bekommen den tatsächlichen Konfigurationsordner als
    /// `ORSA_CONFIG_DIR`, auch gegen einen Wert im registrierten Eintrag.
    #[test]
    fn config_dir_passed_to_mcp_server() {
        let cwd = Path::new("/w/orsa-mcp");
        let dir = Path::new("/c/ORSA");
        let parsed: Value = serde_json::from_str(&mcp_config_from(None, cwd, Some(dir))).unwrap();
        assert_eq!(parsed["mcpServers"]["orsa"]["env"]["ORSA_CONFIG_DIR"], "/c/ORSA");
        assert_eq!(parsed["mcpServers"]["orsa"]["env"]["MSLICER_LIVE"], "1");
        let registered = json!({"command": "/u/mcp", "env": {"ORSA_CONFIG_DIR": "/home/x/ORSA", "A": "1"}});
        let parsed: Value = serde_json::from_str(&mcp_config_from(Some(registered), cwd, Some(dir))).unwrap();
        let env = &parsed["mcpServers"]["orsa"]["env"];
        assert_eq!(env["ORSA_CONFIG_DIR"], "/c/ORSA");
        assert_eq!(env["A"], "1");
        // ohne Konfigurationsordner kein Eintrag
        let parsed: Value = serde_json::from_str(&mcp_config_from(None, cwd, None)).unwrap();
        assert!(parsed["mcpServers"]["orsa"]["env"].get("ORSA_CONFIG_DIR").is_none());

        let cmd = build_command(Path::new("/x/claude"), &std::env::temp_dir(), None, "{}", None);
        let set = cmd.get_envs().find(|(k, _)| *k == "ORSA_CONFIG_DIR").and_then(|(_, v)| v);
        assert_eq!(set.map(PathBuf::from), Some(crate::system::config_dir_path().unwrap()));
    }

    /// Release-Layout: Assistenten-Dateien in `X.app/Contents/Resources/orsa-mcp`. Sie werden in
    /// den Konfigurationsordner kopiert (das Bundle ist nie das Arbeitsverzeichnis), nur bei
    /// geändertem Inhalt neu geschrieben; das MCP-Binary bleibt `Contents/MacOS/orsa-mcp`.
    #[test]
    #[cfg(target_os = "macos")]
    fn bundled_assistant_files_copied_to_config() {
        let root = std::env::temp_dir().join(format!("orsa-bundle-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let contents = root.join("X.app/Contents");
        let exe = contents.join("MacOS/orsa");
        let bundled = contents.join("Resources/orsa-mcp");
        let config = root.join("config/ORSA");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(&exe, "").unwrap();
        std::fs::write(contents.join("MacOS/orsa-mcp"), "").unwrap();
        std::fs::create_dir_all(contents.join("Resources")).unwrap();
        std::fs::write(contents.join("Resources/License.txt"), "GPL").unwrap();

        // ohne Assistenten-Dateien: Konfigurationsordner
        assert_eq!(bundled_mcp_dir(&exe), None);
        assert_eq!(resolve_cwd(None, Some(&exe), Some(config.clone())), Some(config.clone()));

        std::fs::create_dir_all(bundled.join("prompts")).unwrap();
        std::fs::write(bundled.join("CLAUDE.md"), "# Regeln").unwrap();
        std::fs::write(bundled.join("prompts/chat.md"), "# Chat").unwrap();
        std::fs::write(bundled.join("LICENSE"), "GPL").unwrap();
        assert_eq!(bundled_mcp_dir(&exe), Some(bundled.clone()));
        assert_eq!(mcp_dir_near(&exe), None);

        // erster Start: Kopie im Konfigurationsordner ist das Arbeitsverzeichnis
        let copy = config.join("orsa-mcp");
        assert_eq!(resolve_cwd(None, Some(&exe), Some(config.clone())), Some(copy.clone()));
        assert_eq!(std::fs::read_to_string(copy.join("CLAUDE.md")).unwrap(), "# Regeln");
        assert_eq!(std::fs::read_to_string(copy.join("prompts/chat.md")).unwrap(), "# Chat");
        assert!(copy.join("LICENSE").is_file());
        assert!(!copy.join("orsa-mcp").exists() && !copy.join("target").exists());
        // MCP-Binary trotz kopiertem cwd aus dem Bundle
        assert_eq!(mcp_binary_for(&copy, Some(&exe)), contents.join("MacOS/orsa-mcp"));

        // unverändert: nichts geschrieben; geändert: nur die geänderte Datei
        assert_eq!(sync_dir(&bundled, &copy).unwrap(), 0);
        std::fs::write(bundled.join("prompts/chat.md"), "# Chat v2").unwrap();
        assert_eq!(sync_dir(&bundled, &copy).unwrap(), 1);
        assert_eq!(std::fs::read_to_string(copy.join("prompts/chat.md")).unwrap(), "# Chat v2");
        // in der Kopie geändert: die App überschreibt sie wieder
        std::fs::write(copy.join("CLAUDE.md"), "bearbeitet").unwrap();
        assert_eq!(resolve_cwd(None, Some(&exe), Some(config.clone())), Some(copy.clone()));
        assert_eq!(std::fs::read_to_string(copy.join("CLAUDE.md")).unwrap(), "# Regeln");

        // Vorrang: ORSA_MCP_DIR, dann ein Entwickler-Ordner neben der App
        let env = root.join("env-mcp");
        assert_eq!(resolve_cwd(Some(env.clone()), Some(&exe), Some(config.clone())), Some(env));
        std::fs::create_dir_all(root.join("orsa-mcp")).unwrap();
        std::fs::write(root.join("orsa-mcp/CLAUDE.md"), "dev").unwrap();
        assert_eq!(resolve_cwd(None, Some(&exe), Some(config.clone())), Some(root.join("orsa-mcp")));
        std::fs::remove_dir_all(root.join("orsa-mcp")).unwrap();

        // Kopieren scheitert (an der Stelle der Kopie liegt eine Datei): Konfigurationsordner
        let blocked = root.join("blocked");
        std::fs::create_dir_all(&blocked).unwrap();
        std::fs::write(blocked.join("orsa-mcp"), "").unwrap();
        assert_eq!(resolve_cwd(None, Some(&exe), Some(blocked.clone())), Some(blocked));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Layout je Plattform: macOS-Bundle bzw. Windows-ZIP (`orsa-mcp\` und `orsa-mcp.exe` neben
    /// der exe, egal wie sie heißt).
    #[test]
    fn app_layout_per_platform() {
        let mac = AppLayout::for_platform(Path::new("/A/ORSA.app/Contents/MacOS/orsa"), true, "").unwrap();
        assert_eq!(mac.resources, Path::new("/A/ORSA.app/Contents/Resources/orsa-mcp"));
        assert_eq!(mac.mcp_binary, Path::new("/A/ORSA.app/Contents/MacOS/orsa-mcp"));
        let win = AppLayout::for_platform(Path::new("/A/ORSA/orsa.exe"), false, ".exe").unwrap();
        assert_eq!(win.resources, Path::new("/A/ORSA/orsa-mcp"));
        assert_eq!(win.mcp_binary, Path::new("/A/ORSA/orsa-mcp.exe"));
        let renamed = AppLayout::for_platform(Path::new("/A/ORSA/mslicer.exe"), false, ".exe").unwrap();
        assert_eq!(renamed.mcp_binary, win.mcp_binary);
    }

    /// Windows-ZIP: `orsa-mcp\` neben der exe wird wie das Bundle in den Konfigurationsordner
    /// kopiert (nie direkt Arbeitsverzeichnis), das Binary ist `orsa-mcp.exe` neben der exe.
    #[test]
    #[cfg(windows)]
    fn windows_zip_layout() {
        let root = std::env::temp_dir().join(format!("orsa-zip-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let app = root.join("ORSA");
        let exe = app.join("orsa.exe");
        let config = root.join("config").join("ORSA");
        std::fs::create_dir_all(app.join("orsa-mcp").join("prompts")).unwrap();
        std::fs::write(&exe, "").unwrap();
        std::fs::write(app.join("orsa-mcp.exe"), "").unwrap();
        std::fs::write(app.join("orsa-mcp").join("CLAUDE.md"), "# Regeln").unwrap();
        std::fs::write(app.join("orsa-mcp").join("prompts").join("chat.md"), "# Chat").unwrap();

        assert_eq!(mcp_dir_near(&exe), None);
        assert_eq!(bundled_mcp_dir(&exe), Some(app.join("orsa-mcp")));
        let copy = config.join("orsa-mcp");
        assert_eq!(resolve_cwd(None, Some(&exe), Some(config.clone())), Some(copy.clone()));
        assert!(copy.join("prompts").join("chat.md").is_file());
        assert_eq!(mcp_binary_for(&copy, Some(&exe)), app.join("orsa-mcp.exe"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn legacy_mcp_binary_upgraded_when_renamed() {
        let dir = std::env::temp_dir().join(format!("orsa-legacy-bin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let old = dir.join("mslicer-mcp");
        // ohne neues Binary bleibt der Eintrag
        let server = upgrade_legacy_command(json!({"command": old}));
        assert_eq!(server["command"], json!(old));
        std::fs::write(dir.join("orsa-mcp"), "").unwrap();
        let server = upgrade_legacy_command(json!({"command": old, "env": {"A": "1"}}));
        assert_eq!(server["command"], json!(dir.join("orsa-mcp")));
        assert_eq!(server["env"]["A"], "1");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mcp_dir_found_beside_app() {
        let root = std::env::temp_dir().join(format!("orsa-mcp-dir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let exe = root.join("app/target/release/ORSA.app/Contents/MacOS/orsa");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        assert_eq!(mcp_dir_near(&exe), None);
        std::fs::create_dir_all(root.join("orsa-mcp/prompts")).unwrap();
        std::fs::write(root.join("orsa-mcp/prompts/chat.md"), "x").unwrap();
        assert_eq!(mcp_dir_near(&exe), Some(root.join("orsa-mcp")));
        let _ = std::fs::remove_dir_all(&root);
    }

    // --- Prozess-Tests mit einem Fake-„claude“ ---

    #[cfg(unix)]
    fn fake_cli(name: &str, body: &str) -> (PathBuf, PathBuf) {
        use std::os::unix::fs::PermissionsExt;
        let dir =
            std::env::temp_dir().join(format!("mslicer-assistant-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("claude");
        std::fs::write(&script, format!("#!/bin/sh\n{body}")).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        (dir, script)
    }

    #[cfg(unix)]
    fn wait_until(chat: &mut AssistantChat, cond: impl Fn(&AssistantChat) -> bool) {
        let start = Instant::now();
        while !cond(chat) {
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "{:?}",
                chat.entries()
            );
            chat.poll();
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[cfg(unix)]
    #[test]
    fn fake_cli_send_answer_idle() {
        // SAFETY: nur dieser Test liest/schreibt die Variable; sie wird vor dem Start gesetzt,
        // damit geprüft werden kann, dass das Kind sie nicht erbt.
        unsafe { std::env::set_var("ANTHROPIC_API_KEY", "sk-test-not-real") };

        let (dir, script) = fake_cli(
            "send",
            r#"printf '%s\n' "$@" > "$(dirname "$0")/args.txt"
key="${ANTHROPIC_API_KEY-unset}"
turn=0
while IFS= read -r line; do
  printf '%s\n' "$line" >> "$(dirname "$0")/stdin.txt"
  turn=$((turn+1))
  echo '{"type":"system","subtype":"init","session_id":"fake-session","apiKeySource":"none","served_by_anthropic":true}'
  echo "{\"type\":\"stream_event\",\"event\":{\"type\":\"message_start\",\"message\":{\"id\":\"msg_$turn\"}},\"parent_tool_use_id\":null}"
  echo '{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}},"parent_tool_use_id":null}'
  echo '{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Hallo "}},"parent_tool_use_id":null}'
  echo "{\"type\":\"stream_event\",\"event\":{\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"key=$key turn=$turn\"}},\"parent_tool_use_id\":null}"
  echo "{\"type\":\"assistant\",\"message\":{\"id\":\"msg_$turn\",\"content\":[{\"type\":\"text\",\"text\":\"Hallo key=$key turn=$turn\"}]},\"parent_tool_use_id\":null}"
  echo '{"type":"result","subtype":"success","is_error":false,"duration_ms":12,"result":"ok","session_id":"fake-session"}'
done
"#,
        );

        let mut chat = AssistantChat::new(Some(script), Some(dir.clone()), None, None);
        assert!(chat.available());
        chat.send("Hallo").unwrap();
        assert_eq!(chat.status(), &ChatStatus::Starting);
        assert_eq!(chat.send("noch was"), Err(SendError::Busy));
        wait_until(&mut chat, |c| c.status() == &ChatStatus::Idle);

        assert_eq!(chat.session_id(), Some("fake-session"));
        assert_eq!(chat.auth(), &Auth::Subscription);
        assert_eq!(
            &chat.entries()[..2],
            &[
                ChatEntry::User {
                    text: "Hallo".into(),
                    via_button: false,
                    shown: None,
                    attachments: vec![],
                },
                ChatEntry::Assistant("Hallo key=unset turn=1".into()),
            ]
        );
        assert!(matches!(
            chat.entries()[2],
            ChatEntry::TurnEnd {
                is_error: false,
                ..
            }
        ));

        // zweite Nachricht über denselben Prozess
        chat.send("Weiter").unwrap();
        assert!(matches!(chat.status(), ChatStatus::Working { .. }));
        wait_until(&mut chat, |c| c.status() == &ChatStatus::Idle);
        assert!(
            chat.entries()
                .contains(&ChatEntry::Assistant("Hallo key=unset turn=2".into()))
        );

        // Antwort auf eine Rückfrage: Claude bekommt die Frage dazu, der Verlauf zeigt nur die
        // gewählte Antwort
        let sent = "Ja, kippen (Vorschlag: Gekippte Lage suchen?)";
        chat.send_shown(sent, false, Some("Ja, kippen")).unwrap();
        wait_until(&mut chat, |c| c.status() == &ChatStatus::Idle);
        assert!(chat.entries().contains(&ChatEntry::User {
            text: sent.into(),
            via_button: false,
            shown: Some("Ja, kippen".into()),
            attachments: vec![],
        }));
        let stdin = std::fs::read_to_string(dir.join("stdin.txt")).unwrap();
        assert!(stdin.lines().last().is_some_and(|l| l.contains(sent)), "{stdin}");

        let args = std::fs::read_to_string(dir.join("args.txt")).unwrap();
        assert!(args.contains("--input-format\nstream-json\n"), "{args}");
        assert!(
            args.contains("--allowedTools\nmcp__orsa__*\n"),
            "{args}"
        );
        assert!(!args.contains("--resume"), "{args}");

        drop(chat);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn fake_cli_resume_and_cancel() {
        let (dir, script) = fake_cli(
            "cancel",
            r#"printf '%s\n' "$@" > "$(dirname "$0")/args.txt"
while IFS= read -r line; do
  case "$line" in
    *control_request*)
      echo '{"type":"control_response","response":{"subtype":"success","request_id":"x"}}'
      echo '{"type":"result","subtype":"error_during_execution","is_error":true,"duration_ms":5,"session_id":"old-session"}'
      ;;
    *)
      echo '{"type":"system","subtype":"init","session_id":"old-session","apiKeySource":"none"}'
      echo '{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"t1","name":"mcp__orsa__slice","input":{}}},"parent_tool_use_id":null}'
      ;;
  esac
done
"#,
        );

        let mut chat = AssistantChat::new(
            Some(script),
            Some(dir.clone()),
            None,
            Some("old-session".into()),
        );
        chat.send("Slicen").unwrap();
        wait_until(
            &mut chat,
            |c| matches!(c.status(), ChatStatus::Working { task, .. } if task.ends_with("slice")),
        );
        assert!(
            chat.entries()
                .iter()
                .any(|e| matches!(e, ChatEntry::System(_)))
        );
        let args = std::fs::read_to_string(dir.join("args.txt")).unwrap();
        assert!(args.contains("--resume\nold-session\n"), "{args}");

        chat.cancel();
        wait_until(&mut chat, |c| c.status() == &ChatStatus::Idle);
        assert!(matches!(chat.entries().last(), Some(ChatEntry::System(_))));
        assert!(
            !chat
                .entries()
                .iter()
                .any(|e| matches!(e, ChatEntry::Error(_)))
        );

        chat.reset();
        assert!(chat.entries().is_empty());
        assert_eq!(chat.session_id(), None);

        drop(chat);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// ORSA: Ein Ereignis der App während eines laufenden Zuges (Nutzer übernimmt die Lage,
    /// während Claude noch arbeitet) geht sofort als wartende Nachricht auf stdin – mit Text,
    /// `uuid` und `priority`. Nimmt die CLI es in den Zug auf (`user_message_uuids`), ist der Zug
    /// danach zu Ende, ohne eigene Blase.
    #[cfg(unix)]
    #[test]
    fn fake_cli_event_during_turn_is_folded() {
        let (dir, script) = fake_cli(
            "event-fold",
            r#"while IFS= read -r line; do
  printf '%s\n' "$line" >> "$(dirname "$0")/stdin.txt"
  case "$line" in
    *'"priority":"next"'*)
      uuid=$(printf '%s' "$line" | sed 's/.*"uuid":"\([^"]*\)".*/\1/')
      echo '{"type":"assistant","message":{"id":"msg_2","content":[{"type":"text","text":"Lage ist schon übernommen."}]},"parent_tool_use_id":null}'
      echo "{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"duration_ms\":9,\"session_id\":\"s\",\"user_message_uuids\":[\"first\",\"$uuid\"],\"queued_turn_count\":0}"
      ;;
    *)
      echo '{"type":"system","subtype":"init","session_id":"s","apiKeySource":"none"}'
      echo '{"type":"stream_event","event":{"type":"message_start","message":{"id":"msg_1"}},"parent_tool_use_id":null}'
      echo '{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"t1","name":"mcp__orsa__analyze","input":{}}},"parent_tool_use_id":null}'
      ;;
  esac
done
"#,
        );
        let mut chat = AssistantChat::new(Some(script), Some(dir.clone()), None, None);
        chat.send("Drehen").unwrap();
        wait_until(&mut chat, |c| matches!(c.status(), ChatStatus::Working { task, .. } if task.ends_with("analyze")));

        let event = tr!("Placement applied");
        assert_eq!(chat.notify(event), Ok(Notified::Queued));
        wait_until(&mut chat, |c| c.status() == &ChatStatus::Idle);

        let stdin = std::fs::read_to_string(dir.join("stdin.txt")).unwrap();
        let line: Value = serde_json::from_str(stdin.lines().nth(1).expect("Ereignis auf stdin")).unwrap();
        assert_eq!(line["type"], "user");
        assert_eq!(line["message"]["content"][0]["text"], event);
        assert_eq!(line["priority"], "next");
        assert_eq!(line["uuid"].as_str().map(str::len), Some(36));
        let users = chat.entries().iter().filter(|e| matches!(e, ChatEntry::User { .. })).count();
        assert_eq!(users, 1, "aufgenommen: keine eigene Blase");
        assert!(chat.queued_events.is_empty());

        drop(chat);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// ORSA: Kommt das Ereignis erst nach der letzten Werkzeugrunde an, hängt die CLI einen
    /// eigenen Zug an: Der Chat bleibt beschäftigt und zeigt das Ereignis als Nachricht davor.
    #[cfg(unix)]
    #[test]
    fn fake_cli_event_after_last_round_gets_own_turn() {
        let (dir, script) = fake_cli(
            "event-turn",
            r#"while IFS= read -r line; do
  case "$line" in
    *'"priority":"next"'*)
      uuid=$(printf '%s' "$line" | sed 's/.*"uuid":"\([^"]*\)".*/\1/')
      echo '{"type":"assistant","message":{"id":"msg_1","content":[{"type":"text","text":"Bitte übernehmen."}]},"parent_tool_use_id":null}'
      echo '{"type":"result","subtype":"success","is_error":false,"duration_ms":9,"session_id":"s","user_message_uuids":["first"],"queued_turn_count":1}'
      echo '{"type":"system","subtype":"init","session_id":"s","apiKeySource":"none"}'
      echo '{"type":"stream_event","event":{"type":"message_start","message":{"id":"msg_2"}},"parent_tool_use_id":null}'
      echo '{"type":"assistant","message":{"id":"msg_2","content":[{"type":"text","text":"Gesehen."}]},"parent_tool_use_id":null}'
      echo "{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"duration_ms\":5,\"session_id\":\"s\",\"user_message_uuids\":[\"$uuid\"],\"queued_turn_count\":0}"
      ;;
    *)
      echo '{"type":"system","subtype":"init","session_id":"s","apiKeySource":"none"}'
      echo '{"type":"stream_event","event":{"type":"message_start","message":{"id":"msg_1"}},"parent_tool_use_id":null}'
      ;;
  esac
done
"#,
        );
        let mut chat = AssistantChat::new(Some(script), Some(dir.clone()), None, None);
        chat.send("Drehen").unwrap();
        wait_until(&mut chat, |c| matches!(c.status(), ChatStatus::Working { .. }));
        assert_eq!(chat.notify("Lage A"), Ok(Notified::Queued));
        wait_until(&mut chat, |c| c.entries().contains(&ChatEntry::Assistant("Gesehen.".into())));
        wait_until(&mut chat, |c| c.status() == &ChatStatus::Idle);

        let ends = chat.entries().iter().filter(|e| matches!(e, ChatEntry::TurnEnd { .. })).count();
        assert_eq!(ends, 2);
        let event = chat.entries().iter().position(|e| matches!(e, ChatEntry::User { text, via_button: true, .. } if text == "Lage A"));
        let answer = chat.entries().iter().position(|e| e == &ChatEntry::Assistant("Gesehen.".into()));
        assert!(event.is_some() && event < answer, "{:?}", chat.entries());

        drop(chat);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// ORSA: Ohne laufenden Prozess (bzw. während eines Abbruchs) wartet das Ereignis auf die
    /// nächste Nachricht und geht ihr voran; Abbrechen verwirft auch wartende Nachrichten.
    #[test]
    fn event_without_process_goes_with_next_message() {
        let mut chat = chat();
        chat.status = ChatStatus::Working { since: Instant::now(), task: String::new() };
        assert_eq!(chat.notify("Lage verworfen"), Ok(Notified::Deferred));
        assert_eq!(chat.deferred_events, ["Lage verworfen"]);
        let interrupt: Value = serde_json::from_str(&interrupt_line("x")).unwrap();
        assert_eq!(interrupt["request"]["cancel_queued"], true);
        // Ende eines Zuges mit Beleg: aufgenommene Ereignisse fallen heraus
        chat.queued_events.push(QueuedEvent { uuid: "a".into(), text: "A".into(), shown: false });
        chat.queued_events.push(QueuedEvent { uuid: "b".into(), text: "B".into(), shown: false });
        assert!(chat.settle_queued(Some(&["a".to_owned()]), Some(0)), "b wartet noch");
        assert!(!chat.settle_queued(Some(&["b".to_owned()]), None));
    }

    /// ORSA: Anhänge brauchen kein Lese-Werkzeug – der Inhalt geht als Block mit der Nachricht.
    /// Der Chat bleibt auf die ORSA-Werkzeuge begrenzt (kein `Read`, das in `uploads/` nicht
    /// einzugrenzen wäre).
    #[test]
    fn tools_stay_limited_with_attachments() {
        assert_eq!(ALLOWED_TOOLS, "mcp__orsa__*");
        let denied: Vec<&str> = DENIED_TOOLS.split(',').collect();
        for tool in ["Read", "Glob", "Grep", "Bash", "Write", "Edit", "WebFetch"] {
            assert!(denied.contains(&tool), "{tool} muss gesperrt bleiben");
        }
        let cmd = build_command(Path::new("/x/claude"), Path::new("/x"), None, "{}", None);
        let args: Vec<String> = cmd.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        let at = |flag: &str| args.iter().position(|a| a == flag).map(|i| args[i + 1].as_str());
        assert_eq!(at("--tools"), Some(""));
        assert_eq!(at("--allowedTools"), Some(ALLOWED_TOOLS));
        assert_eq!(at("--disallowedTools"), Some(DENIED_TOOLS));

        let dir = std::env::temp_dir().join(format!("orsa-chat-attach-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("values.txt");
        std::fs::write(&src, "exposure 2.5 s").unwrap();
        let a = chat_attachments::stage(&dir, &src, "20261218-090000").unwrap();
        let line: Value = serde_json::from_str(&user_message(chat_attachments::message_content("Speichere das", &[a]).unwrap())).unwrap();
        let content = line["message"]["content"].as_array().unwrap();
        assert!(content[0]["text"].as_str().unwrap().contains("uploads/20261218-090000-values.txt"));
        assert!(content[1]["text"].as_str().unwrap().contains("exposure 2.5 s"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn parses_auth_status() {
        // Ausgaben von `claude auth status --json` (CLI 2.1.337, gekürzt)
        let out = r#"{"loggedIn": false, "authMethod": "none", "apiProvider": "firstParty"}"#;
        assert_eq!(parse_auth_status(out), Some(Auth::NotLoggedIn));
        let out = r#"{"loggedIn": true, "authMethod": "claude.ai", "subscriptionType": "max"}"#;
        assert_eq!(parse_auth_status(out), Some(Auth::Subscription));
        let out = r#"{"loggedIn": true, "authMethod": "api_key", "apiKeySource": "ANTHROPIC_API_KEY"}"#;
        assert_eq!(
            parse_auth_status(out),
            Some(Auth::ApiKey("ANTHROPIC_API_KEY".into()))
        );
        assert_eq!(
            parse_auth_status(r#"{"loggedIn": true, "authMethod": "api_key_helper"}"#),
            Some(Auth::ApiKey("api_key_helper".into()))
        );
        assert_eq!(parse_auth_status("error: unknown command 'auth'"), None);
    }

    #[cfg(unix)]
    #[test]
    fn fake_cli_auth_check() {
        let (dir, script) = fake_cli(
            "auth",
            r#"[ "$1" = "--version" ] && { echo '2.1.0 (Claude Code)'; exit 0; }
[ "$1 $2" = "auth status" ] || exit 2
if [ -f "$(dirname "$0")/in" ]; then
  echo '{"loggedIn": true, "authMethod": "claude.ai"}'
elif [ "$3" = "--text" ]; then
  echo 'Login: Expired — log in again'; exit 1
else
  echo '{"loggedIn": false, "authMethod": "none"}'; exit 1
fi
"#,
        );
        let mut chat = AssistantChat::new(Some(script), Some(dir.clone()), None, None);
        assert_eq!(chat.connection(), Connection::Checking);
        chat.status = ChatStatus::Error(ChatError::NotLoggedIn(String::new()));
        chat.check_auth();
        assert!(chat.auth_checking());
        chat.check_auth(); // läuft schon: kein zweiter Prozess
        wait_until(&mut chat, |c| !c.auth_checking());
        assert_eq!(chat.auth(), &Auth::NotLoggedIn);
        assert_eq!(chat.connection(), Connection::SignedOut { expired: true });
        assert!(!chat.can_send() && chat.auth_detail().contains("loggedIn"));
        assert_eq!(chat.cli_version(), Some("2.1.0"));

        std::fs::write(dir.join("in"), "").unwrap();
        chat.check_auth();
        wait_until(&mut chat, |c| !c.auth_checking());
        assert_eq!(chat.auth(), &Auth::Subscription);
        assert_eq!(chat.status(), &ChatStatus::Idle);
        assert_eq!(chat.connection(), Connection::Connected);
        assert!(chat.can_send());
        assert!(matches!(chat.entries().last(), Some(ChatEntry::System(_))));
        drop(chat);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn missing_cli_and_exit_errors() {
        let mut chat = AssistantChat::new(None, None, None, None);
        chat.cli = None;
        assert_eq!(
            chat.send("x"),
            Err(SendError::Failed(ChatError::CliMissing))
        );
        assert_eq!(chat.status(), &ChatStatus::Error(ChatError::CliMissing));

        let (dir, script) = fake_cli(
            "exit",
            "read -r line\necho 'Error: Invalid API key · Please run /login' >&2\nexit 1\n",
        );
        let mut chat = AssistantChat::new(Some(script), Some(dir.clone()), None, None);
        chat.send("x").unwrap();
        wait_until(&mut chat, |c| matches!(c.status(), ChatStatus::Error(_)));
        assert!(matches!(
            chat.status(),
            ChatStatus::Error(ChatError::NotLoggedIn(_))
        ));
        assert_eq!(chat.auth(), &Auth::NotLoggedIn);
        drop(chat);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Klick auf eine Option mit Aktion merkt die Aktion (einmal); Optionen ohne Aktion nicht.
    #[test]
    fn tip_answer_queues_action() {
        let mut chat = AssistantChat::new(None, None, None, None);
        let action = TipAction::SelectResin("elegoo-grau".into());
        chat.push_tip(
            "slice",
            "Welches Harz?",
            "Frage",
            "",
            vec!["Wie in ORSA eingestellt".into(), "Elegoo Grau".into()],
            vec![None, Some(action.clone())],
        );
        let i = chat.entries().len() - 1;
        chat.answer_tip(i, "Elegoo Grau");
        assert_eq!(chat.take_tip_actions(), vec![action]);
        assert!(chat.take_tip_actions().is_empty());
        // schon beantwortet: kein zweites Mal
        chat.answer_tip(i, "Elegoo Grau");
        assert!(chat.take_tip_actions().is_empty());
        chat.push_tip("slice", "Harz?", "Frage", "", vec!["Wie eingestellt".into()], vec![None]);
        chat.answer_tip(i + 1, "Wie eingestellt");
        assert!(chat.take_tip_actions().is_empty());
    }

    /// Rückfragen merken sich den Stand der Szene erst beim Binden (Ende der Live-Nachrichten des
    /// Frames), danach bleibt er.
    #[test]
    fn tips_remember_the_scene_revision() {
        let mut chat = AssistantChat::new(None, None, None, None);
        let scene = |chat: &AssistantChat, i: usize| match &chat.entries()[i] {
            ChatEntry::Tip { scene, .. } => *scene,
            _ => unreachable!(),
        };
        chat.push_tip("supports", "Wie weiter?", "Frage", "", vec!["Flacher kippen".into(), "So lassen".into()], vec![None, None]);
        assert_eq!(scene(&chat, 0), None);
        chat.bind_tip_scene(3);
        chat.push_tip("supports", "Und jetzt?", "Frage", "", vec!["A".into(), "B".into()], vec![None, None]);
        chat.bind_tip_scene(5);
        chat.bind_tip_scene(9);
        assert_eq!((scene(&chat, 0), scene(&chat, 1)), (Some(3), Some(5)));
    }
}
