//! mslicer-ai: Chat-Leiste rechts (G9) – Unterhaltung mit Claude über die angemeldete
//! Claude-Code-CLI (Backend: [`crate::system::assistant_chat`]).
//!
//! - Angedockt rechts (`SidePanel`, 300 px bis 50 % des Fensters, Breite als Anteil des Fensters
//!   in der Konfiguration, Standard 1/3; Ziehrand links mit Akzentkante, siehe [`resize_edge`]);
//!   die Szene wird schmaler, die Karten bleiben in der Szene. Eingeklappt ein 36-px-Streifen mit
//!   Stern, Punkt für Ungelesenes und Drehsymbol während eines Laufs. ⌘J klappt auf und zu.
//! - Kopf: Status-Pille als einzige Statusangabe (prüft … / nicht angemeldet / verbunden /
//!   arbeitet …); Live-Kanal nur, wenn eine andere Sitzung übernehmen will. Hinweis zum
//!   Abo-Limit, Stopp, Menü „…“ (Neue Unterhaltung, Vorige Szene, …).
//! - Verbinden (G9d): mslicer prüft die Anmeldung selbst (`claude auth status`: beim Start, beim
//!   Aufklappen, wenn das Fenster den Fokus zurückbekommt, alle 3 s solange die Karte sichtbar
//!   ist). Nicht installiert / nicht angemeldet / API-Schlüssel → Karte „Claude mit mslicer
//!   verbinden“ mit drei Schritten statt Leerzustand bzw. Fehlermeldung.
//! - Verlauf: Nachrichten mit einfachem Markdown, Werkzeugschritte je Antwort als eine
//!   aufklappbare Zeile, Systemereignisse grau mittig, Karten als Chip zum Reiter, Vorschläge mit
//!   Antwortknöpfen, Fehler mit „Erneut versuchen“.
//! - Eingabe: ein Kasten im Kartenstil – Textfeld ohne Rahmen, darunter Bezug-Chip
//!   „<Modell> · <Reiter>“ (geht als Kontext mit), Modell bzw. Laufzeit und runder Knopf ↑ / ■.
//!   Enter sendet, ⇧Enter macht einen Zeilenumbruch.

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use egui::{
    Align, Align2, Button, CentralPanel, CollapsingHeader, Color32, Context, CornerRadius,
    CursorIcon, FontId, Frame, Id, Key, KeyboardShortcut, Label, Layout, Margin, Modifiers,
    OpenUrl, Rect, RichText, ScrollArea, Sense, SidePanel, Spinner, Stroke, TextEdit,
    TopBottomPanel, Ui, UiBuilder, LayerId, pos2, vec2,
};
use egui_phosphor::regular::{
    ARROW_DOWN, ARROW_RIGHT, ARROW_UP, CARET_DOWN, CARET_RIGHT, CHECK, COPY,
    CROSSHAIR_SIMPLE, DOTS_THREE, PAPERCLIP,
    PLUGS_CONNECTED, STOP, X,
};

use crate::{
    core::{App, project::model::{ModelId, ToolPart}},
    interface::{
        cards::{self, ASSIST_YELLOW},
        face_pick,
        ribbon::{self, RibbonTab},
        shortcuts,
        signal::{Signal, signal_color},
        theme::ACCENT,
    },
    system::{
        assistant_chat::{
            AssistantChat, Attachment, ChatEntry, ChatError, ChatStatus, Connection, INSTALL_URL,
            Notified, short_tool_name,
        },
        chat_attachments,
        live::{self, Live, LogLevel},
        live_query::TipAction,
    },
};

const PANEL_ID: &str = "mslicer_ai_chat";
const MIN_WIDTH: f32 = 300.0;
/// Größter Anteil der Fensterbreite für die Leiste
const MAX_FRAC: f32 = 0.5;
/// Nachprüfen der Anmeldung, solange die Verbinden-Karte sichtbar ist
const AUTH_POLL: Duration = Duration::from_secs(3);
/// Durchmesser des runden Senden-/Abbrechen-Knopfs
const SEND_SIZE: f32 = 28.0;
const STRIP_WIDTH: f32 = 36.0;
/// Ziehrand der Leiste: Id-Zusatz und halbe Greifbreite (px)
const EDGE_ID: &str = "__edge";
const EDGE_GRAB: f32 = 6.0;
/// Das Eingabefeld wächst bis zu so vielen Zeilen, dann scrollt es.
const INPUT_ROWS: f32 = 6.0;
const INPUT_ID: &str = "mslicer_ai_chat_input";
/// Einträge des Live-Protokolls im Tooltip des Live-Punkts
const LOG_SHOWN: usize = 5;
/// Vorschlags-Chips im Leerzustand
const SUGGESTIONS: usize = 4;

/// Zustand der Chat-Leiste, der nicht gespeichert wird (in `UiState`).
#[derive(Default)]
pub struct ChatUi {
    input: String,
    /// Bezug, den der Nutzer entfernt hat; erscheint wieder, sobald Modell oder Reiter wechseln.
    context_dismissed: Option<String>,
    /// Einträge, die bei aufgeklappter Leiste schon zu sehen waren (Punkt für Ungelesenes).
    seen: usize,
    /// Eingabefeld im nächsten Frame fokussieren
    focus: bool,
    /// Verlauf im nächsten Frame ans Ende scrollen
    scroll_to_end: bool,
    /// Einträge beim letzten Frame, in dem der Verlauf unten stand („↓ Neu“)
    bottom_len: usize,
    /// Fenster hatte im letzten Frame den Fokus (Anmeldeprüfung bei Rückkehr; anfangs `false`
    /// → Prüfung beim App-Start)
    was_focused: bool,
    /// Leiste war im letzten Frame eingeklappt (Prüfung beim Aufklappen)
    was_collapsed: bool,
    /// Anmeldung läuft über das Terminal (Hinweis „/login“ mit Kopierknopf)
    terminal_login: bool,
    /// ORSA: angehängte, noch nicht gesendete Dateien (Kopien in `uploads/`)
    attachments: Vec<Attachment>,
    /// ORSA: Meldung zum letzten Anhängen (zu groß, falscher Typ …)
    attach_error: Option<String>,
    /// ORSA: im Dateidialog gewählte Dateien, die [`ui`] im nächsten Frame anhängt
    picked: Vec<PathBuf>,
}

// ---------------------------------------------------------------- Klick-Schutz und -Protokoll

/// Herkunft einer Bedienhandlung (Startvorschlag, Antwort auf eine Rückfrage, Übernehmen bzw.
/// Verwerfen einer Lage-Vorschau) für das Klick-Protokoll im Log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Origin {
    Mouse,
    /// Return bzw. Leertaste auf dem fokussierten Knopf
    Keyboard,
    /// AccessKit-Aktion (Bedienungshilfe, z. B. AXPress)
    Accessibility,
    /// Befehl über den Live-Kanal (MCP-Werkzeug) mit Kennung des Clients
    Tool(String),
}

impl std::fmt::Display for Origin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Mouse => f.write_str("mouse"),
            Self::Keyboard => f.write_str("keyboard (Return)"),
            Self::Accessibility => f.write_str("accessibility (AccessKit)"),
            Self::Tool(client) => write!(f, "tool ({client})"),
        }
    }
}

/// So lange (s) muss ein Knopf sichtbar und bedienbar sein, bevor ein Klick zählt.
pub(crate) const ARM_DELAY: f64 = 0.3;

/// Seit wann ein Knopf zu sehen und bedienbar ist (Zeit und Durchlauf) und wann zuletzt.
#[derive(Clone, Copy)]
struct Shown {
    time: f64,
    pass: u64,
    last: u64,
    enabled: bool,
}

#[derive(Clone, Default)]
struct ShownButtons(std::collections::HashMap<Id, Shown>);

/// P1: Klick auf einen Knopf, der eine Entscheidung trifft (Startvorschlag, Antwort,
/// Übernehmen/Verwerfen) – mit Herkunft, aber nur, wenn der Knopf schon in einem früheren
/// Durchlauf zu sehen und bedienbar war und seitdem mindestens [`ARM_DELAY`] vergangen ist.
/// Klicks und AccessKit-Aktionen auf eben erst erschienene (oder eben erst freigegebene) Knöpfe
/// – etwa eine wiederholte Aktion, die ein neues Element an derselben Stelle bzw. mit derselben
/// Id trifft – werden verworfen und protokolliert. Jeden Frame aufrufen, in dem der Knopf
/// gezeichnet wird (auch ungeklickt); `what` benennt ihn im Log.
pub(crate) fn armed_click(ui: &Ui, resp: &egui::Response, what: &str) -> Option<Origin> {
    let ctx = ui.ctx();
    let now = ctx.input(|i| i.time);
    let pass = ctx.cumulative_pass_nr();
    let enabled = resp.enabled();
    let shown = ctx.data_mut(|d| {
        let map = &mut d.get_temp_mut_or_default::<ShownButtons>(Id::new("orsa_shown_buttons")).0;
        let fresh = Shown { time: now, pass, last: pass, enabled };
        let e = map.entry(resp.id).or_insert(fresh);
        // gesperrt, eben erst freigegeben oder im vorigen Durchlauf nicht gezeichnet → gilt als
        // neu erschienen
        if !enabled || !e.enabled || e.last + 1 < pass {
            *e = fresh;
        }
        e.last = pass;
        let shown = *e;
        if map.len() > 256 {
            map.retain(|_, e| e.last + 2 >= pass);
        }
        shown
    });
    // sichtbare Rückmeldung zu einem eben verworfenen Klick (auch für Bedienungshilfen: der
    // Tooltip steht im AccessKit-Baum)
    let notice = resp.id.with("orsa_click_ignored");
    if let Some(at) = ctx.data(|d| d.get_temp::<f64>(notice)) {
        let left = IGNORED_NOTICE - (now - at);
        if left > 0.0 && resp.enabled() {
            resp.show_tooltip_text(tr!("Not ready yet – please click again."));
            ctx.request_repaint_after(Duration::from_secs_f64(left));
        } else {
            ctx.data_mut(|d| d.remove_temp::<f64>(notice));
        }
    }
    if !resp.clicked() {
        return None;
    }
    let origin = click_origin(ctx, resp);
    // Maßgeblich ist die Zeit seit dem Erscheinen (Eingabezeit des Frames, in dem die Aktion
    // ankommt), nicht die Zahl der Frames dazwischen: Ein Knopf, der im Hintergrundfenster ohne
    // neue Frames schon lange im Baum steht, ist scharf. Nur im Erscheinungs-Frame selbst zählt
    // nie etwas.
    if pass <= shown.pass || now - shown.time < ARM_DELAY {
        tracing::info!(
            "Click ignored ({origin}): {what} – visible for only {:.0} ms",
            (now - shown.time) * 1000.0
        );
        ctx.data_mut(|d| d.insert_temp(notice, now));
        ctx.request_repaint();
        return None;
    }
    ctx.data_mut(|d| d.remove_temp::<f64>(notice));
    Some(origin)
}

/// So lange (s) steht nach einem verworfenen Klick der Hinweis „Noch nicht bereit“ am Knopf.
const IGNORED_NOTICE: f64 = 2.0;

/// Herkunft des Klicks auf `resp` in diesem Durchlauf.
fn click_origin(ctx: &Context, resp: &egui::Response) -> Origin {
    if ctx.input(|i| i.has_accesskit_action_request(resp.id, egui::accesskit::Action::Click)) {
        Origin::Accessibility
    } else if resp.clicked_by(egui::PointerButton::Primary) {
        Origin::Mouse
    } else {
        Origin::Keyboard
    }
}

/// Inhalt mit fester, inhaltsbezogener Id: Die Knöpfe darin bekommen ihre Ids aus `key` statt
/// aus ihrer Position im Verlauf – ein neues Element an derselben Stelle hat eine andere Id.
pub(crate) fn keyed<R>(ui: &mut Ui, key: impl std::hash::Hash, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.scope_builder(UiBuilder::new().id(key), add).inner
}

// ---------------------------------------------------------------- Schnittstelle

/// Kann der Chat Nachrichten senden? Nein ohne CLI, ohne Anmeldung, bei API-Abrechnung oder
/// ohne Live-Kanal (Claudes Ergebnisse kämen nicht an) – dann kopieren die Assistenten-Knöpfe
/// ihren Satz wie bisher.
pub fn usable(app: &App) -> bool {
    let chat = &app.assistant_chat;
    chat.can_send()
        && !matches!(chat.status(), ChatStatus::Error(ChatError::WorkingDir(_)))
        && live::blocked(app).is_none()
}

/// Schickt `text` (mit Bezug, falls nicht entfernt) an Claude und klappt die Leiste auf.
/// `via_button` = über einen Assistenten-Knopf (Zusatz „über Knopf“ im Verlauf).
pub fn send(app: &mut App, ctx: &Context, text: &str, via_button: bool) -> bool {
    send_shown(app, ctx, text, via_button, None)
}

/// Wie [`send`]; im Verlauf steht `shown` statt `text` (Antwort auf eine Rückfrage).
fn send_shown(app: &mut App, ctx: &Context, text: &str, via_button: bool, shown: Option<&str>) -> bool {
    send_files(app, ctx, text, via_button, shown, &[])
}

/// ORSA: Wie [`send_shown`], mit angehängten Dateien.
fn send_files(
    app: &mut App,
    ctx: &Context,
    text: &str,
    via_button: bool,
    shown: Option<&str>,
    attachments: &[Attachment],
) -> bool {
    if live::blocked(app).is_some() {
        return false; // kein Lauf ins Leere
    }
    let full = match active_reference(app, ctx) {
        Some(r) => format!("{} {}", r.prefix(), text.trim()).trim_end().to_owned(),
        None => text.to_owned(),
    };
    app.config.ui.assistant_collapsed = false;
    app.state.chat.scroll_to_end = true;
    app.assistant_chat.send_message(&full, via_button, shown, attachments).is_ok()
}

/// ORSA: Meldet Claude ein Ereignis der App, auch während es arbeitet
/// ([`AssistantChat::notify`]); frei mit Bezug wie [`send`]. `true`: als eigene Blase im
/// Verlauf (sonst sieht der Nutzer es nur an der Systemzeile bzw. Antwort des Vorschlags).
pub fn notify(app: &mut App, ctx: &Context, text: &str) -> bool {
    if !usable(app) {
        return false;
    }
    match app.assistant_chat.is_busy() {
        false => send(app, ctx, text, true),
        true => app.assistant_chat.notify(text) == Ok(Notified::Sent),
    }
}

/// ORSA: Dateien an die nächste Nachricht hängen (Drag & Drop, Dateidialog): Kopie nach
/// `<Arbeitsverzeichnis>/uploads/`; Fehler (zu groß, falscher Typ) stehen unter dem Eingabefeld.
pub fn attach_files(app: &mut App, paths: impl IntoIterator<Item = PathBuf>) {
    let cwd = app.assistant_chat.working_dir();
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
    let st = &mut app.state.chat;
    st.attach_error = None;
    for path in paths {
        match chat_attachments::stage(&cwd, &path, &stamp) {
            Ok(a) => {
                tracing::info!("Chat attachment: {} → {}", path.display(), a.rel);
                st.attachments.push(a);
            }
            Err(err) => {
                tracing::warn!("Chat attachment: {}", err.message());
                st.attach_error = Some(err.message());
            }
        }
    }
    st.focus = true;
    app.config.ui.assistant_collapsed = false;
}

/// ORSA: Teilt fallengelassene Dateien in Anhänge für den Chat (PDF, Bild, Tabelle – nur mit
/// eingeschaltetem Assistenten) und den Rest (Modelle, Projekte, Slices).
pub fn split_attachable(app: &App, paths: Vec<PathBuf>) -> (Vec<PathBuf>, Vec<PathBuf>) {
    match app.config.ui.assistant {
        true => paths.into_iter().partition(|p| chat_attachments::is_attachable(p)),
        false => (Vec::new(), paths),
    }
}

/// Dateidialog „Datei anhängen …“; die Auswahl hängt [`ui`] im nächsten Frame an.
fn pick_attachments(app: &mut App) {
    use crate::task::MultiFileDialog;
    app.tasks.add(MultiFileDialog::pick_files(
        (tr!("Datasheet, image or table"), chat_attachments::EXTENSIONS),
        |app, paths, _| app.state.chat.picked.extend(paths.into_iter().map(Path::to_path_buf)),
    ));
}

/// Setzt `text` ins Eingabefeld (⌥-Klick auf einen Assistenten-Knopf), ohne zu senden.
pub fn put_in_field(app: &mut App, text: &str) {
    app.state.chat.input = text.to_owned();
    app.state.chat.focus = true;
    app.config.ui.assistant_collapsed = false;
}

/// ORSA: Getippter Text, während kein Textfeld den Fokus hat, landet im Chat statt als
/// Szenen-Kürzel zu wirken (eine Testerin tippte „Fasse …“ in die 3D-Ansicht – F teilte das
/// Modell). Läuft vor allen Kürzeln des Frames: nimmt Text, Einfügen (⌘V) und die Texttasten
/// ohne ⌘/Strg aus der Eingabe. Mit Chat-Leiste (eingeklappt: klappt auf) wird der Text ans
/// Eingabefeld angehängt – das erste Zeichen geht nicht verloren – und das Feld fokussiert, ohne
/// Assistent verworfen.
pub fn redirect_typing(app: &mut App, ctx: &Context) {
    let text = take_typed_text(ctx);
    if text.is_empty() || !app.config.ui.assistant {
        return;
    }
    let st = &mut app.state.chat;
    if st.input.is_empty() && text.trim().is_empty() {
        return; // Leertaste allein öffnet nichts
    }
    st.input.push_str(&text);
    st.focus = true;
    app.config.ui.assistant_collapsed = false;
    // Schreibmarke ans Ende, sonst stünde sie an einer alten Stelle im Text
    let id = Id::new(INPUT_ID);
    let mut state = egui::text_edit::TextEditState::load(ctx, id).unwrap_or_default();
    let end = egui::text::CCursor::new(st.input.chars().count());
    state.cursor.set_char_range(Some(egui::text::CCursorRange::one(end)));
    state.store(ctx, id);
}

/// Nimmt getippten Text aus der Eingabe des Frames, falls kein Textfeld den Fokus hat (sonst
/// leer, nichts entfernt): Text- und Einfüge-Ereignisse sowie alle Texttasten ohne ⌘/Strg (auch
/// mit ⇧/⌥) – kein Szenen-Kürzel sieht sie mehr.
pub fn take_typed_text(ctx: &Context) -> String {
    use crate::interface::keybinds::{has_command, is_text_key};
    if ctx.wants_keyboard_input() {
        return String::new();
    }
    let mut text = String::new();
    ctx.input_mut(|i| {
        i.events.retain(|e| match e {
            egui::Event::Text(t) | egui::Event::Paste(t) => {
                text.push_str(t);
                false
            }
            egui::Event::Key { key, modifiers, .. } => !(is_text_key(*key) && !has_command(modifiers)),
            _ => true,
        })
    });
    text
}

/// Pro Frame vor der Szene: Leiste bzw. Streifen. Assistent aus → keine Leiste, kein Prozess.
pub fn ui(app: &mut App, ctx: &Context) {
    if !app.config.ui.assistant {
        app.assistant_chat.shutdown();
        return;
    }
    shortcut(app, ctx);
    auth_checks(app, ctx);
    let picked = std::mem::take(&mut app.state.chat.picked);
    if !picked.is_empty() {
        attach_files(app, picked);
    }
    let len = app.assistant_chat.entries().len();
    app.state.chat.seen = app.state.chat.seen.min(len);
    if app.config.ui.assistant_collapsed {
        strip(app, ctx);
    } else {
        panel(app, ctx);
        app.state.chat.seen = app.assistant_chat.entries().len();
    }
}

/// ⌘J: eingeklappt → aufklappen und Feld fokussieren; Feld fokussiert → einklappen; sonst
/// Fokus ins Feld.
fn shortcut(app: &mut App, ctx: &Context) {
    if !ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::J)) {
        return;
    }
    let id = Id::new(INPUT_ID);
    let cfg = &mut app.config.ui;
    if cfg.assistant_collapsed {
        cfg.assistant_collapsed = false;
        app.state.chat.focus = true;
    } else if ctx.memory(|m| m.has_focus(id)) {
        cfg.assistant_collapsed = true;
        ctx.memory_mut(|m| m.surrender_focus(id));
    } else {
        app.state.chat.focus = true;
    }
}

/// Anmeldung prüfen (`claude auth status` im Hintergrund, nie zwei gleichzeitig): beim
/// App-Start, beim Aufklappen der Leiste, wenn das Fenster den Fokus zurückbekommt, und alle
/// 3 s, solange die Verbinden-Karte sichtbar ist.
fn auth_checks(app: &mut App, ctx: &Context) {
    let collapsed = app.config.ui.assistant_collapsed;
    let focused = ctx.input(|i| i.viewport().focused).unwrap_or(true);
    let st = &mut app.state.chat;
    let regained = focused && !std::mem::replace(&mut st.was_focused, focused);
    let opened = !collapsed && std::mem::replace(&mut st.was_collapsed, collapsed);
    st.was_collapsed = collapsed;
    let chat = &mut app.assistant_chat;
    let card = !collapsed && chat.connection().needs_setup() && chat.auth_checkable();
    let due = card && chat.since_auth_check().is_none_or(|d| d >= AUTH_POLL);
    if regained || opened || due || !chat.auth_checked() {
        chat.check_auth();
    }
    if card || chat.auth_checking() || chat.login_running() {
        ctx.request_repaint_after(Duration::from_millis(300));
    }
    if chat.connection() == Connection::Connected {
        st.terminal_login = false;
    }
}

/// Bezug der nächsten Nachricht: gewähltes (bzw. einziges) Modell und aktiver Reiter.
struct Reference {
    model: Option<String>,
    tab: &'static str,
}

impl Reference {
    fn label(&self) -> String {
        match &self.model {
            Some(model) => format!("{model} · {}", self.tab),
            None => self.tab.to_owned(),
        }
    }

    /// „[Kontext: Modell X, Reiter Y]“
    fn prefix(&self) -> String {
        let tab = format!("{} {}", tr!("Tab"), self.tab);
        let inner = match &self.model {
            Some(model) => format!("{} {model}, {tab}", tr!("Model")),
            None => tab,
        };
        format!("[{}: {inner}]", tr!("Context"))
    }
}

fn reference(app: &App, ctx: &Context) -> Reference {
    Reference {
        model: cards::focus_model(app).map(|i| app.project.models[i].name.clone()),
        tab: cards::tab_name(ribbon::active_tab(ctx)),
    }
}

fn active_reference(app: &App, ctx: &Context) -> Option<Reference> {
    let r = reference(app, ctx);
    (app.state.chat.context_dismissed.as_deref() != Some(r.label().as_str())).then_some(r)
}

/// Trennt den Bezug „[Kontext: …] “ vom Text einer gesendeten Nachricht.
fn split_context(text: &str) -> (Option<&str>, &str) {
    for word in [tr!("Context"), "Context"] {
        let rest = (text.strip_prefix('['))
            .and_then(|r| r.strip_prefix(word))
            .and_then(|r| r.strip_prefix(": "));
        if let Some(rest) = rest
            && let Some(end) = rest.find(']')
        {
            return (Some(&rest[..end]), rest[end + 1..].trim_start());
        }
    }
    (None, text)
}

fn tab_from_key(key: &str) -> Option<RibbonTab> {
    Some(match key {
        "model" => RibbonTab::Model,
        "orient" => RibbonTab::Orient,
        "supports" => RibbonTab::Supports,
        "slice" => RibbonTab::Slice,
        "print" => RibbonTab::Print,
        "tools" => RibbonTab::Tools,
        "view" => RibbonTab::View,
        _ => return None,
    })
}

fn unread(app: &App) -> bool {
    let entries = app.assistant_chat.entries();
    entries[app.state.chat.seen.min(entries.len())..]
        .iter()
        .any(|e| !matches!(e, ChatEntry::System(_) | ChatEntry::User { .. }))
}

fn ok_color(ui: &Ui) -> Color32 {
    match ui.visuals().dark_mode {
        true => Color32::from_rgb(108, 186, 72),
        false => Color32::from_rgb(46, 125, 50),
    }
}

/// Rot für Fehlerzeilen (≥ 4,5 : 1 gegen den Panel-Grund in beiden Modi).
fn error_color(ui: &Ui) -> Color32 {
    match ui.visuals().dark_mode {
        true => Color32::from_rgb(255, 128, 118),
        false => Color32::from_rgb(178, 34, 34),
    }
}

/// „0:42“
fn mmss(d: Duration) -> String {
    let s = d.as_secs();
    format!("{}:{:02}", s / 60, s % 60)
}

/// „12 s“ bzw. „1:05 min“
fn seconds(d: Duration) -> String {
    match d.as_secs() {
        s if s < 60 => format!("{s} s"),
        _ => format!("{} min", mmss(d)),
    }
}

// ---------------------------------------------------------------- Streifen und Leiste

fn strip(app: &mut App, ctx: &Context) {
    let busy = app.assistant_chat.is_busy();
    let unread = unread(app);
    let mut open = false;
    SidePanel::right("mslicer_ai_chat_strip")
        .resizable(false)
        .exact_width(STRIP_WIDTH)
        .frame(Frame::new().fill(ctx.style().visuals.panel_fill))
        .show(ctx, |ui| {
            let rect = ui.max_rect();
            let resp = ui.interact(rect, Id::new("mslicer_ai_chat_strip_click"), Sense::click());
            if resp.hovered() {
                let hover = ui.visuals().widgets.hovered.weak_bg_fill;
                ui.painter().rect_filled(rect, 0.0, hover);
            }
            let star = pos2(rect.center().x, rect.top() + 24.0);
            cards::star(ui, star, 8.0, ASSIST_YELLOW);
            if unread {
                ui.painter()
                    .circle_filled(star + vec2(8.0, -8.0), 4.0, ACCENT);
            }
            if busy {
                let r = Rect::from_center_size(star + vec2(0.0, 28.0), vec2(16.0, 16.0));
                ui.put(r, Spinner::new().size(14.0));
            }
            open = (resp.on_hover_cursor(CursorIcon::PointingHand))
                .on_hover_text(tr!("Chat with Claude (⌘J)"))
                .clicked();
        });
    if open {
        app.config.ui.assistant_collapsed = false;
        app.state.chat.focus = true;
    }
}

/// Breite der Leiste aus dem gespeicherten Anteil (300 px bis 50 % des Fensters).
pub(crate) fn panel_width(frac: f32, total: f32) -> f32 {
    let frac = if frac.is_finite() && frac > 0.0 { frac } else { 1.0 / 3.0 };
    (frac.min(MAX_FRAC) * total).clamp(MIN_WIDTH, (total * MAX_FRAC).max(MIN_WIDTH))
}

/// Die Leiste. Ihre Breite kommt in jedem Frame aus `chat_width_frac` (`exact_width`), nicht aus
/// dem Rechteck, das egui sich vom letzten Frame merkt: Dieses wuchs mit überbreitem Inhalt Frame
/// für Frame bis zum Maximum von 50 % – die Leiste „sprang zurück“. Gezogen wird am eigenen
/// Ziehrand ([`resize_edge`]); seine Antwort aus diesem Frame setzt die Breite hier ohne Verzug.
fn panel(app: &mut App, ctx: &Context) {
    let id = Id::new(PANEL_ID);
    let content = ctx.content_rect();
    let total = content.width();
    let max = (total * MAX_FRAC).max(MIN_WIDTH);
    if total > 0.0
        && let Some(edge) = ctx.read_response(id.with(EDGE_ID))
        && edge.dragged()
        && let Some(pointer) = edge.interact_pointer_pos()
    {
        let w = (content.right() - pointer.x).clamp(MIN_WIDTH, max);
        app.config.ui.chat_width_frac = (w / total).min(MAX_FRAC);
    }
    let width = panel_width(app.config.ui.chat_width_frac, total);
    let resp = SidePanel::right(id)
        .resizable(false)
        .exact_width(width)
        .frame(Frame::new().fill(ctx.style().visuals.panel_fill))
        .show(ctx, |ui| {
            TopBottomPanel::top("mslicer_ai_chat_head")
                .frame(Frame::new().inner_margin(Margin {
                    left: 12,
                    right: 8,
                    top: 8,
                    bottom: 8,
                }))
                .show_inside(ui, |ui| header(app, ui));
            TopBottomPanel::bottom("mslicer_ai_chat_input")
                .frame(Frame::new().inner_margin(Margin::same(10)))
                .show_inside(ui, |ui| input(app, ui));
            CentralPanel::default()
                .frame(Frame::new().inner_margin(Margin {
                    left: 12,
                    right: 6,
                    top: 0,
                    bottom: 0,
                }))
                .show_inside(ui, |ui| history(app, ui));
        });
    ctx.data_mut(|d| d.insert_temp(id.with(EDGE_ID), Some(resp.response.rect)));
}

/// Ziehrand am linken Rand der Leiste. Wird nach der Szene aufgerufen
/// ([`crate::interface::ui`]): egui gibt einen Zug dem zuletzt angemeldeten Widget unter dem
/// Zeiger. Der eingebaute Rand von `SidePanel` liegt unter der 3D-Ansicht (diese sieht Klick und
/// Zug über die ganze Fläche) – auf deren Seite drehte ein Zug am Rand die Kamera statt die
/// Leiste zu verbreitern. Greifbar ± [`EDGE_GRAB`] px, bei Berührung eine Kante in Akzentfarbe
/// und der Ziehcursor.
pub fn resize_edge(ctx: &Context) {
    let id = Id::new(PANEL_ID).with(EDGE_ID);
    // nur in Frames, in denen die Leiste gezeigt wurde
    let Some(panel) = ctx.data_mut(|d| d.remove_temp::<Option<Rect>>(id)).flatten() else {
        return;
    };
    if !panel.is_positive() {
        return;
    }
    let x = panel.left();
    let grab = ctx.style().interaction.resize_grab_radius_side.max(EDGE_GRAB);
    let rect = Rect::from_x_y_ranges(x - grab..=x + grab, panel.y_range());
    let ui = Ui::new(
        ctx.clone(),
        id.with("ui"),
        UiBuilder::new().layer_id(LayerId::background()).max_rect(rect),
    );
    let resp = ui.interact(rect, id, Sense::drag());
    if resp.hovered() || resp.dragged() {
        ctx.set_cursor_icon(CursorIcon::ResizeHorizontal);
        let width = if resp.dragged() { 3.0 } else { 2.0 };
        // Kante innen an der Leiste, über der Szene und dem Inhalt der Leiste
        let line = x + 0.5 * width;
        ui.painter().vline(line, panel.y_range(), Stroke::new(width, ACCENT));
    }
}

// ---------------------------------------------------------------- Kopf

enum HeadAction {
    Reset,
    Restore,
    Copy,
    Logs(bool),
    Collapse,
    Stop,
    TakeOver(String),
    /// Live-Kanal erneut starten
    RetryLive,
}

fn header(app: &mut App, ui: &mut Ui) {
    let mut action = None;
    let chat = &app.assistant_chat;
    let busy = chat.is_busy();
    let weak = ui.visuals().weak_text_color();

    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(16.0, 20.0), Sense::hover());
        cards::star(ui, r.center(), 7.0, ASSIST_YELLOW);
        ui.label(RichText::new("Claude").strong().size(14.0));
        status_pill(ui, chat, live::blocked(app).is_some());
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let menu = ui
                .add(Button::new(RichText::new(DOTS_THREE).size(16.0)).frame(false))
                .on_hover_text(tr!("More"));
            egui::Popup::menu(&menu).show(|ui| {
                ui.button(tr!("New Conversation"))
                    .on_hover_text(tr!(
                        "Ends this conversation and starts a new one for this project."
                    ))
                    .clicked()
                    .then(|| action = Some(HeadAction::Reset));
                let prev = app.live.as_ref().is_some_and(Live::has_previous_scene);
                ui.add_enabled(prev, Button::new(tr!("Previous Scene")))
                    .on_hover_text(tr!(
                        "Restores the scene before the last change by the assistant."
                    ))
                    .clicked()
                    .then(|| action = Some(HeadAction::Restore));
                ui.button(tr!("Copy Conversation"))
                    .clicked()
                    .then(|| action = Some(HeadAction::Copy));
                ui.separator();
                let mut logs = app.config.ui.logs;
                ui.checkbox(&mut logs, tr!("Log Window"))
                    .changed()
                    .then(|| action = Some(HeadAction::Logs(logs)));
                ui.button(tr!("Collapse Bar"))
                    .on_hover_text(crate::interface::keybinds::command_label("J"))
                    .clicked()
                    .then(|| action = Some(HeadAction::Collapse));
                ui.separator();
                // nur Anzeige: laufendes Modell (Init), sonst eingestelltes, sonst Standard
                let model = chat.model().unwrap_or(tr!("Default"));
                ui.add(Label::new(
                    RichText::new(format!("{}: {model}", tr!("Model"))).color(weak),
                ))
                .on_hover_text(tr!("Change in the settings (⌘,)."));
            });
            if busy {
                ui.add(Button::new(RichText::new(STOP).size(14.0)).frame(false))
                    .on_hover_text(tr!("Stop Claude"))
                    .clicked()
                    .then(|| action = Some(HeadAction::Stop));
            }
        });
    });

    if let Some(err) = live::blocked(app) {
        ui.add_space(4.0);
        live_blocked(ui, err, &mut action);
    }

    // Live-Kanal nur, wenn er den Nutzer betrifft: eine andere Sitzung möchte die Szene steuern
    // bzw. steuert sie und hält den Chat davon ab. Im Normalbetrieb (der Chat steuert, oder es ist
    // noch niemand verbunden) keine eigene Zeile – den Status trägt allein die Pille.
    if let Some(live) = app.live.as_ref()
        && let Some(client) = live.pending_client()
    {
        ui.horizontal_wrapped(|ui| {
            let warn = crate::interface::theme::warn_text_for(ui.visuals());
            let text = if client.starts_with(live::CHAT_CLIENT_PREFIX) {
                let owner = live.owner().unwrap_or_default();
                format!("{} ({owner}) –", tr!("Another session controls the scene"))
            } else {
                format!("{client} {}", tr!("wants to take over the scene –"))
            };
            ui.label(RichText::new(text).size(12.0).color(warn))
                .on_hover_ui(|ui| live_tooltip(ui, live));
            ui.small_button(tr!("Take Over"))
                .on_hover_text(tr!("Gives this session the right to change the scene."))
                .clicked()
                .then(|| action = Some(HeadAction::TakeOver(client.clone())));
        });
    }

    if let Some(hint) = setup_hint(chat) {
        ui.add_space(4.0);
        let warn = crate::interface::theme::warn_text_for(ui.visuals());
        Frame::new()
            .stroke(Stroke::new(1.0_f32, warn))
            .corner_radius(CornerRadius::same(4))
            .inner_margin(Margin::symmetric(8, 6))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add(Label::new(RichText::new(hint).size(12.0).color(warn)).wrap());
            });
    }

    let ctx = ui.ctx().clone();
    match action {
        Some(HeadAction::Reset) => app.assistant_chat.reset(),
        Some(HeadAction::Restore) => live::restore_previous_scene(app),
        Some(HeadAction::Copy) => ctx.copy_text(transcript_text(app.assistant_chat.entries())),
        Some(HeadAction::Logs(on)) => app.config.ui.logs = on,
        Some(HeadAction::Collapse) => app.config.ui.assistant_collapsed = true,
        Some(HeadAction::Stop) => app.assistant_chat.cancel(),
        Some(HeadAction::RetryLive) => {
            live::connect(app);
        }
        Some(HeadAction::TakeOver(client)) => {
            if let Some(live) = app.live.as_mut()
                && live.take_over(&client)
            {
                app.assistant_chat
                    .push_system(format!("{} {client}", tr!("Taken over by")));
            }
        }
        None => {}
    }
}

/// Block im Kopf, solange der Live-Kanal nicht läuft: Claudes Ergebnisse kämen in mslicer nicht
/// an, Senden ist gesperrt. Erklärung, „Erneut versuchen“ und der Fehlertext unter „Technische
/// Details“.
fn live_blocked(ui: &mut Ui, err: &live::LiveError, action: &mut Option<HeadAction>) {
    let warn = crate::interface::theme::warn_text_for(ui.visuals());
    let weak = ui.visuals().weak_text_color();
    let (head, hint) = if err.in_use {
        (
            tr!("Claude's results can't be shown – another ORSA instance is probably already running."),
            tr!("Close the other instance and try again."),
        )
    } else {
        (
            tr!("Claude's results can't be shown – the live display could not be started."),
            tr!("Try again; the technical details say what went wrong."),
        )
    };
    Frame::new()
        .stroke(Stroke::new(1.0_f32, warn))
        .corner_radius(CornerRadius::same(4))
        .inner_margin(Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 4.0;
            ui.add(Label::new(RichText::new(head).size(12.0).color(warn)).wrap());
            ui.add(Label::new(RichText::new(hint).size(12.0).color(weak)).wrap());
            if ui.button(tr!("Try Again")).clicked() {
                *action = Some(HeadAction::RetryLive);
            }
            CollapsingHeader::new(RichText::new(tr!("Technical details")).size(11.5).color(weak))
                .id_salt("mslicer_ai_chat_live_error")
                .default_open(false)
                .show(ui, |ui| {
                    ui.add(Label::new(RichText::new(&err.detail).monospace().size(11.0).color(weak)).wrap());
                });
        });
}

/// Status-Pille im Kopf – die einzige Statusangabe des Assistenten (die Titelzeile zeigt keinen
/// eigenen): grau „prüft …“, gelb „nicht installiert“ / „nicht angemeldet“ / „keine Anzeige“
/// (Live-Kanal fehlt), grün „verbunden“, blau „arbeitet …“. Die Farbe trägt der Punkt, der Text
/// bleibt in Textfarbe (Kontrast).
fn status_pill(ui: &mut Ui, chat: &AssistantChat, live_blocked: bool) {
    let weak = ui.visuals().weak_text_color();
    let (text, color) = if chat.is_busy() {
        (tr!("working …"), ACCENT)
    } else if live_blocked {
        (tr!("no display"), ASSIST_YELLOW)
    } else {
        match chat.connection() {
            Connection::Checking => (tr!("checking …"), weak),
            Connection::Missing => (tr!("not installed"), ASSIST_YELLOW),
            Connection::SignedOut { .. } | Connection::ApiKey(_) => {
                (tr!("not signed in"), ASSIST_YELLOW)
            }
            Connection::Connected => (tr!("connected"), ok_color(ui)),
            Connection::Unknown => (tr!("ready"), weak),
        }
    };
    Frame::new()
        .fill(color.gamma_multiply(0.14))
        .stroke(Stroke::new(1.0_f32, color.gamma_multiply(0.5)))
        .corner_radius(CornerRadius::same(9))
        .inner_margin(Margin {
            left: 6,
            right: 8,
            top: 1,
            bottom: 1,
        })
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 5.0;
            let (r, _) = ui.allocate_exact_size(vec2(7.0, 14.0), Sense::hover());
            ui.painter().circle_filled(r.center(), 3.5, color);
            let text_color = ui.visuals().text_color();
            ui.add(Label::new(RichText::new(text).size(11.5).color(text_color)).truncate());
        });
}

/// Hinweis im Kopf: Abo-Limit und fehlendes Arbeitsverzeichnis. Fehlende CLI, Anmeldung und
/// API-Schlüssel erklärt die Verbinden-Karte, andere Fehler stehen im Verlauf.
fn setup_hint(chat: &AssistantChat) -> Option<String> {
    Some(match chat.status() {
        ChatStatus::Error(ChatError::UsageLimit {
            resets: Some(resets),
            ..
        }) => {
            format!(
                "{} {resets}",
                tr!("Subscription limit reached, available again from")
            )
        }
        ChatStatus::Error(ChatError::UsageLimit { resets: None, .. }) => {
            tr!("Subscription limit reached, try again later").to_owned()
        }
        ChatStatus::Error(err @ ChatError::WorkingDir(_)) => err.message(),
        _ => return None,
    })
}

fn level_color(ui: &Ui, level: LogLevel) -> Color32 {
    match level {
        LogLevel::Info => ui.visuals().weak_text_color(),
        LogLevel::Ok => ok_color(ui),
        LogLevel::Warn => crate::interface::theme::warn_text_for(ui.visuals()),
    }
}

/// Tooltip des Live-Punkts: Verbindung, Szene und die letzten Einträge des Live-Protokolls.
fn live_tooltip(ui: &mut Ui, live: &Live) {
    ui.set_max_width(340.0);
    let state = if live.connected() {
        tr!("connected")
    } else {
        tr!("waiting for connection")
    };
    let head = format!(
        "{} · {state} · {} {}",
        tr!("Live channel"),
        tr!("Port"),
        live.port()
    );
    ui.label(RichText::new(head).strong());
    if let Some(title) = live.title() {
        ui.label(RichText::new(title).weak());
    }
    let log = live.log();
    for e in &log[log.len().saturating_sub(LOG_SHOWN)..] {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.label(RichText::new(&e.time).size(12.0).weak());
            let (r, _) = ui.allocate_exact_size(vec2(6.0, 16.0), Sense::hover());
            ui.painter()
                .circle_filled(r.center(), 3.0, level_color(ui, e.level));
            cards::log_text(ui, ui.visuals().text_color(), &e.text);
        });
    }
}

/// Verlauf als Text (Menü › Verlauf kopieren).
fn transcript_text(entries: &[ChatEntry]) -> String {
    let mut out = Vec::new();
    let notes = interim_notes(entries);
    for (i, e) in display_order(entries).into_iter().map(|i| (i, &entries[i])) {
        match e {
            // Zwischenbemerkung wie ein Schritt
            ChatEntry::Assistant(text) if notes[i] => out.push(format!("  · {}", text.trim())),
            ChatEntry::User { text, shown, attachments, .. } => {
                let text = shown.as_deref().unwrap_or(text);
                let files: String = attachments.iter().map(|a| format!(" [{}]", a.name)).collect();
                out.push(format!("{}: {text}{files}", tr!("You")))
            }
            ChatEntry::Assistant(text) => out.push(format!("Claude: {text}")),
            ChatEntry::ToolCall { name, input, .. } => {
                out.push(format!("  · {} {input}", short_tool_name(name)))
            }
            ChatEntry::ToolResult { .. } | ChatEntry::TurnEnd { .. } => {}
            ChatEntry::System(text) => out.push(format!("— {text}")),
            ChatEntry::Error(err) => out.push(format!("! {}", err.message())),
            ChatEntry::Card { title, .. } => out.push(format!("→ {title}")),
            ChatEntry::Tip {
                title,
                kind,
                text,
                answer,
                ..
            } => {
                out.push(format!("[{kind}] {title}: {text}"));
                if let Some(answer) = answer {
                    out.push(format!("  → {answer}"));
                }
            }
        }
    }
    out.join("\n")
}

// ---------------------------------------------------------------- Verlauf

enum Act {
    /// Vorschlags-Chip: wie eine getippte Nachricht senden
    Send(String, Origin),
    /// ORSA (Tankreinigung T1/T5): Chip „Tank reinigen“ – Dialog öffnen (Reiter vorgegeben oder
    /// nach Stand) und, falls der Chat bereit ist, den Satz an Claude schicken
    TankCleaning(String, Option<crate::interface::tank_cleaning::Tab>, Origin),
    /// Antwort auf den Vorschlag (Index, Antwort, Titel, Herkunft des Klicks)
    Answer(usize, String, String, Origin),
    /// Nachricht unverändert erneut senden (Text inkl. Bezug, über Knopf, angezeigter Text,
    /// Anhänge)
    Retry(String, bool, Option<String>, Vec<Attachment>),
    /// Karten-Chip: in den Reiter springen
    Jump(String),
    Restore,
    Reveal(String),
    /// Modell › Modell importieren (Dateidialog)
    Import,
    /// Verbinden-Karte
    Install,
    SignIn,
    Terminal,
    CheckAuth,
    Copy(String),
}

fn history(app: &mut App, ui: &mut Ui) {
    let mut acts = Vec::new();
    let setup = app.assistant_chat.connection().needs_setup();
    // Leerzustand bzw. Verbinden-Karte, solange es nur Systemzeilen gibt (diese stehen darunter)
    // U5: Systemzeilen, deren Verlaufsschritt zurückgenommen ist (⌘Z)
    let undone = undone_lines(&app.assistant_chat, &app.history);
    let entries = app.assistant_chat.entries();
    if entries.iter().all(|e| matches!(e, ChatEntry::System(_))) {
        ScrollArea::vertical()
            .id_salt("mslicer_ai_chat_empty")
            .scroll_source(NO_DRAG_SCROLL)
            .auto_shrink([false, false])
            .stick_to_bottom(true)
            .show(ui, |ui| {
                if setup {
                    ui.add_space(12.0);
                    connect_card(ui, &app.assistant_chat, app.state.chat.terminal_login, &mut acts);
                } else {
                    empty_state(app, ui, &mut acts);
                }
                ui.add_space(12.0);
                for (i, e) in app.assistant_chat.entries().iter().enumerate() {
                    if let ChatEntry::System(text) = e {
                        system_line(ui, text, undone.contains(&i));
                    }
                }
            });
    } else {
        let can_restore = app.live.as_ref().is_some_and(Live::has_previous_scene);
        let preview_open = app.live.as_ref().is_some_and(|l| l.preview().is_some());
        transcript(
            ui,
            &app.assistant_chat,
            &mut app.state.chat,
            can_restore,
            (app.history.state(), preview_open),
            &undone,
            &mut acts,
        );
    }
    if setup {
        ui.ctx().request_repaint_after(AUTH_POLL);
    }

    let ctx = ui.ctx().clone();
    for act in acts {
        match act {
            Act::Send(text, origin) => {
                let sent = send(app, &ctx, &text, false);
                tracing::info!("Starter suggestion \"{text}\" ({origin}){}", if sent { "" } else { " – not sent" });
            }
            Act::TankCleaning(text, tab, origin) => {
                crate::interface::tank_cleaning::open(app, tab);
                let sent = usable(app) && !app.assistant_chat.is_busy() && send(app, &ctx, &text, false);
                tracing::info!("Tank cleaning suggestion \"{text}\" ({origin}){}", if sent { "" } else { " – dialog only" });
            }
            Act::Answer(index, choice, title, origin) => {
                tracing::info!("Answer to question \"{title}\": \"{choice}\" ({origin})");
                // „In der 3D-Ansicht wählen“: Wahlmodus starten; die Nachricht an Claude
                // folgt erst mit „Fertig“
                if let Some(TipAction::PickVisibleFaces(model)) = app.assistant_chat.tip_action(index, &choice) {
                    face_pick::start(app, model.map(ModelId::from_raw), Some(index));
                    continue;
                }
                // Lage-Vorschau: dieselbe Nachricht wie „Übernehmen“/„Verwerfen“ in der Ergebnis-Karte
                let text = match app.assistant_chat.tip_action(index, &choice) {
                    Some(TipAction::ApplyPreview) => crate::interface::scene_hints::preview_message(app, true),
                    Some(TipAction::DiscardPreview) => crate::interface::scene_hints::preview_message(app, false),
                    _ => format!("{choice} ({}: {title})", tr!("Suggestion")),
                };
                let outcome = match app.assistant_chat.tip_action(index, &choice) {
                    Some(TipAction::ApplyPreview) => Some(true),
                    Some(TipAction::DiscardPreview) => Some(false),
                    _ => None,
                };
                // die eigene Blase zeigt nur die gewählte Antwort, Claude bekommt die Frage dazu
                if send_shown(app, &ctx, &text, false, Some(&choice)) {
                    app.assistant_chat.answer_tip(index, &choice);
                    if outcome.is_some() {
                        app.assistant_chat.set_preview_outcome(outcome);
                    }
                }
            }
            Act::Retry(text, via_button, shown, attachments) => {
                if live::blocked(app).is_some() {
                    continue;
                }
                app.state.chat.scroll_to_end = true;
                let _ = app.assistant_chat.send_message(&text, via_button, shown.as_deref(), &attachments);
            }
            Act::Jump(tab) => {
                if let Some(tab) = tab_from_key(&tab) {
                    ribbon::set_active_tab(&ctx, tab);
                }
                app.config.ui.result_card = true;
            }
            Act::Restore => live::restore_previous_scene(app),
            Act::Reveal(path) => reveal(&path),
            Act::Import => (shortcuts::IMPORT_MODEL_SHORTCUT.callback)(app, &ctx),
            Act::Install => ctx.open_url(OpenUrl::new_tab(INSTALL_URL)),
            Act::SignIn => {
                // Anmeldung im Browser über die CLI; geht das nicht, Terminal mit `claude`
                let chat = &mut app.assistant_chat;
                if (chat.login_failed() || !chat.start_login()) && chat.open_login_terminal() {
                    app.state.chat.terminal_login = true;
                }
            }
            Act::Terminal => {
                if app.assistant_chat.open_login_terminal() {
                    app.state.chat.terminal_login = true;
                }
            }
            Act::CheckAuth => app.assistant_chat.check_auth(),
            Act::Copy(text) => ctx.copy_text(text),
        }
    }
}

/// Leerzustand, alles mittig: Stern, Titel, Untertitel, dann Vorschlags-Chips zum aktiven
/// Reiter bzw. ohne Modell ein Hinweis und allgemeine Chips.
fn empty_state(app: &App, ui: &mut Ui, acts: &mut Vec<Act>) {
    let weak = ui.visuals().weak_text_color();
    let model = cards::focus_model(app).map(|i| app.project.models[i].name.clone());
    let enabled = usable(app) && !app.assistant_chat.is_busy();
    let chip = |text: &str| {
        Button::new(RichText::new(text).size(12.5))
            .wrap()
            .corner_radius(CornerRadius::same(12))
    };
    ui.add_space(28.0);
    ui.vertical_centered(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(28.0, 28.0), Sense::hover());
        cards::star(ui, r.center(), 12.0, ASSIST_YELLOW);
        ui.add(Label::new(RichText::new(tr!("Ask Claude about your print")).size(14.0).strong()).wrap());
        ui.add(
            Label::new(
                RichText::new(tr!("Claude works with the ORSA tools: orientation, supports and checks before printing."))
                    .size(12.0)
                    .color(weak),
            )
            .wrap(),
        );
        ui.add_space(14.0);
        ui.spacing_mut().item_spacing.y = 6.0;
        let Some(model) = model else {
            ui.add(
                Label::new(
                    RichText::new(tr!("Import a model first – suggestions will appear here."))
                        .size(12.0)
                        .color(weak),
                )
                .wrap(),
            );
            ui.add_space(4.0);
            let question = tr!("What can ORSA do?");
            starter_chip(ui, question, enabled, acts);
            if ui.add(chip(tr!("Import model …"))).on_hover_text(crate::interface::keybinds::command_label("I")).clicked() {
                acts.push(Act::Import);
            }
            // ORSA (Tankreinigung T1): Wartung geht auch ohne Modell
            tank_chip(ui, tr!("Clean the resin tank"), None, acts);
            return;
        };
        // ORSA (K1-4): Werkzeugteile gewählt (Kalibrier-Testkörper, Griff) – passende Vorschläge
        // statt „Bewerte das Netz …“, „Prüfe die Stützen …“
        let tools = tool_part_kinds(app);
        if !tools.is_empty() {
            for kind in tools {
                match kind {
                    ToolPart::CalibrationBody => starter_chip(ui, tr!("How do I set the exposure times on the printer?"), enabled, acts),
                    ToolPart::TankGrip => tank_chip(ui, tr!("How do I clean the tank?"), Some(crate::interface::tank_cleaning::Tab::Clean), acts),
                }
            }
            return;
        }
        let tab = ribbon::active_tab(ui.ctx());
        for sentence in ribbon::suggestions(tab)
            .into_iter()
            .take(SUGGESTIONS)
        {
            starter_chip(ui, &sentence.replace("{model}", &model), enabled, acts);
        }
        if tab == RibbonTab::Tools {
            tank_chip(ui, tr!("Clean the resin tank"), None, acts);
        }
    });
}

/// ORSA (K1-4): Arten der gewählten Werkzeugteile (ohne Auswahl: die des Modells, auf das sich
/// die Kennzahlen beziehen), je Art einmal.
fn tool_part_kinds(app: &App) -> Vec<ToolPart> {
    let selected: Vec<ModelId> = app.state.selected.selected_models().collect();
    let mut kinds: Vec<ToolPart> = if selected.is_empty() {
        cards::focus_model(app).and_then(|i| app.project.models[i].tool_part).into_iter().collect()
    } else {
        app.project.models.iter().filter(|m| selected.contains(&m.id)).filter_map(|m| m.tool_part).collect()
    };
    kinds.sort_by_key(|k| k.key());
    kinds.dedup();
    kinds
}

/// ORSA (Tankreinigung T1): Chip „Tank reinigen“ – immer bedienbar (öffnet den Dialog auch ohne
/// Chat), feste Id aus dem Text, Klick erst nach [`ARM_DELAY`].
fn tank_chip(ui: &mut Ui, text: &str, tab: Option<crate::interface::tank_cleaning::Tab>, acts: &mut Vec<Act>) {
    let chip = Button::new(RichText::new(text).size(12.5))
        .wrap()
        .corner_radius(CornerRadius::same(12));
    keyed(ui, ("orsa_chat_starter", text), |ui| {
        let resp = ui.add(chip).on_hover_text(tr!("Opens the tank cleaning guide; Claude explains the steps."));
        if let Some(origin) = armed_click(ui, &resp, &format!("Tank cleaning suggestion \"{text}\"")) {
            acts.push(Act::TankCleaning(text.to_owned(), tab, origin));
        }
    });
}

/// Startvorschlag als Chip (feste Id aus dem Text, Klick erst nach [`ARM_DELAY`]).
fn starter_chip(ui: &mut Ui, text: &str, enabled: bool, acts: &mut Vec<Act>) {
    let chip = Button::new(RichText::new(text).size(12.5))
        .wrap()
        .corner_radius(CornerRadius::same(12));
    keyed(ui, ("orsa_chat_starter", text), |ui| {
        let resp = ui.add_enabled(enabled, chip);
        if let Some(origin) = armed_click(ui, &resp, &format!("Starter suggestion \"{text}\"")) {
            acts.push(Act::Send(text.to_owned(), origin));
        }
    });
}

/// Karte „Claude mit mslicer verbinden“ (Zustände 1–3): Einleitung und drei Schritte –
/// installiert → anmelden → automatische Prüfung; Rohtext nur unter „Technische Details“.
fn connect_card(ui: &mut Ui, chat: &AssistantChat, terminal_login: bool, acts: &mut Vec<Act>) {
    let conn = chat.connection();
    let weak = ui.visuals().weak_text_color();
    let (fill, line) = cards::card_colors(ui.visuals().dark_mode);
    let installed = !matches!(conn, Connection::Missing);
    let small = |text: &str, color: Color32| Label::new(RichText::new(text).size(12.0).color(color)).wrap();
    Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0_f32, line))
        .corner_radius(CornerRadius::same(9))
        .inner_margin(Margin::same(12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.0;
            ui.horizontal(|ui| {
                ui.label(RichText::new(PLUGS_CONNECTED).size(15.0).color(ASSIST_YELLOW));
                ui.add(Label::new(RichText::new(tr!("Connect Claude with ORSA")).size(13.0).strong()).wrap());
            });
            ui.add(small(tr!("ORSA uses your Claude subscription through the Claude Code program on this computer. There are no extra costs; requests count towards your subscription limit."), weak));
            ui.add_space(4.0);

            // 1. installiert
            let first = if installed { StepState::Done } else { StepState::Active };
            step(ui, 1, first, |ui| {
                let mut title = tr!("Claude Code is installed").to_owned();
                if let Some(version) = chat.cli_version().filter(|_| installed) {
                    title = format!("{title} ({version})");
                }
                ui.add(Label::new(RichText::new(title).size(12.5).strong()).wrap());
                if !installed {
                    ui.add(small(tr!("Claude Code was not found on this computer."), weak));
                    ui.horizontal_wrapped(|ui| {
                        if ui.button(tr!("Install Claude Code")).on_hover_text(INSTALL_URL).clicked() {
                            acts.push(Act::Install);
                        }
                        if ui.add_enabled(!chat.auth_checking(), Button::new(tr!("Check again"))).clicked() {
                            acts.push(Act::CheckAuth);
                        }
                    });
                }
            });

            // 2. anmelden
            let signed_in = conn == Connection::Connected;
            let second = match (signed_in, installed) {
                (true, _) => StepState::Done,
                (false, true) => StepState::Active,
                (false, false) => StepState::Open,
            };
            step(ui, 2, second, |ui| {
                ui.add(Label::new(RichText::new(tr!("Sign in with your Claude account")).size(12.5).strong()).wrap());
                if !installed || signed_in {
                    return;
                }
                let situation = match &conn {
                    Connection::SignedOut { expired: true } => tr!("Your sign-in has expired."),
                    Connection::ApiKey(_) => tr!("Claude Code uses an API key. ORSA only uses your subscription – sign in with your Claude account."),
                    _ => tr!("Not signed in yet."),
                };
                ui.add(small(situation, ui.visuals().text_color()));
                if terminal_login {
                    ui.horizontal_wrapped(|ui| {
                        ui.add(small(tr!("Type /login in the Terminal"), ui.visuals().text_color()));
                        if ui.small_button(format!("{COPY} /login")).on_hover_text(tr!("Copy")).clicked() {
                            acts.push(Act::Copy("/login".into()));
                        }
                    });
                    if ui.button(tr!("Open Terminal")).clicked() {
                        acts.push(Act::Terminal);
                    }
                } else if chat.login_running() {
                    ui.horizontal_wrapped(|ui| {
                        ui.add(Spinner::new().size(12.0));
                        ui.add(small(tr!("Waiting for the sign-in in the browser …"), weak));
                    });
                    if let Some(url) = chat.login_url() {
                        ui.hyperlink_to(
                            RichText::new(tr!("Browser did not open? Open the sign-in page")).size(12.0),
                            url,
                        );
                    }
                    if ui.small_button(tr!("Open Terminal")).clicked() {
                        acts.push(Act::Terminal);
                    }
                } else {
                    ui.add(small(tr!("A browser window opens; sign in there with your Pro or Max account."), weak));
                    let text = RichText::new(tr!("Sign In")).color(Color32::WHITE);
                    if ui.add(Button::new(text).fill(ACCENT)).clicked() {
                        acts.push(Act::SignIn);
                    }
                }
            });

            // 3. automatische Prüfung
            let third = if signed_in { StepState::Done } else { StepState::Open };
            step(ui, 3, third, |ui| {
                ui.add(Label::new(RichText::new(tr!("ORSA checks the connection")).size(12.5).strong()).wrap());
                ui.horizontal_wrapped(|ui| {
                    if chat.auth_checking() {
                        ui.add(Spinner::new().size(11.0));
                    }
                    ui.add(small(tr!("runs automatically as soon as you are back"), weak));
                });
            });

            let detail = chat.auth_detail();
            let last_error = chat.entries().iter().rev().find_map(|e| match e {
                ChatEntry::Error(err) if is_connection_error(err) => Some(err.message()),
                _ => None,
            });
            let detail = [last_error.unwrap_or_default(), detail]
                .into_iter()
                .filter(|t| !t.trim().is_empty())
                .collect::<Vec<_>>()
                .join("\n\n");
            if !detail.is_empty() {
                CollapsingHeader::new(RichText::new(tr!("Technical details")).size(12.0).color(weak))
                    .id_salt("mslicer_ai_chat_connect_details")
                    .default_open(false)
                    .show(ui, |ui| {
                        ui.add(Label::new(RichText::new(detail).monospace().size(11.0).color(weak)).wrap());
                    });
            }
        });
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StepState {
    Open,
    Active,
    Done,
}

/// Durchmesser der Schritt-Symbole der Verbinden-Karte
const STEP_ICON: f32 = 18.0;

/// Schritt der Verbinden-Karte: Symbol links (offen / aktiv / erledigt), Inhalt rechts.
fn step(ui: &mut Ui, number: u8, state: StepState, add: impl FnOnce(&mut Ui)) {
    ui.horizontal_top(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(STEP_ICON, STEP_ICON), Sense::hover());
        step_icon(ui, rect, number, state);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            add(ui)
        });
    });
}

/// Schritt-Symbol, selbst gezeichnet statt Phosphor-Ziffernglyphe (NUMBER_CIRCLE_THREE kam
/// abgeschnitten und schwarz): offen = grauer Ring mit Nummer, aktiv = Ring und Nummer in
/// Akzentfarbe, erledigt = grüne Scheibe mit Häkchen. Alle gleich groß, Farben aus den Visuals.
fn step_icon(ui: &Ui, rect: Rect, number: u8, state: StepState) {
    let painter = ui.painter();
    let c = rect.center();
    let r = rect.width() / 2.0 - 1.0;
    let dark = ui.visuals().dark_mode;
    match state {
        StepState::Done => {
            painter.circle_filled(c, r, ok_color(ui));
            let fg = if dark { Color32::from_gray(20) } else { Color32::WHITE };
            let pts = vec![
                c + vec2(-0.45 * r, 0.02 * r),
                c + vec2(-0.12 * r, 0.36 * r),
                c + vec2(0.46 * r, -0.34 * r),
            ];
            painter.line(pts, Stroke::new(1.8_f32, fg));
        }
        StepState::Active | StepState::Open => {
            let color = match state {
                // helleres Blau im dunklen Modus (Kontrast ≥ 3 : 1 gegen den Kartengrund)
                StepState::Active if dark => Color32::from_rgb(96, 170, 238),
                StepState::Active => ACCENT,
                _ => ui.visuals().weak_text_color(),
            };
            painter.circle_stroke(c, r - 0.5, Stroke::new(1.5_f32, color));
            let font = FontId::proportional(11.0);
            painter.text(c, Align2::CENTER_CENTER, number.to_string(), font, color);
        }
    }
}

/// Fehler, die die Verbinden-Karte erklärt (CLI fehlt, nicht angemeldet, API-Schlüssel).
fn is_connection_error(err: &ChatError) -> bool {
    matches!(
        err,
        ChatError::NotLoggedIn(_) | ChatError::ApiKeyBilling(_) | ChatError::CliMissing
    )
}

/// Werkzeugschritte einer Antwort (zwischen Nutzernachricht und Zugende).
struct Steps<'a> {
    /// Index des ersten Werkzeugeintrags (dort steht die Zeile)
    at: usize,
    steps: Vec<Step<'a>>,
    /// Kurze Zwischenbemerkungen ([`interim_notes`]) mit der Zahl der Schritte davor
    notes: Vec<(usize, &'a str)>,
    /// Dauer und Fehler des Zuges, falls beendet
    end: Option<(Duration, bool)>,
    running: bool,
}

struct Step<'a> {
    id: &'a str,
    name: &'a str,
    input: &'a str,
    result: Option<(&'a str, bool)>,
}

/// `notes` = [`interim_notes`]; diese Texte stehen im Schritte-Block statt im Verlauf.
fn group_steps<'a>(entries: &'a [ChatEntry], notes: &[bool], busy: bool) -> Vec<Steps<'a>> {
    let mut groups = Vec::new();
    let mut current: Option<Steps> = None;
    // Bemerkung vor dem ersten Werkzeugaufruf des Zuges (die Gruppe entsteht erst mit ihm)
    let mut pending: Vec<&str> = Vec::new();
    for (i, e) in entries.iter().enumerate() {
        match e {
            ChatEntry::User { .. } => {
                groups.extend(current.take());
                pending.clear();
            }
            ChatEntry::Assistant(text) if notes.get(i) == Some(&true) => match current.as_mut() {
                Some(group) => group.notes.push((group.steps.len(), text)),
                None => pending.push(text),
            },
            ChatEntry::ToolCall { id, name, input } => {
                let group = current.get_or_insert_with(|| Steps {
                    at: i,
                    steps: Vec::new(),
                    notes: Vec::new(),
                    end: None,
                    running: false,
                });
                let at = group.steps.len();
                group.notes.extend(pending.drain(..).map(|t| (at, t)));
                group.steps.push(Step {
                    id,
                    name,
                    input,
                    result: None,
                });
            }
            ChatEntry::ToolResult {
                id,
                content,
                is_error,
            } => {
                let step =
                    (current.as_mut()).and_then(|g| g.steps.iter_mut().rev().find(|s| s.id == id));
                if let Some(step) = step {
                    step.result = Some((content, *is_error));
                }
            }
            ChatEntry::TurnEnd { duration, is_error } => {
                pending.clear();
                if let Some(mut group) = current.take() {
                    group.end = Some((*duration, *is_error));
                    groups.push(group);
                }
            }
            _ => {}
        }
    }
    if let Some(mut group) = current {
        group.running = busy;
        groups.push(group);
    }
    groups
}

/// Höchstlänge einer Zwischenbemerkung, die in den Schritte-Block wandert (Zeichen)
const NOTE_MAX_CHARS: usize = 160;

/// Kurze Zwischenbemerkungen zwischen Werkzeugschritten (je Eintrag in `entries`): Claudes
/// Text, auf den im selben Zug noch ein Werkzeugaufruf folgt, steht klein im aufklappbaren
/// Schritte-Block statt als eigener Absatz. Sichtbar bleiben immer
/// - der letzte Text des Zuges (auch wenn danach noch ein Werkzeug läuft; im laufenden Zug
///   wandert ein Text erst in den Schritte-Block, wenn neuer Text kommt – kein Flackern),
/// - längere Texte (über [`NOTE_MAX_CHARS`], mehrzeilig, Liste, Tabelle, Überschrift) und Fragen,
/// - die Begründung direkt vor einer Rückfrage (`ask_choice`) oder Lage-Vorschau: folgt auf den
///   nächsten Werkzeugaufruf eine Karte mit Antwortknöpfen ([`ChatEntry::Tip`]).
fn interim_notes(entries: &[ChatEntry]) -> Vec<bool> {
    let mut notes = vec![false; entries.len()];
    let mut start = 0;
    for end in 0..=entries.len() {
        let boundary = entries
            .get(end)
            .is_none_or(|e| matches!(e, ChatEntry::User { .. } | ChatEntry::TurnEnd { .. }));
        if boundary {
            mark_notes(&entries[start..end], &mut notes[start..end]);
            start = end + 1;
        }
    }
    notes
}

/// [`interim_notes`] für einen Zug.
fn mark_notes(turn: &[ChatEntry], notes: &mut [bool]) {
    let last_text = turn
        .iter()
        .rposition(|e| matches!(e, ChatEntry::Assistant(_)));
    for (j, e) in turn.iter().enumerate() {
        let ChatEntry::Assistant(text) = e else {
            continue;
        };
        if Some(j) == last_text || !is_short_note(text) {
            continue;
        }
        let mut calls = (j + 1..turn.len()).filter(|&k| matches!(turn[k], ChatEntry::ToolCall { .. }));
        let Some(next) = calls.next() else {
            continue;
        };
        if matches!(&turn[next], ChatEntry::ToolCall { name, .. } if short_tool_name(name) == "ask_choice") {
            continue;
        }
        let until = calls.next().unwrap_or(turn.len());
        if turn[j + 1..until].iter().any(|e| matches!(e, ChatEntry::Tip { .. })) {
            continue;
        }
        notes[j] = true;
    }
}

/// Kurz genug für eine Zwischenbemerkung: eine Zeile bis [`NOTE_MAX_CHARS`] Zeichen, keine
/// Liste, Tabelle oder Überschrift und keine Frage.
fn is_short_note(text: &str) -> bool {
    let text = text.trim();
    !text.is_empty()
        && text.chars().count() <= NOTE_MAX_CHARS
        && !text.contains('\n')
        && !text.ends_with('?')
        && heading(text).is_none()
        && list_item(text).is_none()
        && !text.starts_with('|')
}

/// Anzeigereihenfolge des Verlaufs (Indizes in `entries`; Karten-Verweise nur am letzten Zug,
/// je Reiter einmal). Innerhalb eines Zuges (eigene
/// Nachricht bis Zugende) stehen Systemzeilen und Karten-Verweise nicht verstreut, sondern
/// gesammelt am Ende des Zuges, je Ereignisart bzw. Reiter nur der letzte Stand – erst die
/// Systemzeilen, dann die Karten, zuletzt Claudes Rückfragen (alle, in ihrer Reihenfolge): eine
/// Frage kommt per Werkzeug, oft vor dem Text mit der Begründung, gehört aber unter ihn. Läuft
/// der Zug noch, steht diese Fußzeile unten.
fn display_order(entries: &[ChatEntry]) -> Vec<usize> {
    let mut order = Vec::with_capacity(entries.len());
    let mut i = 0;
    while i < entries.len() {
        if !matches!(entries[i], ChatEntry::User { .. }) {
            order.push(i);
            i += 1;
            continue;
        }
        // Zug: bis einschließlich Zugende bzw. bis vor die nächste eigene Nachricht
        let mut end = i + 1;
        while end < entries.len() {
            match entries[end] {
                ChatEntry::User { .. } => break,
                ChatEntry::TurnEnd { .. } => {
                    end += 1;
                    break;
                }
                _ => end += 1,
            }
        }
        let mut footer: Vec<usize> = Vec::new();
        let mut tips: Vec<usize> = Vec::new();
        for j in i..end {
            match footer_key(&entries[j]) {
                Some(key) => {
                    footer.retain(|&k| footer_key(&entries[k]) != Some(key));
                    footer.push(j);
                }
                None if matches!(entries[j], ChatEntry::Tip { .. }) => tips.push(j),
                None => order.push(j),
            }
        }
        footer.sort_by_key(|&k| matches!(entries[k], ChatEntry::Card { .. }));
        order.extend(footer);
        order.extend(tips);
        i = end;
    }
    // T22: Sprungknöpfe zu den Karten nur am letzten Zug (ab der letzten eigenen Nachricht), je
    // Reiter nur der letzte – ältere stünden nach jeder Szene erneut zwischen Antwort und Frage
    let last_user = entries.iter().rposition(|e| matches!(e, ChatEntry::User { .. }));
    order.retain(|&k| match &entries[k] {
        ChatEntry::Card { tab, .. } => {
            last_user.is_none_or(|u| k > u)
                && !entries[k + 1..].iter().any(|e| matches!(e, ChatEntry::Card { tab: t, .. } if t == tab))
        }
        _ => true,
    });
    order
}

/// Schlüssel der Fußzeile eines Zuges: Karten je Reiter, Systemzeilen ohne Uhrzeit und ohne
/// Klammerzusatz („Szene aktualisiert (3 Objekte)“ → „Szene aktualisiert“).
fn footer_key(entry: &ChatEntry) -> Option<(bool, &str)> {
    match entry {
        ChatEntry::Card { tab, .. } => Some((true, tab)),
        ChatEntry::System(text) => {
            let text = text.split_once(" · ").map_or(text.as_str(), |(_, t)| t);
            let text = match text.strip_suffix(')').and_then(|t| t.rfind(" (")) {
                Some(at) => &text[..at],
                None => text,
            };
            Some((false, text))
        }
        _ => None,
    }
}

/// „generate_supports, render …“ (verschiedene Werkzeuge in Reihenfolge, höchstens zwei)
fn step_names(steps: &[Step]) -> String {
    let mut names: Vec<&str> = Vec::new();
    for s in steps {
        let name = short_tool_name(s.name);
        if !names.contains(&name) {
            names.push(name);
        }
    }
    let more = names.len() > 2;
    names.truncate(2);
    let mut out = names.join(", ");
    if more {
        out.push_str(" …");
    }
    out
}

/// Scrollen per Mausrad, Trackpad und Rollbalken, nicht per Ziehen (siehe [`transcript_area`]).
const NO_DRAG_SCROLL: egui::scroll_area::ScrollSource =
    egui::scroll_area::ScrollSource { drag: false, ..egui::scroll_area::ScrollSource::ALL };

/// Scrollbereich des Verlaufs. Ohne „Ziehen zum Scrollen“: Das legt egui als Fläche über den
/// ganzen Inhalt, im AccessKit-Baum nach ihm – die Trefferprüfung der Bedienungshilfen (Element
/// an einer Stelle, dann AXPress) landete auf dieser Fläche statt auf dem Antwortknopf, sobald der
/// Verlauf scrollt (H2). Mausrad, Trackpad und Rollbalken scrollen weiter.
fn transcript_area() -> ScrollArea {
    ScrollArea::vertical()
        .id_salt("mslicer_ai_chat_history")
        .scroll_source(NO_DRAG_SCROLL)
        .stick_to_bottom(true)
        .auto_shrink([false, false])
}

/// `scene` = aktueller Inhalts-Stand der Szene ([`crate::core::history::History::state`]) und ob
/// eine Lage-Vorschau offen ist.
fn transcript(
    ui: &mut Ui,
    chat: &AssistantChat,
    st: &mut ChatUi,
    can_restore: bool,
    (scene, preview_open): (u64, bool),
    undone: &std::collections::HashSet<usize>,
    acts: &mut Vec<Act>,
) {
    let entries = chat.entries();
    let busy = chat.is_busy();
    let notes = interim_notes(entries);
    let groups = group_steps(entries, &notes, busy);
    let last_error = entries
        .iter()
        .rposition(|e| matches!(e, ChatEntry::Error(_)));
    let last_tip = entries
        .iter()
        .rposition(|e| matches!(e, ChatEntry::Tip { .. }));
    let scroll_to_end = std::mem::take(&mut st.scroll_to_end);
    let setup = chat.connection().needs_setup();
    let terminal_login = st.terminal_login;

    let out = transcript_area()
        .show(ui, |ui| {
            ui.add_space(10.0);
            ui.spacing_mut().item_spacing.y = 8.0;
            let mut groups = groups.iter().peekable();
            let mut last_user: Option<Sent> = None;
            let mut last_context: Option<&str> = None;
            for i in display_order(entries) {
                let e = &entries[i];
                match e {
                    ChatEntry::User { text, via_button, shown, attachments } => {
                        last_user = Some((text, *via_button, shown.as_deref(), attachments));
                        // Bezug nur zeigen, wenn er sich seit der letzten eigenen Nachricht geändert hat
                        let context = split_context(text).0;
                        let show_context = context.is_some() && context != last_context;
                        last_context = context.or(last_context);
                        attachment_chips(ui, attachments, acts);
                        if !split_context(text).1.trim().is_empty() || shown.is_some() {
                            user_bubble(ui, text, shown.as_deref(), *via_button, show_context);
                        }
                    }
                    // Zwischenbemerkung: steht im Schritte-Block
                    ChatEntry::Assistant(_) if notes[i] => {}
                    ChatEntry::Assistant(text) => markdown(ui, text, acts),
                    ChatEntry::ToolCall { .. } | ChatEntry::ToolResult { .. } => {
                        if let Some(group) = groups.next_if(|g| g.at == i) {
                            steps_row(ui, group);
                        }
                    }
                    ChatEntry::TurnEnd { .. } => {}
                    ChatEntry::System(text) => system_line(ui, text, undone.contains(&i)),
                    ChatEntry::Error(err) => {
                        let retry = (Some(i) == last_error && !busy && !setup)
                            .then_some(last_user)
                            .flatten();
                        if is_connection_error(err) {
                            not_sent_row(ui, retry, acts);
                        } else {
                            error_row(ui, i, err, retry, acts);
                        }
                    }
                    ChatEntry::Card { tab, title } => card_chip(ui, tab, title, acts),
                    ChatEntry::Tip {
                        title,
                        kind,
                        text,
                        options,
                        answer,
                        ..
                    } => {
                        let restore = can_restore && Some(i) == last_tip;
                        // ORSA: Vorschau schon entschieden (auch während Claude noch arbeitet) →
                        // „✓ Bereits übernommen“ statt Knöpfen
                        let settled = preview_settled(e, preview_open, chat.preview_outcome());
                        let answer = answer.as_deref().or(match settled {
                            Some(Settled::Done(label)) => Some(label),
                            _ => None,
                        });
                        let inactive = match settled {
                            Some(Settled::NoPreview) => Some(Inactive::NoPreview),
                            _ => tip_inactive(entries, i, scene),
                        };
                        let tip = TipView {
                            index: i,
                            title,
                            kind,
                            text,
                            options,
                            answer,
                            inactive,
                        };
                        tip_block(ui, &tip, busy, restore, acts);
                    }
                }
            }
            if setup {
                connect_card(ui, chat, terminal_login, acts);
            }
            ui.add_space(4.0);
            if scroll_to_end {
                ui.scroll_to_cursor(Some(Align::BOTTOM));
            }
        });

    // „↓ Neu“, wenn hochgescrollt und Neues dazugekommen ist
    let at_bottom = out.state.offset.y + out.inner_rect.height() >= out.content_size.y - 4.0;
    if at_bottom || scroll_to_end {
        st.bottom_len = entries.len();
    } else if entries.len() > st.bottom_len {
        let center = pos2(out.inner_rect.center().x, out.inner_rect.bottom() - 22.0);
        let button = Button::new(RichText::new(format!("{ARROW_DOWN} {}", tr!("New"))).size(12.0))
            .fill(ACCENT)
            .corner_radius(CornerRadius::same(12));
        let r = Rect::from_center_size(center, vec2(76.0, 24.0));
        if ui.put(r, button).clicked() {
            st.scroll_to_end = true;
        }
    }
}

/// Gesendete eigene Nachricht für „Erneut senden“: Text inkl. Bezug, über Knopf, angezeigter Text.
type Sent<'a> = (&'a str, bool, Option<&'a str>, &'a [Attachment]);

/// Eigene Nachricht: rechtsbündig mit hellem Grund; Bezug (nur wenn `show_context`) klein darüber,
/// „über Knopf“ darunter. `shown` ersetzt den Text (ohne Bezug) in der Blase.
fn user_bubble(ui: &mut Ui, text: &str, shown: Option<&str>, via_button: bool, show_context: bool) {
    let (context, body) = split_context(text);
    let body = shown.unwrap_or(body);
    let weak = ui.visuals().weak_text_color();
    let max_w = ui.available_width() * 0.85;
    ui.with_layout(Layout::top_down(Align::Max), |ui| {
        Frame::new()
            .fill(ui.visuals().widgets.inactive.weak_bg_fill)
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::symmetric(10, 6))
            .show(ui, |ui| {
                ui.set_max_width(max_w);
                ui.with_layout(Layout::top_down(Align::Min), |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    if let Some(context) = context.filter(|_| show_context) {
                        ui.add(Label::new(RichText::new(context).size(10.5).color(weak)).wrap());
                    }
                    let body = displayable(ui, body, &FontId::proportional(13.0));
                    ui.add(Label::new(RichText::new(body).size(13.0)).wrap());
                });
            });
        if via_button {
            ui.label(RichText::new(tr!("via button")).size(11.0).color(weak));
        }
    });
}

/// ORSA: Angehängte Dateien einer eigenen Nachricht als Chips „📎 Name“ (rechtsbündig über der
/// Blase); Klick zeigt die Kopie im Finder.
fn attachment_chips(ui: &mut Ui, attachments: &[Attachment], acts: &mut Vec<Act>) {
    if attachments.is_empty() {
        return;
    }
    ui.with_layout(Layout::top_down(Align::Max), |ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        for a in attachments {
            let chip = Button::new(RichText::new(format!("{PAPERCLIP} {}", a.name)).size(12.0))
                .corner_radius(CornerRadius::same(10));
            let resp = ui.add(chip).on_hover_text(format!(
                "{}\n{}",
                a.rel,
                tr!("Click to show it in the Finder.")
            ));
            if resp.clicked() {
                acts.push(Act::Reveal(a.path.to_string_lossy().into_owned()));
            }
        }
    });
}

/// ORSA: Noch nicht gesendete Anhänge im Eingabekasten, je mit × zum Entfernen. → Index des
/// entfernten Anhangs.
fn staged_chips(ui: &mut Ui, attachments: &[Attachment]) -> Option<usize> {
    let weak = ui.visuals().weak_text_color();
    let mut removed = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
        for (i, a) in attachments.iter().enumerate() {
            Frame::new()
                .fill(ui.visuals().faint_bg_color)
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin { left: 8, right: 4, top: 1, bottom: 1 })
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        ui.label(RichText::new(PAPERCLIP).size(11.5).color(weak));
                        ui.add(Label::new(RichText::new(&a.name).size(11.5)).truncate())
                            .on_hover_text(&a.rel);
                        let remove = Button::new(RichText::new(X).size(11.5)).frame(false).small();
                        let resp = keyed(ui, ("orsa_chat_attachment", &a.rel), |ui| ui.add(remove));
                        let label = format!("{}: {}", tr!("Remove attachment"), a.name);
                        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &label));
                        if resp.on_hover_text(tr!("Remove attachment")).clicked() {
                            removed = Some(i);
                        }
                    });
                });
        }
    });
    removed
}

/// ORSA: Knopf „📎“ (Datei anhängen …) links unten im Eingabekasten.
fn attach_button(ui: &mut Ui) -> bool {
    keyed(ui, "orsa_chat_attach", |ui| {
        let weak = ui.visuals().weak_text_color();
        let button = Button::new(RichText::new(PAPERCLIP).size(14.0).color(weak)).frame(false).small();
        let resp = ui.add(button);
        let label = tr!("Attach File…");
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
        let resp = resp
            .on_hover_text(tr!("Attach a datasheet (PDF), image or table (CSV, XLSX) – or drop it onto the chat. Claude reads the values and can save them as a resin profile."))
            .on_hover_cursor(CursorIcon::PointingHand);
        armed_click(ui, &resp, "Attach file").is_some()
    })
}

/// Systemereignis: kleine graue Zeile mittig.
/// Indizes der Systemzeilen, deren Verlaufsschritt zurückgenommen ist (U5).
fn undone_lines(chat: &AssistantChat, history: &crate::core::history::History) -> std::collections::HashSet<usize> {
    (0..chat.entries().len()).filter(|&i| chat.step_of(i).is_some_and(|s| history.is_undone(s))).collect()
}

/// Systemzeile (klein, grau, mittig); `undone`: ihr Schritt ist zurückgenommen – durchgestrichen
/// und mit „(rückgängig)“ dahinter (U5).
fn system_line(ui: &mut Ui, text: &str, undone: bool) {
    let weak = ui.visuals().weak_text_color();
    let short = file_names(text);
    ui.vertical_centered(|ui| {
        let resp = if undone {
            let font = FontId::proportional(11.0);
            let faint = weak.gamma_multiply(0.6);
            let mut job = egui::text::LayoutJob::default();
            let strike = egui::TextFormat { font_id: font.clone(), color: faint, strikethrough: Stroke::new(1.0_f32, faint), ..Default::default() };
            job.append(&short, 0.0, strike);
            let note = egui::TextFormat { font_id: font, color: weak, italics: true, ..Default::default() };
            job.append(&format!(" {}", tr!("(undone)")), 0.0, note);
            ui.add(Label::new(job).wrap())
        } else {
            ui.add(Label::new(RichText::new(&*short).size(11.0).color(weak)).wrap())
        };
        if short != text {
            resp.on_hover_text(text);
        }
    });
}

/// Nachricht, die an der Verbindung scheiterte: kleine graue Zeile; die Erklärung steht in der
/// Verbinden-Karte. Nach dem Verbinden bekommt die letzte „Erneut senden“.
fn not_sent_row(ui: &mut Ui, retry: Option<Sent>, acts: &mut Vec<Act>) {
    let weak = ui.visuals().weak_text_color();
    ui.horizontal_wrapped(|ui| {
        let text = match retry {
            Some(_) => tr!("Not sent"),
            None => tr!("Not sent – Claude is not connected"),
        };
        ui.add(Label::new(RichText::new(text).size(12.0).color(weak)).wrap());
        if let Some((text, via_button, shown, attachments)) = retry
            && ui.small_button(tr!("Resend")).clicked()
        {
            acts.push(Act::Retry(text.to_owned(), via_button, shown.map(str::to_owned), attachments.to_vec()));
        }
    });
}

/// Rote Zeile mit Meldung (erste Zeile; der Rest unter „Technische Details“); die letzte bekommt
/// „Erneut versuchen“ (sendet die letzte Nachricht).
fn error_row(ui: &mut Ui, index: usize, err: &ChatError, retry: Option<Sent>, acts: &mut Vec<Act>) {
    let red = error_color(ui);
    let message = err.message();
    let (head, rest) = message.split_once('\n').unwrap_or((&message, ""));
    Frame::new()
        .stroke(Stroke::new(1.0_f32, red.gamma_multiply(0.6)))
        .corner_radius(CornerRadius::same(4))
        .inner_margin(Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let short = file_names(head);
            let resp = ui.add(Label::new(RichText::new(&*short).size(12.0).color(red)).wrap());
            if short != head {
                resp.on_hover_text(head);
            }
            if !rest.trim().is_empty() {
                let weak = ui.visuals().weak_text_color();
                CollapsingHeader::new(RichText::new(tr!("Technical details")).size(11.5).color(weak))
                    .id_salt(("mslicer_ai_chat_error", index))
                    .default_open(false)
                    .show(ui, |ui| {
                        ui.add(Label::new(RichText::new(rest.trim()).monospace().size(11.0).color(weak)).wrap());
                    });
            }
            if let Some((text, via_button, shown, attachments)) = retry
                && ui.button(tr!("Try Again")).clicked()
            {
                acts.push(Act::Retry(text.to_owned(), via_button, shown.map(str::to_owned), attachments.to_vec()));
            }
        });
}

/// Ergebnis-Karte des Assistenten als Chip „→ Titel“; Klick springt in den Reiter.
fn card_chip(ui: &mut Ui, tab: &str, title: &str, acts: &mut Vec<Act>) {
    let title = match (title.is_empty(), tab_from_key(tab)) {
        (true, Some(t)) => cards::tab_name(t),
        _ => title,
    };
    let chip = Button::new(RichText::new(format!("{ARROW_RIGHT} {title}")).size(12.0))
        .corner_radius(CornerRadius::same(10));
    if ui
        .add(chip)
        .on_hover_text(tr!("Show the card in its tab"))
        .clicked()
    {
        acts.push(Act::Jump(tab.to_owned()));
    }
}

struct TipView<'a> {
    index: usize,
    title: &'a str,
    kind: &'a str,
    text: &'a str,
    options: &'a [String],
    answer: Option<&'a str>,
    inactive: Option<Inactive>,
}

/// Warum die Antwortknöpfe einer offenen Rückfrage nicht mehr gelten.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Inactive {
    /// Die Szene hat sich seit der Frage geändert (z. B. Stützen neu generiert, ⌘Z)
    SceneChanged,
    /// Eine neuere Rückfrage ersetzt sie
    Replaced,
    /// ORSA: Lage-Vorschau-Frage, aber keine Vorschau offen (Entscheidung unbekannt)
    NoPreview,
}

/// ORSA: Zustand einer offenen Lage-Vorschau-Frage, wenn keine Vorschau mehr offen ist.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Settled {
    /// Schon entschieden: Anzeige statt Knöpfen („Bereits übernommen“)
    Done(&'static str),
    /// Keine Vorschau offen, Entscheidung unbekannt: Knöpfe gesperrt
    NoPreview,
}

/// ORSA: Ist die Vorschau, die die Frage `entry` anbietet, schon entschieden? Gilt auch für eine
/// Frage, die Claude erst danach (noch ohne die Meldung) erneut stellt. `outcome`:
/// [`AssistantChat::preview_outcome`].
fn preview_settled(entry: &ChatEntry, preview_open: bool, outcome: Option<bool>) -> Option<Settled> {
    let ChatEntry::Tip { actions, answer: None, .. } = entry else { return None };
    let offers_preview = (actions.iter().flatten()).any(|a| matches!(a, TipAction::ApplyPreview | TipAction::DiscardPreview));
    if !offers_preview || preview_open {
        return None;
    }
    Some(match outcome {
        Some(true) => Settled::Done(tr!("Already applied")),
        Some(false) => Settled::Done(tr!("Already discarded")),
        None => Settled::NoPreview,
    })
}

/// Gelten die Antwortknöpfe der Rückfrage `index` noch? `scene` = aktueller Stand der Szene.
/// Lage-Vorschauen („Übernehmen“/„Verwerfen“) beziehen sich auf die Vorschau, nicht auf den
/// Stand, und werden nur durch eine neuere Vorschau ersetzt; andere Rückfragen durch jede neuere
/// andere Rückfrage.
fn tip_inactive(entries: &[ChatEntry], index: usize, scene: u64) -> Option<Inactive> {
    let preview = |e: &ChatEntry| match e {
        ChatEntry::Tip { actions, .. } => Some(
            (actions.iter().flatten())
                .any(|a| matches!(a, TipAction::ApplyPreview | TipAction::DiscardPreview)),
        ),
        _ => None,
    };
    let ChatEntry::Tip { answer: None, scene: asked, .. } = &entries[index] else {
        return None;
    };
    let is_preview = preview(&entries[index])?;
    if entries[index + 1..].iter().any(|e| preview(e) == Some(is_preview)) {
        return Some(Inactive::Replaced);
    }
    (!is_preview && asked.is_some_and(|s| s != scene)).then_some(Inactive::SceneChanged)
}

/// Vorschlag/Rückfrage: eingerückter Block mit gelber Kante und Antwortknöpfen; beantwortet grau
/// mit der gewählten Antwort.
fn tip_block(ui: &mut Ui, tip: &TipView, busy: bool, restore: bool, acts: &mut Vec<Act>) {
    let weak = ui.visuals().weak_text_color();
    let answered = tip.answer.is_some();
    let title_color = if answered {
        weak
    } else {
        ui.visuals().strong_text_color()
    };
    let inner = Frame::new()
        .fill(ui.visuals().faint_bg_color)
        .corner_radius(CornerRadius::same(2))
        .inner_margin(Margin {
            left: 14,
            right: 10,
            top: 8,
            bottom: 8,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.0;
            ui.horizontal(|ui| {
                ui.add(
                    Label::new(
                        RichText::new(tip.title)
                            .size(13.0)
                            .strong()
                            .color(title_color),
                    )
                    .wrap(),
                );
                if !tip.kind.is_empty() {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new(tip.kind).size(11.0).color(weak));
                    });
                }
            });
            if !tip.text.is_empty() {
                let color = if answered {
                    weak
                } else {
                    ui.visuals().text_color()
                };
                ui.add(Label::new(RichText::new(tip.text).size(12.5).color(color)).wrap());
            }
            if let Some(answer) = tip.answer {
                ui.label(
                    RichText::new(format!("{CHECK} {answer}"))
                        .size(12.0)
                        .color(weak),
                );
                return;
            }
            let why = tip.inactive.map(|why| match why {
                Inactive::SceneChanged => (
                    tr!("The scene has changed"),
                    tr!("The scene has changed since this question. Ask Claude again or answer in the chat."),
                ),
                Inactive::Replaced => (
                    tr!("Replaced by a newer question"),
                    tr!("Claude has asked a newer question; answer that one or write in the chat."),
                ),
                Inactive::NoPreview => (
                    tr!("No placement preview open"),
                    tr!("The preview has already been closed. Ask Claude again or answer in the chat."),
                ),
            });
            // feste Ids aus Eintrag, Frage und Optionen (nicht aus der Lage im Verlauf)
            let key = ("orsa_chat_tip", tip.index, tip.title, tip.options);
            keyed(ui, key, |ui| ui.horizontal_wrapped(|ui| {
                let defaults = [tr!("Apply").to_owned(), tr!("Dismiss").to_owned()];
                let options = if tip.options.is_empty() {
                    &defaults[..]
                } else {
                    tip.options
                };
                let disabled_hint = why.map_or(tr!("Claude is working …"), |(_, hint)| hint);
                for option in options {
                    let enabled = !busy && why.is_none();
                    let b = ui.add_enabled(enabled, Button::new(RichText::new(option).size(12.5)));
                    let b = b.on_disabled_hover_text(disabled_hint);
                    let what = format!("Answer \"{option}\" to \"{}\"", tip.title);
                    if let Some(origin) = armed_click(ui, &b, &what) {
                        acts.push(Act::Answer(tip.index, option.clone(), tip.title.to_owned(), origin));
                    }
                }
                if restore
                    && (ui.button(RichText::new(tr!("Previous Scene")).size(12.5)))
                        .on_hover_text(tr!(
                            "Restores the scene before the last change by the assistant."
                        ))
                        .clicked()
                {
                    acts.push(Act::Restore);
                }
            }));
            if let Some((short, hint)) = why {
                ui.add(Label::new(RichText::new(short).size(11.0).color(weak)).wrap())
                    .on_hover_text(hint);
            }
        });
    let r = inner.response.rect;
    let edge = if answered || tip.inactive.is_some() { weak } else { ASSIST_YELLOW };
    ui.painter()
        .vline(r.left() + 1.5, r.y_range(), Stroke::new(3.0_f32, edge));
}

/// Werkzeugschritte einer Antwort als eine Zeile („4 Schritte · generate_supports, render … ✓
/// 12 s“), aufklappbar; während des Laufs der aktuelle Schritt mit Drehsymbol.
fn steps_row(ui: &mut Ui, group: &Steps) {
    let id = ui.make_persistent_id(("mslicer_ai_chat_steps", group.at));
    let mut open = ui.data_mut(|d| *d.get_temp_mut_or_default::<bool>(id));
    let weak = ui.visuals().weak_text_color();
    let n = group.steps.len();
    let small =
        |text: String| Label::new(RichText::new(text).size(12.0).color(weak)).selectable(false);
    let row = ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.add(small(
            (if open { CARET_DOWN } else { CARET_RIGHT }).to_owned(),
        ));
        if group.running {
            ui.add(Spinner::new().size(12.0));
            let current = group
                .steps
                .last()
                .map(|s| short_tool_name(s.name))
                .unwrap_or_default();
            ui.add(small(format!("{} {n} · {current}", tr!("Tool step"))).truncate());
        } else {
            let count = crate::i18n::count(n, tr!("step"), tr!("steps"));
            let tail = match group.end {
                Some((d, false)) => format!("{CHECK} {}", seconds(d)),
                Some((d, true)) => format!("{X} {}", seconds(d)),
                None => format!("– {}", tr!("cancelled")),
            };
            ui.add(small(format!("{count} · {} {tail}", step_names(&group.steps))).truncate());
        }
    });
    let resp = ui.interact(row.response.rect, id.with("click"), Sense::click());
    if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
        open = !open;
        ui.data_mut(|d| d.insert_temp(id, open));
    }
    if !open {
        return;
    }
    ui.indent(id.with("list"), |ui| {
        ui.spacing_mut().item_spacing.y = 3.0;
        let note = |ui: &mut Ui, k: usize| {
            for (_, text) in group.notes.iter().filter(|(at, _)| *at == k) {
                ui.add(Label::new(RichText::new(text.trim()).size(11.5).italics().color(weak)).wrap());
            }
        };
        for (k, step) in group.steps.iter().enumerate() {
            note(ui, k);
            let row = ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                match step.result {
                    Some((_, false)) => {
                        ui.label(RichText::new(CHECK).size(12.0).color(ok_color(ui)))
                    }
                    Some((_, true)) => ui.label(RichText::new(X).size(12.0).color(error_color(ui))),
                    None if group.running && k + 1 == n => ui.add(Spinner::new().size(11.0)),
                    None => ui.label(RichText::new("–").size(12.0).color(weak)),
                };
                ui.label(
                    RichText::new(short_tool_name(step.name))
                        .size(12.0)
                        .monospace(),
                );
                // Pfade nur als Dateiname; voll im Tooltip
                let input = file_names(step.input);
                ui.add(Label::new(RichText::new(&*input).size(11.5).color(weak)).truncate());
            });
            let mut tip = Vec::new();
            if file_names(step.input) != step.input {
                tip.push(step.input);
            }
            if let Some((content, _)) = step.result
                && !content.trim().is_empty()
            {
                tip.push(content);
            }
            if !tip.is_empty() {
                row.response.on_hover_text(tip.join("\n\n"));
            }
        }
        note(ui, n);
    });
}

// ---------------------------------------------------------------- einfaches Markdown

#[derive(Debug, PartialEq)]
enum Seg {
    Text(String, bool),
    Code(String),
    Link(String, String),
    Path(String),
    /// Ampel-/Statuszeichen (Emoji), selbst gezeichnet
    Mark(Mark),
}

/// Ampel- und Statuszeichen, die Claude gern schreibt (🟢 🟡 🔴 ✅ ❌ ⚠️ …). Die Schrift kann sie
/// nicht – ORSA zeichnet sie als farbigen Punkt bzw. Zeichen in den Signalfarben.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mark {
    Dot(Signal),
    /// ⚪ ⬜: leerer Kreis
    Ring,
    Check,
    Cross,
    Warning,
}

/// Breite eines gezeichneten Statuszeichens in der Zeile (Punkt + Luft)
const MARK_WIDTH: f32 = 15.0;

/// Statuszeichen am Anfang von `s` → (Zeichen, Länge in Bytes samt Varianten-Wähler U+FE0F).
fn mark_at(s: &str) -> Option<(Mark, usize)> {
    let c = s.chars().next()?;
    let mark = match c {
        '\u{1F7E2}' | '\u{1F7E9}' => Mark::Dot(Signal::Green),
        '\u{1F7E1}' | '\u{1F7E8}' => Mark::Dot(Signal::Yellow),
        '\u{1F7E0}' | '\u{1F7E7}' => Mark::Dot(Signal::Orange),
        '\u{1F534}' | '\u{1F7E5}' => Mark::Dot(Signal::Red),
        '\u{1F535}' | '\u{1F7E6}' => Mark::Dot(Signal::Blue),
        '\u{26AB}' | '\u{2B1B}' | '\u{1F7E3}' | '\u{1F7E4}' => Mark::Dot(Signal::Neutral),
        '\u{26AA}' | '\u{2B1C}' => Mark::Ring,
        '\u{2705}' | '\u{2714}' | '\u{2713}' | '\u{2611}' | '\u{1F44D}' => Mark::Check,
        '\u{274C}' | '\u{274E}' | '\u{2716}' | '\u{2717}' | '\u{2718}' | '\u{26D4}' | '\u{1F6AB}' | '\u{1F44E}' => Mark::Cross,
        '\u{26A0}' | '\u{2757}' | '\u{2755}' | '\u{203C}' => Mark::Warning,
        _ => return None,
    };
    let mut len = c.len_utf8();
    for next in s[len..].chars() {
        if !is_emoji_modifier(next) {
            break;
        }
        len += next.len_utf8();
    }
    Some((mark, len))
}

/// Unsichtbare Emoji-Zusätze: Varianten-Wähler, Verbinder (ZWJ), Hauttöne, Tastenkappe.
fn is_emoji_modifier(c: char) -> bool {
    matches!(c, '\u{FE0E}' | '\u{FE0F}' | '\u{200D}' | '\u{20E3}' | '\u{1F3FB}'..='\u{1F3FF}')
}

/// Entfernt Zeichen, die die Schrift nicht darstellen kann (`has`), statt sie als □ zu zeigen;
/// Emoji-Zusätze ebenso. Pfeile u. Ä. mit Ersatz in der Schrift ([`glyphs::substitute`], z. B.
/// „→“) werden ersetzt statt entfernt. Ein so entstandener doppelter Leerraum wird zu einem.
fn drop_missing(text: &str, mut has: impl FnMut(char) -> bool) -> std::borrow::Cow<'_, str> {
    let mut keep = |c: char| c.is_whitespace() || (!is_emoji_modifier(c) && has(c));
    if text.chars().all(&mut keep) {
        return text.into();
    }
    let mut out = String::with_capacity(text.len());
    let mut dropped = false;
    for c in text.chars() {
        if !keep(c)
            && let Some(sub) = crate::interface::glyphs::substitute(c).filter(|&s| keep(s))
        {
            dropped = false;
            out.push(sub);
            continue;
        }
        if !keep(c) {
            dropped = true;
            continue;
        }
        // „a 🚀 b“ → „a b“, „🚀 Start“ → „Start“
        if dropped && c == ' ' && (out.is_empty() || out.ends_with(' ')) {
            continue;
        }
        dropped = false;
        out.push(c);
    }
    out.into()
}

/// Text ohne Zeichen, die `font` nicht hat.
fn displayable<'a>(ui: &Ui, text: &'a str, font: &FontId) -> std::borrow::Cow<'a, str> {
    ui.fonts_mut(|f| drop_missing(text, |c| f.has_glyph(font, c)))
}

/// Zeichnet ein Statuszeichen in die Zeile (Höhe einer Textzeile).
fn mark(ui: &mut Ui, mark: Mark) {
    let height = ui.fonts_mut(|f| f.row_height(&FontId::proportional(13.0)));
    let (rect, _) = ui.allocate_exact_size(vec2(MARK_WIDTH, height), Sense::hover());
    let dark = ui.visuals().dark_mode;
    let painter = ui.painter();
    let c = rect.center();
    let r = 4.5;
    match mark {
        Mark::Dot(signal) => {
            painter.circle_filled(c, r, signal_color(dark, signal));
        }
        Mark::Ring => {
            painter.circle_stroke(c, r - 0.75, Stroke::new(1.5_f32, signal_color(dark, Signal::Neutral)));
        }
        Mark::Check => {
            let points = vec![c + vec2(-4.5, 0.0), c + vec2(-1.5, 3.5), c + vec2(4.5, -3.5)];
            painter.add(egui::Shape::line(points, Stroke::new(2.0_f32, signal_color(dark, Signal::Green))));
        }
        Mark::Cross => {
            let stroke = Stroke::new(2.0_f32, signal_color(dark, Signal::Red));
            painter.line_segment([c + vec2(-3.5, -3.5), c + vec2(3.5, 3.5)], stroke);
            painter.line_segment([c + vec2(-3.5, 3.5), c + vec2(3.5, -3.5)], stroke);
        }
        Mark::Warning => {
            let fill = signal_color(dark, Signal::Yellow);
            let tri = vec![c + vec2(0.0, -5.5), c + vec2(5.5, 4.5), c + vec2(-5.5, 4.5)];
            painter.add(egui::Shape::convex_polygon(tri, fill, Stroke::NONE));
            let ink = ui.visuals().panel_fill;
            painter.line_segment([c + vec2(0.0, -2.0), c + vec2(0.0, 1.2)], Stroke::new(1.4_f32, ink));
            painter.circle_filled(c + vec2(0.0, 3.0), 0.8, ink);
        }
    }
}

/// Antworttext mit einfachem Markdown: Überschriften (fett), Listen, Tabellen, Codeblöcke,
/// **fett**, `Code`, Links und Dateipfade (Klick zeigt die Datei im Finder).
fn markdown(ui: &mut Ui, text: &str, acts: &mut Vec<Act>) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 3.0;
        let mut code: Option<String> = None;
        let lines: Vec<&str> = text.lines().collect();
        let mut next = 0;
        while next < lines.len() {
            let (index, line) = (next, lines[next]);
            next += 1;
            let trimmed = line.trim_start();
            if trimmed.starts_with("```") {
                match code.take() {
                    Some(block) => code_block(ui, &block),
                    None => code = Some(String::new()),
                }
                continue;
            }
            if let Some(block) = &mut code {
                block.push_str(line);
                block.push('\n');
                continue;
            }
            // Tabelle: zusammenhängende Zeilen „| … |“ mit Trennzeile unter dem Kopf
            if trimmed.starts_with('|') {
                let end = (index..lines.len()).find(|&k| !lines[k].trim_start().starts_with('|')).unwrap_or(lines.len());
                if let Some(t) = parse_table(&lines[index..end]) {
                    let _ = table(ui, &t, acts);
                    next = end;
                    continue;
                }
            }
            if trimmed.is_empty() {
                ui.add_space(4.0);
            } else if let Some(heading) = heading(trimmed) {
                inline(ui, heading, true, acts);
            } else if let Some((bullet, rest)) = list_item(trimmed) {
                let indent = (line.len() - trimmed.len()) as f32 * 5.0;
                ui.horizontal_top(|ui| {
                    ui.add_space(indent + 2.0);
                    ui.label(RichText::new(bullet).size(13.0));
                    ui.vertical(|ui| inline(ui, rest, false, acts));
                });
            } else {
                inline(ui, trimmed, false, acts);
            }
        }
        if let Some(block) = code.filter(|b| !b.is_empty()) {
            code_block(ui, &block);
        }
    });
}

/// Markdown-Tabelle: Kopfzeile und Zeilen (alle auf die Spaltenzahl des Kopfs gebracht).
#[derive(Debug, PartialEq)]
struct Table {
    head: Vec<String>,
    rows: Vec<Vec<String>>,
}

/// Zellen einer Zeile „| a | b |“ (äußere Striche optional am Ende; `\|` und `|` in
/// `Code` trennen nicht).
fn table_cells(line: &str) -> Option<Vec<String>> {
    let inner = line.trim().strip_prefix('|')?;
    let mut cells = Vec::new();
    let mut cell = String::new();
    let (mut code, mut chars) = (false, inner.chars().peekable());
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&'|') => cell.push(chars.next().unwrap()),
            '`' => {
                code = !code;
                cell.push(c);
            }
            '|' if !code => cells.push(std::mem::take(&mut cell).trim().to_owned()),
            _ => cell.push(c),
        }
    }
    // Rest nach dem letzten Strich: nur eine Zelle, wenn dort noch Text steht
    if !cell.trim().is_empty() {
        cells.push(cell.trim().to_owned());
    }
    Some(cells)
}

/// Trennzeile unter dem Kopf: `|---|:--:|--:|`.
fn is_separator(cells: &[String]) -> bool {
    !cells.is_empty()
        && cells.iter().all(|c| {
            let c = c.trim_matches(':');
            !c.is_empty() && c.chars().all(|x| x == '-')
        })
}

/// Tabelle aus zusammenhängenden Zeilen (Kopf, Trennzeile, Zeilen); ohne Trennzeile keine.
fn parse_table(lines: &[&str]) -> Option<Table> {
    let head = table_cells(lines.first()?)?;
    if head.is_empty() || !is_separator(&table_cells(lines.get(1)?)?) {
        return None;
    }
    let n = head.len();
    let rows = (lines[2..].iter())
        .filter_map(|l| table_cells(l))
        .filter(|r| !is_separator(r))
        .map(|mut r| {
            r.resize(n, String::new());
            r
        })
        .collect();
    Some(Table { head, rows })
}

/// Abstand zwischen Tabellenspalten
const TABLE_GAP: f32 = 14.0;
/// Notfalls so schmal darf eine Spalte werden (Wörter brechen dann um)
const MIN_COLUMN: f32 = 36.0;

/// Ergebnis des Zeichnens einer Tabelle (für Tests: Spalten und Zellen).
#[cfg_attr(not(test), allow(dead_code))]
struct TableLayout {
    /// Platz für die Spalten (ohne Abstände)
    avail: f32,
    widths: Vec<f32>,
    /// Zellen je Zeile (Kopf zuerst), Bildschirmlage
    cells: Vec<Vec<Rect>>,
    /// waagrecht scrollbar (Notlösung bei sehr vielen Spalten)
    scroll: bool,
}

/// Spaltenbreiten aus dem verfügbaren Platz `avail` (ohne Abstände): Passt alles, natürliche
/// Breite (`natural`, ohne Umbruch). Sonst behalten kurze Spalten ihre natürliche Breite, die
/// übrigen teilen sich den Rest im Verhältnis ihrer natürlichen Breite, möglichst nicht schmaler
/// als ihr längstes Wort (`word`). Reicht der Platz auch für [`MIN_COLUMN`] je Spalte nicht,
/// ist die Summe größer als `avail` (dann scrollt die Tabelle).
fn column_widths(natural: &[f32], word: &[f32], avail: f32) -> Vec<f32> {
    let n = natural.len();
    if natural.iter().sum::<f32>() <= avail {
        return natural.to_vec();
    }
    // Untergrenze: längstes Wort; passt das nicht, nur MIN_COLUMN
    let mut floor: Vec<f32> = (0..n).map(|i| word[i].min(natural[i])).collect();
    if floor.iter().sum::<f32>() > avail {
        floor = natural.iter().map(|w| w.min(MIN_COLUMN)).collect();
    }
    if floor.iter().sum::<f32>() >= avail {
        return floor;
    }
    // kurze Spalten: gleicher Anteil für alle (Wasserstand t), wer darunter bleibt, ist kurz
    let fill = |t: f32| -> f32 { (0..n).map(|i| t.clamp(floor[i], natural[i].max(floor[i]))).sum() };
    let (mut lo, mut hi) = (0.0_f32, natural.iter().fold(0.0_f32, |a, &b| a.max(b)));
    for _ in 0..40 {
        let mid = 0.5 * (lo + hi);
        if fill(mid) > avail { hi = mid } else { lo = mid }
    }
    let mut widths = vec![0.0; n];
    let mut open: Vec<usize> = Vec::new();
    let mut left = avail;
    for i in 0..n {
        if natural[i] <= lo {
            widths[i] = natural[i];
            left -= natural[i];
        } else {
            open.push(i);
        }
    }
    // Rest im Verhältnis der natürlichen Breite, nicht unter der Untergrenze
    while !open.is_empty() {
        let sum: f32 = open.iter().map(|&i| natural[i]).sum();
        let below: Vec<usize> = open.iter().copied().filter(|&i| left * natural[i] / sum < floor[i]).collect();
        if below.is_empty() {
            for &i in &open {
                widths[i] = (left * natural[i] / sum).min(natural[i]);
            }
            break;
        }
        for &i in &below {
            widths[i] = floor[i];
            left -= floor[i];
        }
        open.retain(|i| !below.contains(i));
    }
    widths
}

/// Natürliche Breite (ohne Umbruch) und längstes Wort einer Zelle.
fn cell_extent(ui: &Ui, cell: &str) -> (f32, f32) {
    let (body, code) = (FontId::proportional(13.0), FontId::monospace(12.0));
    let color = ui.visuals().text_color();
    let (mut natural, mut word) = (0.0_f32, 0.0_f32);
    ui.fonts_mut(|f| {
        for seg in parse_inline(cell) {
            let (text, font) = match &seg {
                Seg::Mark(_) => {
                    natural += MARK_WIDTH;
                    word = word.max(MARK_WIDTH);
                    continue;
                }
                Seg::Text(t, _) | Seg::Link(t, _) => (t.clone(), &body),
                Seg::Path(p) => (p.rsplit('/').find(|x| !x.is_empty()).unwrap_or(p).to_owned(), &body),
                Seg::Code(t) => (t.clone(), &code),
            };
            let text = drop_missing(&text, |c| f.has_glyph(font, c)).into_owned();
            let mut width = |text: &str| f.layout_no_wrap(text.to_owned(), font.clone(), color).size().x;
            natural += width(&text);
            for w in text.split_whitespace() {
                word = word.max(width(w));
            }
        }
    });
    // Rundung: eine Spur Luft, sonst bricht die längste Zeile doch um
    (natural.ceil() + 1.0, word.ceil() + 1.0)
}

/// Tabelle: Kopf fett, Zellen mit Inline-Formatierung wie im übrigen Chat. Die Spalten teilen
/// sich die Breite der Leiste ([`column_widths`]), Zellen brechen um; nur wenn selbst schmale
/// Spalten nicht passen, lässt sich die Tabelle waagrecht verschieben.
fn table(ui: &mut Ui, t: &Table, acts: &mut Vec<Act>) -> TableLayout {
    let n = t.head.len();
    let rows: Vec<&Vec<String>> = std::iter::once(&t.head).chain(&t.rows).collect();
    let (mut natural, mut word) = (vec![0.0_f32; n], vec![0.0_f32; n]);
    for row in &rows {
        for (i, cell) in row.iter().enumerate().take(n) {
            let (a, b) = cell_extent(ui, cell);
            natural[i] = natural[i].max(a);
            word[i] = word[i].max(b);
        }
    }
    let gaps = TABLE_GAP * n.saturating_sub(1) as f32;
    let avail = (ui.available_width() - gaps).max(0.0);
    let widths = column_widths(&natural, &word, avail);
    let scroll = widths.iter().sum::<f32>() > avail + 0.5;
    let stripe = ui.visuals().faint_bg_color;
    let mut cells = Vec::new();
    let draw = |ui: &mut Ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let total = widths.iter().sum::<f32>() + gaps;
        for (k, row) in rows.iter().enumerate() {
            let background = ui.painter().add(egui::Shape::Noop);
            let mut rects = Vec::new();
            let resp = ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = TABLE_GAP;
                for (cell, &w) in row.iter().zip(&widths) {
                    let r = ui.allocate_ui_with_layout(vec2(w, 0.0), Layout::left_to_right(Align::Min).with_main_wrap(true), |ui| {
                        ui.set_width(w);
                        ui.spacing_mut().item_spacing.x = 0.0;
                        segments(ui, cell, k == 0, true, acts);
                    });
                    rects.push(r.response.rect);
                }
            });
            let rect = Rect::from_min_size(resp.response.rect.min, vec2(total, resp.response.rect.height()));
            if k % 2 == 1 {
                ui.painter().set(background, egui::Shape::rect_filled(rect.expand2(vec2(4.0, 2.0)), 2.0, stripe));
            }
            ui.add_space(4.0);
            cells.push(rects);
        }
    };
    if scroll {
        let id = ui.next_auto_id();
        ScrollArea::horizontal().id_salt(id.with("scroll")).show(ui, draw);
    } else {
        ui.vertical(draw);
    }
    TableLayout { avail, widths, cells, scroll }
}

fn heading(line: &str) -> Option<&str> {
    let rest = line.trim_start_matches('#');
    (rest.len() < line.len())
        .then(|| rest.strip_prefix(' '))
        .flatten()
}

fn list_item(line: &str) -> Option<(String, &str)> {
    for bullet in ["- ", "* ", "• "] {
        if let Some(rest) = line.strip_prefix(bullet) {
            return Some(("•".to_owned(), rest));
        }
    }
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    let rest = line[digits..].strip_prefix(". ")?;
    (digits > 0).then(|| (format!("{}.", &line[..digits]), rest))
}

fn code_block(ui: &mut Ui, code: &str) {
    Frame::new()
        .fill(ui.visuals().code_bg_color)
        .corner_radius(CornerRadius::same(4))
        .inner_margin(Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let code = displayable(ui, code.trim_end(), &FontId::monospace(12.0));
            ui.add(Label::new(RichText::new(code).monospace().size(12.0)).wrap());
        });
}

fn inline(ui: &mut Ui, text: &str, strong: bool, acts: &mut Vec<Act>) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        segments(ui, text, strong, true, acts);
    });
}

/// Inline-Teile (fett, Code, Links, Pfade) in die aktuelle Zeile; `wrap`: Text umbrechen
/// (Fließtext) bzw. nicht (Tabellenzellen).
fn segments(ui: &mut Ui, text: &str, strong: bool, wrap: bool, acts: &mut Vec<Act>) {
    let link = ui.visuals().hyperlink_color;
    let text_label = |rt: RichText| if wrap { Label::new(rt).wrap() } else { Label::new(rt).extend() };
    let (body, code) = (FontId::proportional(13.0), FontId::monospace(12.0));
    for seg in parse_inline(text) {
        match seg {
            Seg::Mark(m) => mark(ui, m),
            Seg::Text(text, bold) => {
                let text = displayable(ui, &text, &body);
                if text.is_empty() {
                    continue;
                }
                let mut rt = RichText::new(text).size(13.0);
                if bold || strong {
                    rt = rt.strong();
                }
                ui.add(text_label(rt));
            }
            Seg::Code(text) => {
                let text = displayable(ui, &text, &code);
                ui.add(text_label(RichText::new(text).code().size(12.0)));
            }
            Seg::Link(label, url) => {
                ui.hyperlink_to(RichText::new(label).size(13.0), url);
            }
            Seg::Path(path) => {
                let name = path
                    .rsplit('/')
                    .find(|x| !x.is_empty())
                    .unwrap_or(&path)
                    .to_owned();
                let label = Label::new(RichText::new(name).size(13.0).color(link))
                    .sense(Sense::click());
                let resp = (ui.add(label))
                    .on_hover_cursor(CursorIcon::PointingHand)
                    .on_hover_text(format!(
                        "{path}\n{}",
                        tr!("Click to show it in the Finder.")
                    ));
                if resp.clicked() {
                    acts.push(Act::Reveal(path));
                }
            }
        }
    }
}

/// Absoluter Pfad mit mindestens zwei Teilen („/tmp/x.stl“, „~/a/b“), kein „/login“.
fn is_path(word: &str) -> bool {
    let rest = word.strip_prefix('/').or_else(|| word.strip_prefix("~/"));
    rest.is_some_and(|r| {
        r.contains('/')
            && !r.contains("//")
            && !r.ends_with('/')
            && !word.contains(char::is_whitespace)
    })
}

/// Kürzt Dateipfade im Fließtext und in Werkzeugeingaben (`{"path":"/Users/…/teil.stl"}`) auf
/// den Dateinamen; der volle Text gehört in den Tooltip.
fn file_names(text: &str) -> std::borrow::Cow<'_, str> {
    if !text.contains('/') {
        return text.into();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    let mut prev: Option<char> = None;
    while let Some(c) = rest.chars().next() {
        let boundary = prev.is_none_or(|p| p.is_whitespace() || "\"'`(=:,[{„“«".contains(p));
        if boundary && (c == '/' || rest.starts_with("~/")) {
            let end = rest
                .find(|c: char| c.is_whitespace() || "\"'`,)]}“”»".contains(c))
                .unwrap_or(rest.len());
            let core = rest[..end].trim_end_matches(|c: char| ".:;!?".contains(c));
            if is_path(core) && !core.starts_with("//") {
                let name = core.rsplit('/').next().unwrap_or(core);
                out.push_str(name);
                prev = name.chars().last();
                rest = &rest[core.len()..];
                continue;
            }
        }
        out.push(c);
        prev = Some(c);
        rest = &rest[c.len_utf8()..];
    }
    if out == text { text.into() } else { out.into() }
}

fn parse_inline(text: &str) -> Vec<Seg> {
    fn flush(out: &mut Vec<Seg>, buf: &mut String, bold: bool) {
        if !buf.is_empty() {
            out.push(Seg::Text(std::mem::take(buf), bold));
        }
    }
    let mut out = Vec::new();
    let mut buf = String::new();
    let mut bold = false;
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        if let Some(r) = rest.strip_prefix("**") {
            flush(&mut out, &mut buf, bold);
            bold = !bold;
            rest = r;
            continue;
        }
        if c == '`'
            && let Some(end) = rest[1..].find('`')
        {
            flush(&mut out, &mut buf, bold);
            let code = &rest[1..1 + end];
            out.push(if is_path(code) {
                Seg::Path(code.into())
            } else {
                Seg::Code(code.into())
            });
            rest = &rest[end + 2..];
            continue;
        }
        if c == '['
            && let Some((label, url, r)) = md_link(rest)
        {
            flush(&mut out, &mut buf, bold);
            out.push(Seg::Link(label.into(), url.into()));
            rest = r;
            continue;
        }
        // am Wortanfang: URL oder Dateipfad
        if buf.is_empty() || buf.ends_with(|c: char| c.is_whitespace() || "(„\"'«".contains(c)) {
            let word = &rest[..rest.find(char::is_whitespace).unwrap_or(rest.len())];
            let core = word.trim_end_matches(|c: char| ".,;:!?)\"'“”»".contains(c));
            let url = core.starts_with("https://") || core.starts_with("http://");
            if url || is_path(core) {
                flush(&mut out, &mut buf, bold);
                out.push(if url {
                    Seg::Link(core.into(), core.into())
                } else {
                    Seg::Path(core.into())
                });
                rest = &rest[core.len()..];
                continue;
            }
        }
        if let Some((m, len)) = mark_at(rest) {
            flush(&mut out, &mut buf, bold);
            out.push(Seg::Mark(m));
            rest = &rest[len..];
            continue;
        }
        buf.push(c);
        rest = &rest[c.len_utf8()..];
    }
    flush(&mut out, &mut buf, bold);
    out
}

/// `[Text](url)` am Anfang von `s` → (Text, url, Rest).
fn md_link(s: &str) -> Option<(&str, &str, &str)> {
    let close = s.find("](")?;
    let label = &s[1..close];
    let after = &s[close + 2..];
    let end = after.find(')')?;
    let url = &after[..end];
    (!label.contains(']') && !url.contains(char::is_whitespace)).then_some((
        label,
        url,
        &after[end + 1..],
    ))
}

/// Zeigt die Datei im Finder (macOS) bzw. Explorer (Windows) markiert, sonst den Ordner.
fn reveal(path: &str) {
    let path = match path.strip_prefix("~/") {
        Some(rest) => dirs::home_dir().map_or_else(|| PathBuf::from(path), |home| home.join(rest)),
        None => PathBuf::from(path),
    };
    std::thread::spawn(move || {
        if cfg!(target_os = "macos") {
            let _ = std::process::Command::new("open")
                .arg("-R")
                .arg(&path)
                .status();
        } else if cfg!(windows) && path.is_file() {
            reveal_in_explorer(&path);
        } else {
            let dir = if path.is_dir() {
                path.clone()
            } else {
                path.parent().map_or(path.clone(), |p| p.to_path_buf())
            };
            let _ = open::that(dir);
        }
    });
}

/// Windows: `explorer /select,"<datei>"` (Explorer will die Anführungszeichen nach dem Komma,
/// daher als Rohargument).
#[cfg(windows)]
fn reveal_in_explorer(path: &Path) {
    use std::os::windows::process::CommandExt;
    let _ = std::process::Command::new("explorer")
        .raw_arg(format!("/select,\"{}\"", path.display()))
        .spawn();
}

#[cfg(not(windows))]
fn reveal_in_explorer(_path: &Path) {}

// ---------------------------------------------------------------- Eingabe

/// „Sonnet“ aus „claude-sonnet-4-5“ bzw. „sonnet“; sonst der Name selbst.
fn model_label(model: Option<&str>) -> String {
    let Some(model) = model.map(str::trim).filter(|m| !m.is_empty()) else {
        return tr!("Default").to_owned();
    };
    let lower = model.to_ascii_lowercase();
    for name in ["Opus", "Sonnet", "Haiku", "Fable"] {
        if lower.contains(&name.to_ascii_lowercase()) {
            return name.to_owned();
        }
    }
    model.to_owned()
}

/// Eingabe: EIN Kasten im Kartenstil. Oben das Textfeld ohne eigenen Rahmen (2 Zeilen, wächst
/// bis 6), unten links der Bezug-Chip, rechts grau Modell bzw. Laufzeit und der runde Knopf
/// ↑ Senden / ■ Abbrechen. Fokus färbt die Linie in Akzentfarbe; nicht verbunden ausgegraut.
fn input(app: &mut App, ui: &mut Ui) {
    let ctx = ui.ctx().clone();
    let chat = &app.assistant_chat;
    let enabled = usable(app);
    let blocked = live::blocked(app).is_some();
    let busy = chat.is_busy();
    let weak = ui.visuals().weak_text_color();
    let id = Id::new(INPUT_ID);
    let focused = enabled && ctx.memory(|m| m.has_focus(id));
    let (fill, line) = cards::card_colors(ui.visuals().dark_mode);

    let reference = reference(app, &ctx);
    let label = reference.label();
    let dismissed = app.state.chat.context_dismissed.as_deref() == Some(label.as_str());
    let hint = match &reference.model {
        _ if blocked => tr!("Sending is blocked – see above").to_owned(),
        _ if !enabled => tr!("Connect with Claude first").to_owned(),
        Some(model) => tr!("Ask Claude about {model} …").replace("{model}", model),
        None => tr!("Ask Claude about your print …").to_owned(),
    };
    let (status, status_tip) = match chat.status() {
        ChatStatus::Working { since, task } => (
            format!("{} {}", tr!("working"), mmss(since.elapsed())),
            task.clone(),
        ),
        ChatStatus::Starting => (format!("{} 0:00", tr!("working")), String::new()),
        _ => (
            model_label(chat.model()),
            tr!("Change in the settings (⌘,).").to_owned(),
        ),
    };
    if busy {
        ctx.request_repaint_after(Duration::from_millis(500));
    }

    let row_h = ui.text_style_height(&egui::TextStyle::Body);
    let mut submit = false;
    let mut cancel = false;
    let mut dismiss = false;
    let mut restore = false;
    let mut settings = false;
    let mut attach = false;
    let mut unstage = None;
    let st = &mut app.state.chat;
    let has_files = !st.attachments.is_empty();
    Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0_f32, if focused { ACCENT } else { line }))
        .corner_radius(CornerRadius::same(9))
        .inner_margin(Margin {
            left: 6,
            right: 6,
            top: 6,
            bottom: 6,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            if !enabled {
                ui.disable();
            }
            if has_files {
                unstage = staged_chips(ui, &st.attachments);
                ui.add_space(2.0);
            }
            if let Some(err) = &st.attach_error {
                let red = error_color(ui);
                ui.add(Label::new(RichText::new(err).size(11.5).color(red)).wrap());
            }
            ScrollArea::vertical()
                .id_salt("mslicer_ai_chat_input_scroll")
                .scroll_source(NO_DRAG_SCROLL)
                .max_height(INPUT_ROWS * row_h + 4.0)
                .auto_shrink([false, true])
                .stick_to_bottom(true)
                .show(ui, |ui| {
                    // volle Breite des Kastens: `desired_width(∞)` zieht den Innenrand ab, das
                    // Feld wird also nie breiter als die Leiste
                    let edit = TextEdit::multiline(&mut st.input)
                        .id(id)
                        .frame(false)
                        .desired_rows(2)
                        .desired_width(f32::INFINITY)
                        .font(egui::FontId::proportional(13.0))
                        .hint_text(RichText::new(hint).size(13.0))
                        .return_key(KeyboardShortcut::new(Modifiers::SHIFT, Key::Enter));
                    let resp = ui.add(edit);
                    if std::mem::take(&mut st.focus) && enabled {
                        resp.request_focus();
                    }
                    if resp.has_focus() {
                        let (enter, escape) = ui.input(|i| {
                            (
                                i.key_pressed(Key::Enter) && !i.modifiers.shift,
                                i.key_pressed(Key::Escape),
                            )
                        });
                        submit = enter && !busy;
                        if escape {
                            resp.surrender_focus();
                        }
                    }
                });
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                attach = attach_button(ui);
                // Bezug-Chip links (höchstens so breit, dass rechts Platz bleibt)
                let chip_w = (ui.available_width() - SEND_SIZE - 90.0).max(60.0);
                if dismissed {
                    let add = Button::new(RichText::new(tr!("+ Reference")).size(11.5).color(weak))
                        .frame(false)
                        .small();
                    restore = ui
                        .add(add)
                        .on_hover_text(tr!("Sent along so Claude knows what you are referring to."))
                        .clicked();
                } else {
                    dismiss = reference_chip(ui, &reference, chip_w);
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let (send, stop) = send_button(ui, busy, enabled && (has_files || !st.input.trim().is_empty()));
                    submit |= send;
                    cancel = stop;
                    let status = Label::new(RichText::new(&status).size(11.5).color(weak))
                        .truncate()
                        .sense(if busy { Sense::hover() } else { Sense::click() });
                    let resp = ui.add(status);
                    let resp = match status_tip.is_empty() {
                        true => resp,
                        false => resp.on_hover_text(&status_tip),
                    };
                    if !busy && resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                        settings = true;
                    }
                });
            });
        });

    if dismiss {
        app.state.chat.context_dismissed = Some(label);
    }
    if restore {
        app.state.chat.context_dismissed = None;
    }
    if settings {
        crate::interface::settings::toggle(&ctx);
    }
    if cancel {
        app.assistant_chat.cancel();
    }
    if attach {
        pick_attachments(app);
    }
    if let Some(i) = unstage {
        let a = app.state.chat.attachments.remove(i);
        chat_attachments::discard(&a);
    }
    let has_files = !app.state.chat.attachments.is_empty();
    if submit && enabled && (has_files || !app.state.chat.input.trim().is_empty()) {
        let text = std::mem::take(&mut app.state.chat.input);
        let files = std::mem::take(&mut app.state.chat.attachments);
        if send_files(app, &ctx, &text, false, None, &files) {
            app.state.chat.attach_error = None;
        } else {
            // nicht gesendet (z. B. CLI-Fehler): Text und Anhänge bleiben stehen
            app.state.chat.input = text;
            app.state.chat.attachments = files;
        }
        app.state.chat.focus = true;
    }
}

/// Bezug-Chip: Zielscheibe + „<Modell> · <Reiter>“; beim Darüberfahren wird das Symbol zum ×
/// (Bezug entfernen). `true` = entfernt.
fn reference_chip(ui: &mut Ui, reference: &Reference, max_width: f32) -> bool {
    let weak = ui.visuals().weak_text_color();
    // einzeilig: Modellname in der Mitte gekürzt, der Reiter bleibt ganz
    let full = reference.label();
    let label = match &reference.model {
        Some(model) => {
            let font = FontId::proportional(11.5);
            let width = |s: &str| ui.painter().layout_no_wrap(s.to_owned(), font.clone(), weak).size().x;
            let tab = format!(" · {}", reference.tab);
            // Innenabstand (14) und Symbol samt Abstand
            let room = max_width - 14.0 - width(CROSSHAIR_SIMPLE) - 4.0 - width(&tab) - 1.0;
            format!("{}{tab}", cards::elide_middle(ui, model, &font, room))
        }
        None => full.clone(),
    };
    let hover_id = Id::new(INPUT_ID).with("chip_hover");
    let hovered = ui.data(|d| d.get_temp::<bool>(hover_id)).unwrap_or(false);
    let mut dismiss = false;
    let chip = Frame::new()
        .fill(ui.visuals().faint_bg_color)
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin {
            left: 6,
            right: 8,
            top: 1,
            bottom: 1,
        })
        .show(ui, |ui| {
            ui.set_max_width(max_width);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                if hovered {
                    dismiss = (ui.add(Button::new(RichText::new(X).size(11.5)).frame(false).small()))
                        .on_hover_text(tr!("Send without this reference"))
                        .clicked();
                } else {
                    ui.label(RichText::new(CROSSHAIR_SIMPLE).size(11.5).color(weak));
                }
                ui.add(Label::new(RichText::new(&label).size(11.5).color(weak)).truncate());
            });
        });
    let now = ui.rect_contains_pointer(chip.response.rect);
    if now != hovered {
        ui.data_mut(|d| d.insert_temp(hover_id, now));
        ui.ctx().request_repaint();
    }
    let tip = tr!("Sent along so Claude knows what you are referring to.");
    let tip = match label == full {
        true => tip.to_owned(),
        false => format!("{full}\n{tip}"),
    };
    chip.response.on_hover_text(tip);
    dismiss
}

/// Runder 28-px-Knopf: ↑ Senden (Akzentfarbe, ohne Text blass) bzw. während eines Laufs ■
/// Abbrechen (umrandet). → (senden, abbrechen)
fn send_button(ui: &mut Ui, busy: bool, can_send: bool) -> (bool, bool) {
    let sense = if busy || can_send {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(vec2(SEND_SIZE, SEND_SIZE), sense);
    let center = rect.center();
    let radius = SEND_SIZE / 2.0;
    let painter = ui.painter();
    let font = FontId::proportional(14.0);
    if busy {
        let color = ui.visuals().text_color();
        let bg = match resp.hovered() {
            true => ui.visuals().widgets.hovered.weak_bg_fill,
            false => Color32::TRANSPARENT,
        };
        painter.circle(center, radius - 0.5, bg, Stroke::new(1.0_f32, color));
        painter.text(center, Align2::CENTER_CENTER, STOP, font, color);
        let resp = resp
            .on_hover_text(tr!("Stop Claude"))
            .on_hover_cursor(CursorIcon::PointingHand);
        return (false, resp.clicked());
    }
    let fill = match (can_send, resp.hovered()) {
        (true, true) => ACCENT.gamma_multiply(0.85),
        (true, false) => ACCENT,
        (false, _) => ACCENT.gamma_multiply(0.35),
    };
    painter.circle_filled(center, radius, fill);
    painter.text(center, Align2::CENTER_CENTER, ARROW_UP, font, Color32::WHITE);
    let resp = resp.on_hover_text(crate::interface::glyphs::symbols(tr!("Send (Enter) · New line {shift}Enter")));
    let resp = match can_send {
        true => resp.on_hover_cursor(CursorIcon::PointingHand),
        false => resp,
    };
    (resp.clicked(), false)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Ein ganzer Satz bei fokussierter 3D-Ansicht: kein Kürzel löst aus (auch keine alten
    /// Ein-Buchstaben-Belegungen wie D = Löschen, F = Teilen), der Text kommt vollständig an.
    #[test]
    fn typed_sentence_triggers_no_shortcut() {
        use crate::interface::keybinds::{Keybind, Keybinds};
        let sentence = "Fasse die drei Risiken zusammen, 2 Sätze! @Claude";
        let mut raw = egui::RawInput::default();
        for ch in sentence.chars() {
            let upper = ch.is_uppercase();
            let alt = ch == '@'; // deutsches Mac-Layout: ⌥L
            if let Some(key) = egui::Key::from_name(&ch.to_uppercase().to_string()).or(match ch {
                ' ' => Some(egui::Key::Space),
                '@' => Some(egui::Key::L),
                _ => None,
            }) {
                let modifiers = Modifiers { shift: upper || ch == '!', alt, ..Default::default() };
                raw.events.push(egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers });
            }
            raw.events.push(egui::Event::Text(ch.to_string()));
        }
        // alte Belegungen ohne Modifier (vor der Migration)
        let mut old = Keybinds::default();
        for (bind, key) in [(Keybind::Delete, Key::D), (Keybind::Split, Key::F), (Keybind::Duplicate, Key::C),
            (Keybind::Hide, Key::H), (Keybind::Align, Key::A), (Keybind::Rename, Key::R), (Keybind::Support, Key::Num2)]
        {
            *old.get_mut(bind) = KeyboardShortcut::new(Modifiers::NONE, key);
        }
        let ctx = Context::default();
        let mut typed = String::new();
        let mut fired = Vec::new();
        let _ = ctx.run(raw, |ctx| {
            typed = take_typed_text(ctx);
            for kb in [&old, &Keybinds::default()] {
                for &bind in Keybind::ALL {
                    if kb.consume(ctx, bind) {
                        fired.push(bind.name().to_owned());
                    }
                }
            }
        });
        assert_eq!(typed, sentence);
        assert!(fired.is_empty(), "ausgelöst: {fired:?}");

        // ⌘D dagegen dupliziert weiterhin – und ⌘⇧D (Auswahl aufheben) nicht
        let cmd = |shift| egui::Event::Key { key: Key::D, physical_key: None, pressed: true, repeat: false,
            modifiers: Modifiers { shift, ..Modifiers::COMMAND } };
        let raw = egui::RawInput { events: vec![cmd(true), cmd(false)], ..Default::default() };
        let (mut dup, mut none) = (0, 0);
        let _ = ctx.run(raw, |ctx| {
            assert!(take_typed_text(ctx).is_empty());
            let kb = Keybinds::default();
            dup += kb.consume(ctx, Keybind::Duplicate) as u32;
            none += kb.consume(ctx, Keybind::SelectNone) as u32;
        });
        assert_eq!((dup, none), (1, 1));
    }

    #[test]
    fn inline_markdown() {
        assert_eq!(
            parse_inline("Die **Spitze** ist `0,4 mm` dick, siehe /tmp/x/teil.stl."),
            vec![
                Seg::Text("Die ".into(), false),
                Seg::Text("Spitze".into(), true),
                Seg::Text(" ist ".into(), false),
                Seg::Code("0,4 mm".into()),
                Seg::Text(" dick, siehe ".into(), false),
                Seg::Path("/tmp/x/teil.stl".into()),
                Seg::Text(".".into(), false),
            ]
        );
        assert_eq!(
            parse_inline("[Doku](https://example.com) und https://a.b/c"),
            vec![
                Seg::Link("Doku".into(), "https://example.com".into()),
                Seg::Text(" und ".into(), false),
                Seg::Link("https://a.b/c".into(), "https://a.b/c".into()),
            ]
        );
        assert_eq!(
            parse_inline("`/tmp/a/b.goo`"),
            vec![Seg::Path("/tmp/a/b.goo".into())]
        );
        assert_eq!(
            parse_inline("mit /login anmelden"),
            vec![Seg::Text("mit /login anmelden".into(), false)]
        );
    }

    #[test]
    fn markdown_lines() {
        assert_eq!(heading("## Ergebnis"), Some("Ergebnis"));
        assert_eq!(heading("#hashtag"), None);
        assert_eq!(list_item("- Punkt"), Some(("•".into(), "Punkt")));
        assert_eq!(list_item("12. Schritt"), Some(("12.".into(), "Schritt")));
        assert_eq!(list_item("3D-Ansicht"), None);
    }

    /// Markdown-Tabellen: Kopf, Trennzeile entfällt, Zellen auf Spaltenzahl gebracht, `|` in
    /// Code trennt nicht; ohne Trennzeile keine Tabelle.
    #[test]
    fn markdown_tables() {
        let lines = [
            "| Lage | Stützen | Höhe |",
            "|:--|--:|:-:|",
            "| **A** | 2.179 | 12 mm |",
            "| B | `a|b` |",
            "|---|---|---|",
        ];
        let t = parse_table(&lines).unwrap();
        assert_eq!(t.head, ["Lage", "Stützen", "Höhe"]);
        assert_eq!(
            t.rows,
            vec![vec!["**A**".to_owned(), "2.179".into(), "12 mm".into()], vec!["B".into(), "`a|b`".into(), String::new()]]
        );
        assert_eq!(parse_inline(&t.rows[0][0]), vec![Seg::Text("A".into(), true)]);
        // ohne äußeren Strich am Ende, mit maskiertem Strich
        assert_eq!(table_cells("| a | b \\| c").unwrap(), ["a", "b | c"]);
        // keine Trennzeile → keine Tabelle (Zeilen bleiben Text)
        assert_eq!(parse_table(&["| a | b |", "| c | d |"]), None);
        assert_eq!(parse_table(&["| a | b |"]), None);
        assert!(is_separator(&["---".into(), ":-:".into()]));
        assert!(!is_separator(&["--x".into()]));
    }

    /// T8: Ampel-/Statuszeichen werden gezeichnet (Varianten-Wähler geschluckt), übrige Zeichen
    /// ohne Glyphe fallen weg statt als □ zu erscheinen.
    #[test]
    fn emoji_become_marks_or_vanish() {
        assert_eq!(
            parse_inline("🟢 ok, 🟡 prüfen, 🔴 kritisch"),
            vec![
                Seg::Mark(Mark::Dot(Signal::Green)),
                Seg::Text(" ok, ".into(), false),
                Seg::Mark(Mark::Dot(Signal::Yellow)),
                Seg::Text(" prüfen, ".into(), false),
                Seg::Mark(Mark::Dot(Signal::Red)),
                Seg::Text(" kritisch".into(), false),
            ]
        );
        assert_eq!(
            parse_inline("⚠️ **Achtung** ✅❌✔ ✖ 🟠⚪⚫"),
            vec![
                Seg::Mark(Mark::Warning),
                Seg::Text(" ".into(), false),
                Seg::Text("Achtung".into(), true),
                Seg::Text(" ".into(), false),
                Seg::Mark(Mark::Check),
                Seg::Mark(Mark::Cross),
                Seg::Mark(Mark::Check),
                Seg::Text(" ".into(), false),
                Seg::Mark(Mark::Cross),
                Seg::Text(" ".into(), false),
                Seg::Mark(Mark::Dot(Signal::Orange)),
                Seg::Mark(Mark::Ring),
                Seg::Mark(Mark::Dot(Signal::Neutral)),
            ]
        );
        // in Code bleibt der Text, wie er ist
        assert_eq!(parse_inline("`🟢`"), vec![Seg::Code("🟢".into())]);
        assert_eq!(mark_at("⚠\u{FE0F}x"), Some((Mark::Warning, "⚠\u{FE0F}".len())));
        assert_eq!(mark_at("x🟢"), None);

        // Schrift ohne Emoji: Zeichen fallen weg, doppelter Leerraum entsteht nicht
        let ascii = |c: char| c.is_ascii() || "äöüß–".contains(c);
        assert_eq!(drop_missing("Fertig 🚀 und 👍🏽 gut", ascii), "Fertig und gut");
        assert_eq!(drop_missing("🎉 Erledigt", ascii), "Erledigt");
        assert_eq!(drop_missing("1️⃣ Schritt", ascii), "1 Schritt");
        assert!(matches!(drop_missing("ganz normal – ü", ascii), std::borrow::Cow::Borrowed(_)));
        // Pfeil mit Ersatz in der Schrift: ersetzt statt entfernt (ohne Ersatz-Glyphe: entfernt)
        let arrow = crate::interface::glyphs::ARROW_RIGHT;
        let with_icons = |c: char| ascii(c) || ('\u{E000}'..='\u{F8FF}').contains(&c);
        assert_eq!(drop_missing("A → B", with_icons), format!("A {arrow} B"));
        assert_eq!(drop_missing("A → B", ascii), "A B");

        // echte Schrift (egui-Standard): kein Zeichen ohne Glyphe bleibt übrig
        let ctx = Context::default();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let font = FontId::proportional(13.0);
                let text = "Lage A 🦄 \u{E000} ok";
                let shown = displayable(ui, text, &font);
                assert!(ui.fonts_mut(|f| shown.chars().all(|c| c.is_whitespace() || f.has_glyph(&font, c))), "{shown}");
                assert!(shown.starts_with("Lage A") && shown.ends_with("ok"), "{shown}");
            });
        });
    }

    /// Signalfarben der Statuszeichen: als Grafik ≥ 3 : 1 gegen Leiste, Fenster und
    /// Tabellenstreifen, hell und dunkel.
    #[test]
    fn signal_colors_readable() {
        use crate::interface::theme::{contrast, visuals};
        for theme in [egui::Theme::Dark, egui::Theme::Light] {
            let v = visuals(theme);
            for signal in [Signal::Green, Signal::Yellow, Signal::Orange, Signal::Red, Signal::Blue, Signal::Neutral] {
                for bg in [v.panel_fill, v.window_fill, v.faint_bg_color] {
                    let c = contrast(signal_color(v.dark_mode, signal), bg);
                    assert!(c >= 3.0, "{theme:?} {signal:?}: {c:.2} gegen {bg:?}");
                }
            }
        }
    }

    /// T9: Spaltenbreiten – passt alles, natürlich; sonst kurze Spalten natürlich, Rest
    /// anteilig, Summe = verfügbare Breite; nur bei extrem vielen Spalten breiter (Scrollen).
    #[test]
    fn table_column_widths() {
        let sum = |w: &[f32]| w.iter().sum::<f32>();
        assert_eq!(column_widths(&[50.0, 80.0], &[30.0, 40.0], 300.0), [50.0, 80.0]);
        let w = column_widths(&[40.0, 60.0, 500.0], &[30.0, 50.0, 90.0], 400.0);
        assert_eq!(&w[..2], [40.0, 60.0], "kurze Spalten behalten ihre Breite");
        assert!((sum(&w) - 400.0).abs() < 0.01, "{w:?}");
        // zwei lange Spalten: im Verhältnis 1 : 2
        let w = column_widths(&[40.0, 300.0, 600.0], &[30.0, 60.0, 60.0], 400.0);
        assert_eq!(w[0], 40.0);
        assert!((w[2] / w[1] - 2.0).abs() < 0.01, "{w:?}");
        assert!((sum(&w) - 400.0).abs() < 0.01);
        // Untergrenze längstes Wort
        let w = column_widths(&[300.0, 900.0], &[150.0, 60.0], 400.0);
        assert!(w[0] >= 150.0 && (sum(&w) - 400.0).abs() < 0.01, "{w:?}");
        // zu viele Spalten: Notlösung, breiter als verfügbar
        let w = column_widths(&[200.0; 20], &[80.0; 20], 400.0);
        assert!(sum(&w) > 400.0);
        assert!(w.iter().all(|&x| x == MIN_COLUMN));
    }

    /// T9: 5 × 3-Tabelle in der Standardbreite der Leiste (~480 px): keine Zelle breiter als ihre
    /// Spalte, alle Spalten zusammen nicht breiter als der Platz, kein Scrollen; die lange Spalte
    /// „Bewertung“ bricht um.
    #[test]
    fn table_fits_chat_width() {
        let lines = [
            "| Lage | Stützen | Bewertung |",
            "|---|--:|---|",
            "| A (flach) | 1.841 | 🟡 prüfen – große flache Unterseite, Saugnapf-Gefahr beim Abziehen |",
            "| B 45° | 2.179 | 🟢 ok – wenige Inseln, Stützen auf der Rückseite, kaum sichtbare Spuren |",
            "| C 30° | 1.204 | 🔴 kritisch – lange Stützen über 40 mm, Gefahr des Umknickens |",
            "| D 60° | 980 | 🟠 mittel – Abzugsfläche groß, aber gut verteilt |",
            "| E aufrecht | 640 | ⚪ keine Bewertung |",
        ];
        let t = parse_table(&lines).unwrap();
        let ctx = Context::default();
        let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(480.0, 2000.0));
        let raw = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
        let _ = ctx.run(raw, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let left = ui.max_rect().left();
                let width = ui.available_width();
                let layout = table(ui, &t, &mut Vec::new());
                assert!(!layout.scroll);
                assert_eq!(layout.widths.len(), 3);
                assert!(layout.widths.iter().sum::<f32>() <= layout.avail + 0.01, "{:?}", layout.widths);
                assert_eq!(layout.cells.len(), 6);
                for row in &layout.cells {
                    for (rect, w) in row.iter().zip(&layout.widths) {
                        assert!(rect.width() <= w + 0.5, "Zelle {rect:?} breiter als Spalte {w}");
                        assert!(rect.right() <= left + width + 0.5, "Zelle {rect:?} ragt über den Rand");
                    }
                }
                // „Bewertung“ bricht um (mehrzeilig), kurze Spalten nicht
                let row_h = layout.cells[0][0].height();
                assert!(layout.cells[1][2].height() > 1.5 * row_h, "kein Umbruch: {:?}", layout.cells[1][2]);
                assert!(layout.cells[1][1].height() < 1.5 * row_h);

                // sehr viele Spalten: Notlösung Scrollen
                let wide: Vec<String> = (0..30).map(|i| format!("Spalte{i}")).collect();
                let many = Table { head: wide.clone(), rows: vec![wide] };
                assert!(table(ui, &many, &mut Vec::new()).scroll);
            });
        });
    }

    #[test]
    fn paths_become_file_names() {
        assert_eq!(
            file_names(r#"{"path":"/Users/a/Modelle/teil.stl","scale":1}"#),
            r#"{"path":"teil.stl","scale":1}"#
        );
        assert_eq!(
            file_names("load_mesh: Fehler – STL lesen: /Users/a/b/x.stl."),
            "load_mesh: Fehler – STL lesen: x.stl."
        );
        assert_eq!(file_names("~/out/a.goo gespeichert"), "a.goo gespeichert");
        assert_eq!(file_names("10 mm/s bei 1/2 Höhe"), "10 mm/s bei 1/2 Höhe");
        assert_eq!(file_names("siehe https://x.org/a/b"), "siehe https://x.org/a/b");
    }

    #[test]
    fn context_prefix_round_trip() {
        let r = Reference {
            model: Some("island_hook.stl".into()),
            tab: "Supports",
        };
        let sent = format!("{} mach die Spitzen dicker", r.prefix());
        let (context, body) = split_context(&sent);
        assert_eq!(body, "mach die Spitzen dicker");
        assert!(context.is_some_and(|c| c.contains("island_hook.stl")));
        assert_eq!(split_context("[x] y"), (None, "[x] y"));
    }

    #[test]
    fn tool_steps_grouped_per_turn() {
        let call = |id: &str, name: &str| ChatEntry::ToolCall {
            id: id.into(),
            name: name.into(),
            input: String::new(),
        };
        let result = |id: &str| ChatEntry::ToolResult {
            id: id.into(),
            content: String::new(),
            is_error: false,
        };
        let entries = vec![
            ChatEntry::User {
                text: "a".into(),
                via_button: false,
                shown: None,
                attachments: vec![],
            },
            ChatEntry::Assistant("x".into()),
            call("1", "mcp__orsa__generate_supports"),
            result("1"),
            call("2", "mcp__orsa__render"),
            result("2"),
            call("3", "mcp__orsa__render"),
            ChatEntry::TurnEnd {
                duration: Duration::from_secs(12),
                is_error: false,
            },
            ChatEntry::User {
                text: "b".into(),
                via_button: true,
                shown: None,
                attachments: vec![],
            },
            call("4", "mcp__orsa__slice"),
        ];
        let groups = group_steps(&entries, &interim_notes(&entries), true);
        assert_eq!(groups.len(), 2);
        assert_eq!((groups[0].at, groups[0].steps.len()), (2, 3));
        assert_eq!(groups[0].end, Some((Duration::from_secs(12), false)));
        assert!(groups[0].steps[1].result.is_some() && groups[0].steps[2].result.is_none());
        assert_eq!(step_names(&groups[0].steps), "generate_supports, render");
        assert!(groups[1].running && groups[1].at == 9);
    }

    #[test]
    fn cards_and_scene_updates_once_per_turn() {
        let user = || ChatEntry::User {
            text: "a".into(),
            via_button: false,
            shown: None,
            attachments: vec![],
        };
        let card = |tab: &str, title: &str| ChatEntry::Card {
            tab: tab.into(),
            title: title.into(),
        };
        let sys = |t: &str| ChatEntry::System(t.into());
        let entries = vec![
            sys("12:00 · Mit Claude verbunden"),                  // 0 vor dem ersten Zug: bleibt
            user(),                                               // 1
            ChatEntry::Assistant("x".into()),                     // 2
            card("model", "Netz"),                                // 3
            sys("12:01 · Szene aktualisiert (1 Objekte)"),        // 4
            card("orient", "Lagevorschläge"),                     // 5
            ChatEntry::Assistant("y".into()),                     // 6
            card("model", "Netz"),                                // 7
            sys("12:02 · Szene aktualisiert (2 Objekte)"),        // 8
            card("orient", "Lagevorschläge"),                     // 9
            card("model", "Netz"),                                // 10
            sys("12:02 · Szene aktualisiert (3 Objekte)"),        // 11
            ChatEntry::TurnEnd {
                duration: Duration::from_secs(5),
                is_error: false,
            },                                                    // 12
            sys("12:03 · Szene aktualisiert von x (1 Objekte)"), // 13 nach dem Zug: bleibt
            user(),                                               // 14 laufender Zug
            card("model", "Netz"),                                // 15
            ChatEntry::Assistant("z".into()),                     // 16
            card("model", "Netz"),                                // 17
        ];
        // Karten-Verweise nur am letzten Zug (T22): die des ersten Zuges (9, 10) entfallen
        assert_eq!(
            display_order(&entries),
            [0, 1, 2, 6, 12, 11, 13, 14, 16, 17]
        );
        let text = transcript_text(&entries);
        assert_eq!(text.matches("→ Netz").count(), 1);
        assert_eq!(text.matches("Szene aktualisiert (").count(), 1);
    }

    /// T22: Sprungknöpfe zu Karten stehen nur am letzten Zug, je Reiter einmal – auch wenn
    /// Karten nach dem Zugende nachkommen; ältere Züge zeigen keine mehr.
    #[test]
    fn card_chips_only_at_the_last_turn() {
        let user = || ChatEntry::User { text: "a".into(), via_button: false, shown: None, attachments: vec![] };
        let card = |tab: &str, title: &str| ChatEntry::Card { tab: tab.into(), title: title.into() };
        let end = || ChatEntry::TurnEnd { duration: Duration::from_secs(1), is_error: false };
        let entries = vec![
            user(),                              // 0
            card("supports", "Halt"),            // 1
            card("model", "Netz"),               // 2
            end(),                               // 3
            card("supports", "Halt"),            // 4 nach dem Zug nachgekommen
            user(),                              // 5 letzter Zug
            ChatEntry::Assistant("Antwort".into()), // 6
            card("orient", "Lagevorschläge"),    // 7
            end(),                               // 8
            card("orient", "Lagevorschläge"),    // 9 nachgekommen: derselbe Reiter → nur einmal
            card("supports", "Halt"),            // 10
        ];
        let order = display_order(&entries);
        let cards: Vec<usize> = order.iter().copied().filter(|&i| matches!(entries[i], ChatEntry::Card { .. })).collect();
        assert_eq!(cards, [9, 10]);
        let text = transcript_text(&entries);
        assert_eq!((text.matches("→ Halt").count(), text.matches("→ Lagevorschläge").count()), (1, 1));
        assert_eq!(text.matches("→ Netz").count(), 0, "älterer Zug: kein Sprungknopf mehr");
        // ohne eigene Nachricht (nur Live-Ereignisse) bleibt der letzte je Reiter
        let only = vec![card("model", "Netz"), card("model", "Netz")];
        assert_eq!(display_order(&only), [1]);
    }

    fn tip(title: &str, actions: Vec<Option<TipAction>>, answer: Option<&str>, scene: Option<u64>) -> ChatEntry {
        ChatEntry::Tip {
            tab: "supports".into(),
            title: title.into(),
            kind: "Frage".into(),
            text: String::new(),
            options: vec!["Flacher kippen".into(), "So lassen".into()],
            actions,
            answer: answer.map(Into::into),
            scene,
        }
    }

    /// Claudes Rückfrage kommt per Werkzeug vor dem Text mit der Begründung, steht aber unter
    /// ihm am Ende des Zuges (auch hinter Karten und Systemzeilen) – fertig und noch laufend.
    #[test]
    fn question_stands_below_the_reasoning() {
        let user = || ChatEntry::User { text: "a".into(), via_button: false, shown: None, attachments: vec![] };
        let call = ChatEntry::ToolCall { id: "1".into(), name: "mcp__orsa__ask_choice".into(), input: String::new() };
        let result = ChatEntry::ToolResult { id: "1".into(), content: String::new(), is_error: false };
        let entries = vec![
            user(),                                         // 0
            call.clone(),                                   // 1
            result.clone(),                                 // 2
            tip("Wie weiter?", vec![None, None], None, None), // 3
            ChatEntry::Assistant("Begründung".into()),      // 4
            ChatEntry::Card { tab: "supports".into(), title: "Halt".into() }, // 5
            ChatEntry::System("12:00 · Szene aktualisiert".into()), // 6
            ChatEntry::TurnEnd { duration: Duration::from_secs(3), is_error: false }, // 7
            user(),                                         // 8 laufender Zug
            tip("Und jetzt?", vec![None, None], None, None), // 9
            ChatEntry::Assistant("Weil …".into()),          // 10
        ];
        assert_eq!(display_order(&entries), [0, 1, 2, 4, 7, 6, 3, 8, 10, 9]);
        let text = transcript_text(&entries);
        assert!(text.find("Begründung").unwrap() < text.find("Wie weiter?").unwrap());
    }

    /// T18: Kurze Zwischenbemerkungen vor weiteren Werkzeugaufrufen wandern in den Schritte-Block;
    /// die Antwort, Begründungen vor Rückfragen und längere Texte bleiben sichtbar.
    #[test]
    fn interim_notes_move_into_the_steps() {
        let user = || ChatEntry::User { text: "a".into(), via_button: false, shown: None, attachments: vec![] };
        let call = |id: &str, name: &str| ChatEntry::ToolCall { id: id.into(), name: name.into(), input: String::new() };
        let result = |id: &str| ChatEntry::ToolResult { id: id.into(), content: String::new(), is_error: false };
        let end = || ChatEntry::TurnEnd { duration: Duration::from_secs(1), is_error: false };
        let text = |t: &str| ChatEntry::Assistant(t.into());
        let note = "Supports generated; check risks instead of parsing the large report.";
        let long = "Lage A ist übernommen. Die Stützen stehen, zwei gelbe Punkte an der Unterseite \
                    sind noch offen. Die Höhe bleibt bei 42 mm, die Druckzeit steigt dadurch leicht \
                    auf etwa zwei Stunden.";
        assert!(long.chars().count() > NOTE_MAX_CHARS);

        // Text → Werkzeug → Text: erster in den Schritten, letzter sichtbar
        let entries = vec![user(), text(note), call("1", "mcp__orsa__generate_supports"), result("1"), text("Fertig."), end()];
        assert_eq!(interim_notes(&entries), [false, true, false, false, false, false]);
        let groups = group_steps(&entries, &interim_notes(&entries), false);
        assert_eq!(groups[0].notes, [(0, note)]);
        let copied = transcript_text(&entries);
        assert!(copied.contains(&format!("  · {note}")) && copied.contains("Claude: Fertig."), "{copied}");

        // Antwort → render → Ende: die Antwort bleibt sichtbar (auch während render noch läuft)
        let entries = vec![user(), text("Lage A übernommen."), call("1", "mcp__orsa__render"), result("1"), end()];
        assert!(!interim_notes(&entries).contains(&true));
        assert!(!interim_notes(&entries[..3]).contains(&true), "laufender Zug");

        // Lange Begründung → Werkzeug → kurze Notiz: Begründung sichtbar
        let entries = vec![user(), text(long), call("1", "mcp__orsa__render"), result("1"), text("Ok."), end()];
        assert!(!interim_notes(&entries).contains(&true));
        // … auch als Liste
        let entries = vec![user(), text("- Stützen gesetzt\n- Risiken prüfen"), call("1", "x"), text("Ok."), end()];
        assert!(!interim_notes(&entries).contains(&true));

        // Text → ask_choice bzw. → Werkzeug mit Lage-Vorschau-Karte: Begründung bleibt sichtbar
        let preview = vec![Some(TipAction::ApplyPreview), Some(TipAction::DiscardPreview)];
        let entries = vec![
            user(),                                            // 0
            text("Lage B ist flacher."),                       // 1 vor Rückfrage
            call("1", "mcp__orsa__ask_choice"),                // 2
            tip("Welche Lage?", vec![None, None], None, None), // 3
            result("1"),                                       // 4
            text("Ich zeige die Vorschau."),                   // 5 vor Vorschau-Karte
            call("2", "mcp__orsa__preview_orientation"),       // 6
            tip("Vorschau", preview, None, None),              // 7
            result("2"),                                       // 8
            text("Kurz notiert."),                             // 9 → Schritte
            call("3", "mcp__orsa__render"),                    // 10
            result("3"),                                       // 11
            text("Fertig."),                                   // 12
            end(),                                             // 13
        ];
        let notes = interim_notes(&entries);
        assert_eq!((0..entries.len()).filter(|&i| notes[i]).collect::<Vec<_>>(), [9]);
        assert_eq!(group_steps(&entries, &notes, false)[0].notes, [(2, "Kurz notiert.")]);
        // die Frage steht weiter unter ihrer Begründung (T15)
        let order = display_order(&entries);
        let pos = |i: usize| order.iter().position(|&k| k == i).unwrap();
        assert!(pos(1) < pos(3) && pos(5) < pos(7));

        // Notizen werden je Zug bewertet: der letzte Text eines Zuges bleibt immer sichtbar
        let entries = vec![user(), text(note), end(), user(), call("1", "x"), text("y"), end()];
        assert!(!interim_notes(&entries).contains(&true));
    }

    /// Die eigene Blase (und der kopierte Verlauf) zeigt bei einer Antwort nur die gewählte Option.
    #[test]
    fn answer_bubble_shows_only_the_choice() {
        let entries = vec![ChatEntry::User {
            text: "Ja, kippen (Vorschlag: Gekippte Lage suchen?)".into(),
            via_button: false,
            shown: Some("Ja, kippen".into()),
            attachments: vec![],
        }];
        let text = transcript_text(&entries);
        assert!(text.ends_with(": Ja, kippen"), "{text}");
    }

    /// Antwortknöpfe gelten nicht mehr, wenn sich die Szene seit der Frage geändert hat oder eine
    /// neuere Frage sie ersetzt; Lage-Vorschauen nur durch eine neuere Vorschau.
    #[test]
    fn stale_and_replaced_questions_are_inactive() {
        let preview = || vec![Some(TipAction::ApplyPreview), Some(TipAction::DiscardPreview)];
        let entries = vec![
            tip("Vorschau", preview(), None, Some(1)),         // 0
            tip("Alt", vec![None, None], None, Some(1)),       // 1 ersetzt durch 3
            tip("Beantwortet", vec![None, None], Some("So lassen"), Some(1)), // 2
            tip("Wie weiter?", vec![None, None], None, Some(2)), // 3
        ];
        let entries = &entries[..];
        assert_eq!(tip_inactive(entries, 3, 2), None);
        assert_eq!(tip_inactive(entries, 3, 3), Some(Inactive::SceneChanged));
        assert_eq!(tip_inactive(entries, 1, 2), Some(Inactive::Replaced));
        assert_eq!(tip_inactive(entries, 2, 5), None, "beantwortet: nur Anzeige");
        assert_eq!(tip_inactive(entries, 0, 7), None, "Vorschau hängt nicht am Stand");

        let mut more = entries.to_vec();
        more.push(tip("Neu", vec![None, None], None, None));
        assert_eq!(tip_inactive(&more, 4, 9), None, "Stand erst am Ende des Frames");
        assert_eq!(tip_inactive(&more, 3, 2), Some(Inactive::Replaced));
        more.push(tip("Vorschau 2", preview(), None, Some(9)));
        assert_eq!(tip_inactive(&more, 0, 9), Some(Inactive::Replaced));
        assert_eq!(tip_inactive(&more, 4, 9), None, "eine Vorschau ersetzt keine Frage");
    }

    /// ORSA: Hat der Nutzer die Vorschau übernommen, während Claude noch arbeitete, und bietet
    /// Claude danach erneut „Übernehmen“ an, steht an der Frage „✓ Bereits übernommen“ (grau,
    /// ohne Knöpfe) – solange keine neue Vorschau offen ist.
    #[test]
    fn stale_preview_tip_renders_as_done() {
        let preview = vec![Some(TipAction::ApplyPreview), Some(TipAction::DiscardPreview)];
        let open = tip("Vorschau", preview.clone(), None, Some(1));
        assert_eq!(preview_settled(&open, false, Some(true)), Some(Settled::Done(tr!("Already applied"))));
        assert_eq!(preview_settled(&open, false, Some(false)), Some(Settled::Done(tr!("Already discarded"))));
        assert_eq!(preview_settled(&open, false, None), Some(Settled::NoPreview));
        assert_eq!(preview_settled(&open, true, Some(true)), None, "neue Vorschau offen: gilt");
        let other = tip("Wie weiter?", vec![None, None], None, Some(1));
        assert_eq!(preview_settled(&other, false, Some(true)), None, "keine Vorschau-Frage");
        let answered = tip("Vorschau", preview, Some("Übernehmen"), Some(1));
        assert_eq!(preview_settled(&answered, false, Some(true)), None, "schon beantwortet");

        let options = vec![tr!("Apply").to_owned(), tr!("Discard").to_owned()];
        let done = tr!("Already applied");
        let view = TipView { answer: Some(done), ..tip_view("Vorschau", &options) };
        let mut h = Ax::new();
        let out = h.frame(0.0, vec![], |ui| tip_block(ui, &view, true, false, &mut Vec::new()));
        let nodes = &out.platform_output.accesskit_update.as_ref().unwrap().nodes;
        let labels: Vec<String> = nodes.iter().filter_map(|(_, n)| n.label().or(n.value()).map(|l| l.to_string())).collect();
        assert!(labels.iter().any(|l| l == &format!("{CHECK} {done}")), "{labels:?}");
        let buttons = nodes.iter().filter(|(_, n)| n.role() == egui::accesskit::Role::Button).count();
        assert_eq!(buttons, 0, "keine Antwortknöpfe mehr");
    }

    // ------------------------------------------------------------ P1: kein Klick ohne Klick

    /// Chat-Teile ohne Fenster, mit AccessKit und fester Zeit je Frame.
    struct Ax {
        ctx: Context,
        time: f64,
    }

    impl Ax {
        fn new() -> Self {
            let ctx = Context::default();
            ctx.enable_accesskit();
            Self { ctx, time: 0.0 }
        }

        /// Ein Frame `dt` Sekunden nach dem vorigen; `add` zeichnet in die Mittelfläche.
        fn frame(&mut self, dt: f64, events: Vec<egui::Event>, mut add: impl FnMut(&mut Ui)) -> egui::FullOutput {
            self.time += dt;
            let raw = egui::RawInput {
                events,
                time: Some(self.time),
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 800.0))),
                ..Default::default()
            };
            self.ctx.run(raw, |ctx| {
                CentralPanel::default().show(ctx, |ui| add(ui));
            })
        }
    }

    fn ax_click(target: egui::accesskit::NodeId) -> egui::Event {
        egui::Event::AccessKitActionRequest(egui::accesskit::ActionRequest {
            action: egui::accesskit::Action::Click,
            target,
            data: None,
        })
    }

    fn mouse_click(pos: egui::Pos2) -> Vec<egui::Event> {
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        vec![egui::Event::PointerMoved(pos), button(true), button(false)]
    }

    /// Knopf mit Namen `label` im AccessKit-Baum: Id und Mitte.
    fn button(out: &egui::FullOutput, label: &str) -> (egui::accesskit::NodeId, egui::Pos2) {
        let nodes = &out.platform_output.accesskit_update.as_ref().expect("AccessKit an").nodes;
        let (id, node) = (nodes.iter())
            .find(|(_, n)| n.role() == egui::accesskit::Role::Button && n.label().as_deref() == Some(label))
            .unwrap_or_else(|| panic!("kein Knopf „{label}“"));
        let b = node.bounds().expect("Lage");
        (*id, pos2(((b.x0 + b.x1) / 2.0) as f32, ((b.y0 + b.y1) / 2.0) as f32))
    }

    fn tip_view<'a>(title: &'a str, options: &'a [String]) -> TipView<'a> {
        TipView { index: 7, title, kind: "Frage", text: "", options, answer: None, inactive: None }
    }

    fn answers(acts: &[Act]) -> Vec<(String, Origin)> {
        (acts.iter())
            .filter_map(|a| match a {
                Act::Answer(_, choice, _, origin) => Some((choice.clone(), origin.clone())),
                _ => None,
            })
            .collect()
    }

    /// Ids der Antwortknöpfe einer Rückfrage, ermittelt in einem eigenen Kontext (sie hängen nur
    /// vom Inhalt ab, nicht von Lage oder Vorgeschichte).
    fn option_ids(title: &str, options: &[String]) -> Vec<egui::accesskit::NodeId> {
        let mut h = Ax::new();
        let out = h.frame(0.0, vec![], |ui| tip_block(ui, &tip_view(title, options), false, false, &mut Vec::new()));
        let labels: Vec<String> = match options.is_empty() {
            true => vec![tr!("Apply").to_owned(), tr!("Dismiss").to_owned()],
            false => options.to_vec(),
        };
        labels.iter().map(|l| button(&out, l).0).collect()
    }

    /// P1: AX-Klick auf einen Startvorschlag sendet ihn (mit Herkunft); erscheint im nächsten
    /// Frame Claudes Rückfrage, beantwortet weder eine wiederholte Aktion noch eine Aktion an ihre
    /// erste Option sie – erst ein Klick, wenn sie schon eine Weile zu sehen ist.
    #[test]
    fn starter_then_question_is_not_answered_without_click() {
        let starter = "Prüfe den Halt der Stützen von tray.stl";
        let options = vec!["Ja, kippen".to_owned(), "Nein".to_owned()];
        let title = "Gekippte Lage suchen?";
        let tip_ids = option_ids(title, &options);

        let mut h = Ax::new();
        let mut acts = Vec::new();
        let mut out = h.frame(0.0, vec![], |ui| starter_chip(ui, starter, true, &mut acts));
        for _ in 0..4 {
            out = h.frame(0.1, vec![], |ui| starter_chip(ui, starter, true, &mut acts));
        }
        let (chip, _) = button(&out, starter);
        assert!(!tip_ids.contains(&chip), "Startvorschlag und Antwort haben verschiedene Ids");
        h.frame(0.1, vec![ax_click(chip)], |ui| starter_chip(ui, starter, true, &mut acts));
        assert!(matches!(&acts[..], [Act::Send(t, Origin::Accessibility)] if t == starter));
        acts.clear();

        // nächster Frame: statt des Vorschlags die Rückfrage; dieselbe Aktion noch einmal und eine
        // an die erste Option
        let events = vec![ax_click(chip), ax_click(tip_ids[0])];
        let out = h.frame(0.016, events, |ui| tip_block(ui, &tip_view(title, &options), false, false, &mut acts));
        assert_eq!(button(&out, "Ja, kippen").0, tip_ids[0]);
        assert!(acts.is_empty(), "im Erscheinungs-Frame zählt nichts");
        // auch kurz danach nicht (AX und Maus)
        h.frame(0.1, vec![ax_click(tip_ids[0])], |ui| tip_block(ui, &tip_view(title, &options), false, false, &mut acts));
        let (_, pos) = button(&out, "Ja, kippen");
        h.frame(0.1, mouse_click(pos), |ui| tip_block(ui, &tip_view(title, &options), false, false, &mut acts));
        assert!(answers(&acts).is_empty(), "noch keine {ARM_DELAY} s zu sehen");
        // ohne Klick bleibt die Frage offen
        for _ in 0..20 {
            h.frame(0.5, vec![], |ui| tip_block(ui, &tip_view(title, &options), false, false, &mut acts));
        }
        assert!(acts.is_empty());
        // ein echter Klick danach zählt, mit Herkunft
        h.frame(0.1, vec![ax_click(tip_ids[1])], |ui| tip_block(ui, &tip_view(title, &options), false, false, &mut acts));
        h.frame(0.1, mouse_click(pos), |ui| tip_block(ui, &tip_view(title, &options), false, false, &mut acts));
        assert_eq!(answers(&acts), [("Nein".to_owned(), Origin::Accessibility), ("Ja, kippen".to_owned(), Origin::Mouse)]);
    }

    /// P1: Die Vorschau-Karte („Übernehmen“/„Verwerfen“) nimmt im Erscheinungs-Frame und kurz
    /// danach nichts an, auch nicht, wenn sie während Claudes Arbeit gesperrt war und eben erst
    /// bedienbar wurde.
    #[test]
    fn preview_card_is_not_applied_without_click() {
        let title = "Lage A übernehmen?";
        let ids = option_ids(title, &[]);
        let apply = tr!("Apply");
        let mut h = Ax::new();
        let mut acts = Vec::new();
        let draw = |h: &mut Ax, dt: f64, busy: bool, acts: &mut Vec<Act>| {
            h.frame(dt, vec![ax_click(ids[0])], |ui| tip_block(ui, &tip_view(title, &[]), busy, false, acts));
        };
        draw(&mut h, 0.0, false, &mut acts);
        assert!(acts.is_empty(), "Erscheinungs-Frame");

        // gesperrt, solange Claude arbeitet; im Frame der Freigabe und kurz danach kein Übernehmen
        for _ in 0..10 {
            draw(&mut h, 0.5, true, &mut acts);
        }
        draw(&mut h, 0.5, false, &mut acts);
        draw(&mut h, 0.1, false, &mut acts);
        assert!(acts.is_empty(), "eben erst bedienbar");
        draw(&mut h, 0.3, false, &mut acts);
        assert_eq!(answers(&acts), [(apply.to_owned(), Origin::Accessibility)]);
    }

    /// P1: Verschwindet ein Knopf und erscheint wieder, beginnt die Frist neu.
    #[test]
    fn reappearing_button_is_armed_again() {
        let options = vec!["A".to_owned()];
        let ids = option_ids("Frage", &options);
        let mut h = Ax::new();
        let mut acts = Vec::new();
        h.frame(0.0, vec![], |ui| tip_block(ui, &tip_view("Frage", &options), false, false, &mut acts));
        h.frame(1.0, vec![], |ui| tip_block(ui, &tip_view("Frage", &options), false, false, &mut acts));
        h.frame(1.0, vec![], |_| {});
        h.frame(1.0, vec![ax_click(ids[0])], |ui| tip_block(ui, &tip_view("Frage", &options), false, false, &mut acts));
        assert!(acts.is_empty());
        h.frame(0.4, vec![ax_click(ids[0])], |ui| tip_block(ui, &tip_view("Frage", &options), false, false, &mut acts));
        assert_eq!(answers(&acts).len(), 1);
    }

    /// H2: Ein Antwortknopf, der schon länger als [`ARM_DELAY`] im Baum steht, nimmt eine
    /// AX-Aktion an, auch wenn dazwischen kein Frame gezeichnet wurde (Fenster im Hintergrund).
    /// Im ersten Frame nach dem Erscheinen zählt sie nicht (P1) – dann steht ein Hinweis am Knopf.
    #[test]
    fn ax_click_counts_by_time_not_frames() {
        let options = vec!["Bohren".to_owned(), "So lassen".to_owned()];
        let title = "Loch bohren?";
        let ids = option_ids(title, &options);
        let draw = |h: &mut Ax, dt: f64, events: Vec<egui::Event>, acts: &mut Vec<Act>| {
            h.frame(dt, events, |ui| tip_block(ui, &tip_view(title, &options), false, false, acts))
        };

        // erscheint, dann 5 s kein Frame; die Aktion weckt den nächsten
        let mut h = Ax::new();
        let mut acts = Vec::new();
        draw(&mut h, 0.0, vec![], &mut acts);
        draw(&mut h, 5.0, vec![ax_click(ids[0])], &mut acts);
        assert_eq!(answers(&acts), [("Bohren".to_owned(), Origin::Accessibility)]);
        assert_eq!(Origin::Accessibility.to_string(), "accessibility (AccessKit)");

        // erster Frame nach dem Erscheinen: verworfen, mit sichtbarem Hinweis
        let mut h = Ax::new();
        let mut acts = Vec::new();
        draw(&mut h, 0.0, vec![], &mut acts);
        draw(&mut h, 0.016, vec![ax_click(ids[0])], &mut acts);
        assert!(acts.is_empty(), "eben erst erschienen");
        let out = draw(&mut h, 0.016, vec![], &mut acts);
        let notice = tr!("Not ready yet – please click again.");
        let nodes = &out.platform_output.accesskit_update.as_ref().unwrap().nodes;
        assert!(
            nodes.iter().any(|(_, n)| n.value().as_deref() == Some(notice)),
            "Hinweis am Knopf"
        );
        // danach zählt die nächste Aktion, und der Hinweis verschwindet
        draw(&mut h, 0.4, vec![ax_click(ids[0])], &mut acts);
        assert_eq!(answers(&acts), [("Bohren".to_owned(), Origin::Accessibility)]);
        let out = draw(&mut h, 0.016, vec![], &mut acts);
        let nodes = &out.platform_output.accesskit_update.as_ref().unwrap().nodes;
        assert!(!nodes.iter().any(|(_, n)| n.value().as_deref() == Some(notice)));
    }

    /// Trefferprüfung wie bei AccessKit (macOS: Element an einer Stelle): Kinder von hinten,
    /// verborgene Teilbäume und namenlose Behälter übersprungen.
    fn hit(out: &egui::FullOutput, p: egui::Pos2) -> Option<egui::accesskit::NodeId> {
        use egui::accesskit::{Node, NodeId, Role};
        let update = out.platform_output.accesskit_update.as_ref().expect("AccessKit an");
        let map: std::collections::HashMap<NodeId, Node> = update.nodes.iter().cloned().collect();
        fn walk(map: &std::collections::HashMap<NodeId, Node>, id: NodeId, p: egui::Pos2) -> Option<NodeId> {
            let node = &map[&id];
            if node.is_hidden() {
                return None;
            }
            if let Some(hit) = node.children().iter().rev().find_map(|c| walk(map, *c, p)) {
                return Some(hit);
            }
            let (x, y) = (p.x as f64, p.y as f64);
            let inside = node.bounds().is_some_and(|b| b.x0 <= x && x < b.x1 && b.y0 <= y && y < b.y1);
            (inside && node.role() != Role::GenericContainer).then_some(id)
        }
        walk(&map, update.tree.as_ref().unwrap().root, p)
    }

    /// H2: Antwortknöpfe am Ende eines langen (scrollenden) Verlaufs sind Knöpfe mit Namen und
    /// Klick-Aktion, und die Trefferprüfung an ihrer Mitte findet sie (nicht die Ziehfläche des
    /// Scrollbereichs); AXPress darauf beantwortet die Frage.
    #[test]
    fn answer_buttons_in_long_transcript_are_hit() {
        let options = vec!["Bohren".to_owned(), "So lassen".to_owned()];
        let title = "Loch bohren?";
        let mut h = Ax::new();
        let mut acts = Vec::new();
        let mut draw = |h: &mut Ax, dt: f64, events: Vec<egui::Event>| {
            h.frame(dt, events, |ui| {
                transcript_area().show(ui, |ui| {
                    for i in 0..60 {
                        ui.label(format!("Zeile {i} des Verlaufs"));
                    }
                    tip_block(ui, &tip_view(title, &options), false, false, &mut acts);
                });
            })
        };
        draw(&mut h, 0.0, vec![]);
        let out = draw(&mut h, 1.0, vec![]);
        let mut targets = Vec::new();
        for label in &options {
            let (id, pos) = button(&out, label);
            let nodes = &out.platform_output.accesskit_update.as_ref().unwrap().nodes;
            let node = &nodes.iter().find(|(n, _)| *n == id).unwrap().1;
            assert!(node.supports_action(egui::accesskit::Action::Click), "{label}: Klick-Aktion");
            assert!(!node.is_disabled(), "{label}: bedienbar");
            assert!(pos.y < 800.0, "{label}: zu sehen (ans Ende gescrollt)");
            assert_eq!(hit(&out, pos), Some(id), "{label}: Trefferprüfung");
            targets.push(id);
        }
        draw(&mut h, 1.0, vec![ax_click(targets[1])]);
        drop(draw);
        assert_eq!(answers(&acts), [("So lassen".to_owned(), Origin::Accessibility)]);
    }

    /// U5: Eine Systemzeile, deren Verlaufsschritt zurückgenommen ist, steht durchgestrichen mit
    /// „(rückgängig)“ – nach ⇧⌘Z wieder normal. Zeilen ohne Schritt bleiben unberührt.
    #[test]
    fn undone_events_are_marked() {
        use crate::core::history::{History, SliceConfigAction};
        let mut project = crate::core::project::Project::default();
        let mut history = History::default();
        let mut chat = AssistantChat::new(None, None, None, None);
        let drilled = format!("{} 1", tr!("Holes drilled:"));
        history.track(SliceConfigAction::Supersample(Default::default()).into());
        chat.push_system_step(drilled.clone(), history.last_step());
        chat.push_system(tr!("Connected to Claude"));
        history.track(SliceConfigAction::Supersample(Default::default()).into());
        chat.push_system_step(drilled.clone(), history.last_step());
        assert!(undone_lines(&chat, &history).is_empty());
        assert!(history.undo_in(&mut project));
        assert_eq!(undone_lines(&chat, &history), [2].into());
        assert!(history.undo_in(&mut project));
        assert_eq!(undone_lines(&chat, &history), [0, 2].into());
        assert!(history.redo_in(&mut project));
        assert_eq!(undone_lines(&chat, &history), [2].into());

        // gezeichnet: Text und „(rückgängig)“ dahinter, nur an der zurückgenommenen Zeile
        let ctx = Context::default();
        let out = ctx.run(egui::RawInput::default(), |ctx| {
            CentralPanel::default().show(ctx, |ui| {
                for (i, e) in chat.entries().iter().enumerate() {
                    if let ChatEntry::System(text) = e {
                        system_line(ui, text, undone_lines(&chat, &history).contains(&i));
                    }
                }
            });
        });
        let mut texts = Vec::new();
        fn walk(s: &egui::Shape, out: &mut Vec<String>) {
            match s {
                egui::Shape::Text(t) => out.push(t.galley.text().to_owned()),
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                _ => {}
            }
        }
        out.shapes.iter().for_each(|c| walk(&c.shape, &mut texts));
        let marked: Vec<bool> = texts.iter().map(|t| t.ends_with(&format!("{drilled} {}", tr!("(undone)")))).collect();
        assert_eq!(marked, [false, false, true], "{texts:?}");
        chat.reset();
        assert!(chat.step_of(0).is_none(), "neue Unterhaltung: keine alten Zuordnungen");
    }
}
