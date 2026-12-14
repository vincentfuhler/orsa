//! mslicer-ai: Chat-Leiste rechts (G9) – Unterhaltung mit Claude über die angemeldete
//! Claude-Code-CLI (Backend: [`crate::system::assistant_chat`]).
//!
//! - Angedockt rechts (`SidePanel`, 300 px bis 50 % des Fensters, Breite in der Konfiguration);
//!   die Szene wird schmaler, die Karten bleiben in der Szene. Eingeklappt ein 36-px-Streifen mit
//!   Stern, Punkt für Ungelesenes und Drehsymbol während eines Laufs. ⌘J klappt auf und zu.
//! - Kopf: Status mit Laufzeit, „über Claude-Abo“ (nur wenn die CLI das Abo bestätigt hat),
//!   Hinweise zur Einrichtung, Stopp, Menü „…“ (Neue Unterhaltung, Vorige Szene, …).
//! - Verlauf: Nachrichten mit einfachem Markdown, Werkzeugschritte je Antwort als eine
//!   aufklappbare Zeile, Systemereignisse grau mittig, Karten als Chip zum Reiter, Vorschläge mit
//!   Antwortknöpfen, Fehler mit „Erneut versuchen“.
//! - Eingabe: Bezug-Chip „<Modell> · <Reiter>“ (geht als Kontext mit), Enter sendet,
//!   ⇧Enter macht einen Zeilenumbruch; während eines Laufs wird „Senden“ zu „Abbrechen“.

use std::{path::PathBuf, time::Duration};

use egui::{
    Align, Button, CentralPanel, Color32, Context, CornerRadius, CursorIcon, Frame, Id, Key,
    KeyboardShortcut, Label, Layout, Margin, Modifiers, Rect, RichText, ScrollArea, Sense,
    SidePanel, Spinner, Stroke, TextEdit, TopBottomPanel, Ui, pos2, vec2,
};
use egui_phosphor::regular::{
    ARROW_DOWN, ARROW_RIGHT, CARET_DOWN, CARET_RIGHT, CHECK, DOTS_THREE, STOP, X,
};

use crate::{
    core::App,
    interface::{
        cards::{self, ASSIST_YELLOW},
        ribbon::{self, RibbonTab},
        theme::ACCENT,
    },
    system::{
        assistant_chat::{AssistantChat, Auth, ChatEntry, ChatError, ChatStatus, short_tool_name},
        live::{self, Live, LogLevel},
    },
};

const MIN_WIDTH: f32 = 300.0;
const STRIP_WIDTH: f32 = 36.0;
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
}

// ---------------------------------------------------------------- Schnittstelle

/// Kann der Chat Nachrichten senden? Nein ohne CLI, ohne Anmeldung oder bei API-Abrechnung –
/// dann kopieren die Assistenten-Knöpfe ihren Satz wie bisher.
pub fn usable(chat: &AssistantChat) -> bool {
    chat.available()
        && matches!(chat.auth(), Auth::Subscription | Auth::Unknown)
        && !matches!(
            chat.status(),
            ChatStatus::Error(
                ChatError::NotLoggedIn(_)
                    | ChatError::ApiKeyBilling(_)
                    | ChatError::CliMissing
                    | ChatError::WorkingDir(_)
            )
        )
}

/// Schickt `text` (mit Bezug, falls nicht entfernt) an Claude und klappt die Leiste auf.
/// `via_button` = über einen Assistenten-Knopf (Zusatz „über Knopf“ im Verlauf).
pub fn send(app: &mut App, ctx: &Context, text: &str, via_button: bool) -> bool {
    let full = match active_reference(app, ctx) {
        Some(r) => format!("{} {}", r.prefix(), text.trim()),
        None => text.to_owned(),
    };
    app.config.ui.assistant_collapsed = false;
    app.state.chat.scroll_to_end = true;
    app.assistant_chat.send_with(&full, via_button).is_ok()
}

/// Setzt `text` ins Eingabefeld (⌥-Klick auf einen Assistenten-Knopf), ohne zu senden.
pub fn put_in_field(app: &mut App, text: &str) {
    app.state.chat.input = text.to_owned();
    app.state.chat.focus = true;
    app.config.ui.assistant_collapsed = false;
}

/// Pro Frame vor der Szene: Leiste bzw. Streifen. Assistent aus → keine Leiste, kein Prozess.
pub fn ui(app: &mut App, ctx: &Context) {
    if !app.config.ui.assistant {
        app.assistant_chat.shutdown();
        return;
    }
    shortcut(app, ctx);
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

fn panel(app: &mut App, ctx: &Context) {
    let max = (ctx.content_rect().width() * 0.5).max(MIN_WIDTH);
    let width = app.config.ui.chat_width.clamp(MIN_WIDTH, max);
    let resp = SidePanel::right("mslicer_ai_chat")
        .resizable(true)
        .default_width(width)
        .width_range(MIN_WIDTH..=max)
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
    let w = resp.response.rect.width();
    if (w - app.config.ui.chat_width).abs() > 0.5 {
        app.config.ui.chat_width = w;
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
                    .on_hover_text("⌘J")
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

    // Status: bereit · arbeitet … (mm:ss) · Fehler, dazu „über Claude-Abo“
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let small = |text: String, color: Color32| RichText::new(text).size(12.0).color(color);
        match chat.status() {
            ChatStatus::Idle if chat.available() => ui.label(small(tr!("ready").into(), weak)),
            ChatStatus::Idle => ui.label(small(tr!("not available").into(), weak)),
            ChatStatus::Starting => {
                ui.add(Spinner::new().size(12.0));
                ui.label(small(tr!("starting …").into(), weak))
            }
            ChatStatus::Working { since, task } => {
                ui.add(Spinner::new().size(12.0));
                let text = format!("{task} {}", mmss(since.elapsed()));
                ui.add(Label::new(small(text, weak)).truncate())
            }
            ChatStatus::Error(_) => ui.label(small(tr!("error").into(), error_color(ui))),
        };
        if *chat.auth() == Auth::Subscription {
            ui.label(small(format!("· {}", tr!("via Claude subscription")), weak));
        }
    });

    // Live-Kanal: wer die Szene steuert, ggf. wer übernehmen möchte
    if let Some(live) = app.live.as_ref() {
        let owner = live.owner();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let color = if owner.is_some() { ok_color(ui) } else { weak };
            let (r, _) = ui.allocate_exact_size(vec2(8.0, 16.0), Sense::hover());
            ui.painter().circle_filled(r.center(), 4.0, color);
            let text = match &owner {
                Some(o) if o.starts_with(live::CHAT_CLIENT_PREFIX) => {
                    tr!("Chat connected").to_owned()
                }
                Some(o) => format!("{} {o}", tr!("connected to")),
                None if live.connected() => tr!("connected").to_owned(),
                None => tr!("waiting for connection").to_owned(),
            };
            let resp = ui.add(Label::new(RichText::new(text).size(12.0).color(weak)).truncate());
            resp.on_hover_ui(|ui| live_tooltip(ui, live));
        });
        if let Some(client) = live.pending_client() {
            ui.horizontal_wrapped(|ui| {
                let warn = crate::interface::theme::warn_text_for(ui.visuals());
                let text = format!("{client} {}", tr!("wants to take over the scene –"));
                ui.label(RichText::new(text).size(12.0).color(warn));
                ui.small_button(tr!("Take Over"))
                    .on_hover_text(tr!("Gives this session the right to change the scene."))
                    .clicked()
                    .then(|| action = Some(HeadAction::TakeOver(client.clone())));
            });
        }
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

/// Hinweis zur Einrichtung (CLI fehlt, nicht angemeldet, Abo-Limit, API-Abrechnung). Andere
/// Fehler stehen nur im Verlauf.
fn setup_hint(chat: &AssistantChat) -> Option<String> {
    if !chat.available() {
        return Some(ChatError::CliMissing.message());
    }
    let err = match (chat.status(), chat.auth()) {
        (ChatStatus::Error(err), _) => err.clone(),
        (_, Auth::NotLoggedIn) => ChatError::NotLoggedIn(String::new()),
        (_, Auth::ApiKey(source)) => ChatError::ApiKeyBilling(source.clone()),
        _ => return None,
    };
    Some(match err {
        ChatError::NotLoggedIn(_) => {
            tr!("Log in to the Claude CLI (claude, then /login)").to_owned()
        }
        ChatError::UsageLimit {
            resets: Some(resets),
            ..
        } => {
            format!(
                "{} {resets}",
                tr!("Subscription limit reached, available again from")
            )
        }
        ChatError::UsageLimit { resets: None, .. } => {
            tr!("Subscription limit reached, try again later").to_owned()
        }
        err @ (ChatError::ApiKeyBilling(_) | ChatError::CliMissing | ChatError::WorkingDir(_)) => {
            err.message()
        }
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
    for e in entries {
        match e {
            ChatEntry::User { text, .. } => out.push(format!("{}: {text}", tr!("You"))),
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
    Send(String),
    /// Antwort auf den Vorschlag (Index, Antwort, Titel)
    Answer(usize, String, String),
    /// Nachricht unverändert erneut senden (Text inkl. Bezug, über Knopf)
    Retry(String, bool),
    /// Karten-Chip: in den Reiter springen
    Jump(String),
    Restore,
    Reveal(String),
}

fn history(app: &mut App, ui: &mut Ui) {
    let mut acts = Vec::new();
    // Leerzustand, solange es nur Systemzeilen gibt (diese stehen darunter)
    let entries = app.assistant_chat.entries();
    if entries.iter().all(|e| matches!(e, ChatEntry::System(_))) {
        ScrollArea::vertical()
            .id_salt("mslicer_ai_chat_empty")
            .auto_shrink([false, false])
            .stick_to_bottom(true)
            .show(ui, |ui| {
                empty_state(app, ui, &mut acts);
                ui.add_space(12.0);
                for e in app.assistant_chat.entries() {
                    if let ChatEntry::System(text) = e {
                        system_line(ui, text);
                    }
                }
            });
    } else {
        let can_restore = app.live.as_ref().is_some_and(Live::has_previous_scene);
        transcript(
            ui,
            &app.assistant_chat,
            &mut app.state.chat,
            can_restore,
            &mut acts,
        );
    }

    let ctx = ui.ctx().clone();
    for act in acts {
        match act {
            Act::Send(text) => {
                send(app, &ctx, &text, false);
            }
            Act::Answer(index, choice, title) => {
                let text = format!("{choice} ({}: {title})", tr!("Suggestion"));
                if send(app, &ctx, &text, false) {
                    app.assistant_chat.answer_tip(index, &choice);
                }
            }
            Act::Retry(text, via_button) => {
                app.state.chat.scroll_to_end = true;
                let _ = app.assistant_chat.send_with(&text, via_button);
            }
            Act::Jump(tab) => {
                if let Some(tab) = tab_from_key(&tab) {
                    ribbon::set_active_tab(&ctx, tab);
                }
                app.config.ui.result_card = true;
            }
            Act::Restore => live::restore_previous_scene(app),
            Act::Reveal(path) => reveal(&path),
        }
    }
}

/// Leerzustand: kurze Erklärung und Vorschlags-Chips zum aktiven Reiter.
fn empty_state(app: &App, ui: &mut Ui, acts: &mut Vec<Act>) {
    let weak = ui.visuals().weak_text_color();
    ui.add_space(28.0);
    ui.vertical_centered(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(28.0, 28.0), Sense::hover());
        cards::star(ui, r.center(), 12.0, ASSIST_YELLOW);
        ui.label(RichText::new(tr!("Ask Claude about your print")).size(14.0).strong());
        ui.add(
            Label::new(
                RichText::new(tr!("Claude works with the mslicer-ai tools: orientation, supports and checks before printing."))
                    .size(12.0)
                    .color(weak),
            )
            .wrap(),
        );
    });
    ui.add_space(14.0);
    let model = cards::focus_model(app).map(|i| app.project.models[i].name.clone());
    let Some(model) = model else {
        ui.add(
            Label::new(
                RichText::new(tr!("Import a model first – suggestions will appear here."))
                    .size(12.0)
                    .color(weak),
            )
            .wrap(),
        );
        return;
    };
    let enabled = app.assistant_chat.available() && !app.assistant_chat.is_busy();
    ui.spacing_mut().item_spacing.y = 6.0;
    for sentence in ribbon::suggestions(ribbon::active_tab(ui.ctx()))
        .into_iter()
        .take(SUGGESTIONS)
    {
        let text = sentence.replace("{model}", &model);
        let chip = Button::new(RichText::new(&text).size(12.5))
            .wrap()
            .corner_radius(CornerRadius::same(12));
        if ui.add_enabled(enabled, chip).clicked() {
            acts.push(Act::Send(text));
        }
    }
}

/// Werkzeugschritte einer Antwort (zwischen Nutzernachricht und Zugende).
struct Steps<'a> {
    /// Index des ersten Werkzeugeintrags (dort steht die Zeile)
    at: usize,
    steps: Vec<Step<'a>>,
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

fn group_steps(entries: &[ChatEntry], busy: bool) -> Vec<Steps<'_>> {
    let mut groups = Vec::new();
    let mut current: Option<Steps> = None;
    for (i, e) in entries.iter().enumerate() {
        match e {
            ChatEntry::User { .. } => groups.extend(current.take()),
            ChatEntry::ToolCall { id, name, input } => {
                let group = current.get_or_insert_with(|| Steps {
                    at: i,
                    steps: Vec::new(),
                    end: None,
                    running: false,
                });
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

fn transcript(
    ui: &mut Ui,
    chat: &AssistantChat,
    st: &mut ChatUi,
    can_restore: bool,
    acts: &mut Vec<Act>,
) {
    let entries = chat.entries();
    let busy = chat.is_busy();
    let groups = group_steps(entries, busy);
    let last_error = entries
        .iter()
        .rposition(|e| matches!(e, ChatEntry::Error(_)));
    let last_tip = entries
        .iter()
        .rposition(|e| matches!(e, ChatEntry::Tip { .. }));
    let scroll_to_end = std::mem::take(&mut st.scroll_to_end);

    let out = ScrollArea::vertical()
        .id_salt("mslicer_ai_chat_history")
        .stick_to_bottom(true)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.add_space(10.0);
            ui.spacing_mut().item_spacing.y = 8.0;
            let mut groups = groups.iter().peekable();
            let mut last_user: Option<(&str, bool)> = None;
            for (i, e) in entries.iter().enumerate() {
                match e {
                    ChatEntry::User { text, via_button } => {
                        last_user = Some((text, *via_button));
                        user_bubble(ui, text, *via_button);
                    }
                    ChatEntry::Assistant(text) => markdown(ui, text, acts),
                    ChatEntry::ToolCall { .. } | ChatEntry::ToolResult { .. } => {
                        if let Some(group) = groups.next_if(|g| g.at == i) {
                            steps_row(ui, group);
                        }
                    }
                    ChatEntry::TurnEnd { .. } => {}
                    ChatEntry::System(text) => system_line(ui, text),
                    ChatEntry::Error(err) => {
                        let retry = (Some(i) == last_error && !busy)
                            .then_some(last_user)
                            .flatten();
                        error_row(ui, err, retry, acts);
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
                        let tip = TipView {
                            index: i,
                            title,
                            kind,
                            text,
                            options,
                            answer: answer.as_deref(),
                        };
                        tip_block(ui, &tip, busy, restore, acts);
                    }
                }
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

/// Eigene Nachricht: rechtsbündig mit hellem Grund; Bezug klein darüber, „über Knopf“ darunter.
fn user_bubble(ui: &mut Ui, text: &str, via_button: bool) {
    let (context, body) = split_context(text);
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
                    if let Some(context) = context {
                        ui.add(Label::new(RichText::new(context).size(11.0).color(weak)).wrap());
                    }
                    ui.add(Label::new(RichText::new(body).size(13.0)).wrap());
                });
            });
        if via_button {
            ui.label(RichText::new(tr!("via button")).size(11.0).color(weak));
        }
    });
}

/// Systemereignis: kleine graue Zeile mittig.
fn system_line(ui: &mut Ui, text: &str) {
    let weak = ui.visuals().weak_text_color();
    ui.vertical_centered(|ui| {
        ui.add(Label::new(RichText::new(text).size(11.0).color(weak)).wrap());
    });
}

/// Rote Zeile mit Meldung; die letzte bekommt „Erneut versuchen“ (sendet die letzte Nachricht).
fn error_row(ui: &mut Ui, err: &ChatError, retry: Option<(&str, bool)>, acts: &mut Vec<Act>) {
    let red = error_color(ui);
    Frame::new()
        .stroke(Stroke::new(1.0_f32, red.gamma_multiply(0.6)))
        .corner_radius(CornerRadius::same(4))
        .inner_margin(Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(Label::new(RichText::new(err.message()).size(12.0).color(red)).wrap());
            if let Some((text, via_button)) = retry
                && ui.button(tr!("Try Again")).clicked()
            {
                acts.push(Act::Retry(text.to_owned(), via_button));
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
            ui.horizontal_wrapped(|ui| {
                let defaults = [tr!("Apply").to_owned(), tr!("Dismiss").to_owned()];
                let options = if tip.options.is_empty() {
                    &defaults[..]
                } else {
                    tip.options
                };
                for option in options {
                    let b = ui.add_enabled(!busy, Button::new(RichText::new(option).size(12.5)));
                    if b.on_disabled_hover_text(tr!("Claude is working …"))
                        .clicked()
                    {
                        acts.push(Act::Answer(tip.index, option.clone(), tip.title.to_owned()));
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
            });
        });
    let r = inner.response.rect;
    let edge = if answered { weak } else { ASSIST_YELLOW };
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
            let count = match n {
                1 => tr!("1 step").to_owned(),
                _ => format!("{n} {}", tr!("steps")),
            };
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
        for (k, step) in group.steps.iter().enumerate() {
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
                ui.add(Label::new(RichText::new(step.input).size(11.5).color(weak)).truncate());
            });
            if let Some((content, _)) = step.result
                && !content.trim().is_empty()
            {
                row.response.on_hover_text(content);
            }
        }
    });
}

// ---------------------------------------------------------------- einfaches Markdown

#[derive(Debug, PartialEq)]
enum Seg {
    Text(String, bool),
    Code(String),
    Link(String, String),
    Path(String),
}

/// Antworttext mit einfachem Markdown: Überschriften (fett), Listen, Codeblöcke, **fett**,
/// `Code`, Links und Dateipfade (Klick zeigt die Datei im Finder).
fn markdown(ui: &mut Ui, text: &str, acts: &mut Vec<Act>) {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 3.0;
        let mut code: Option<String> = None;
        for line in text.lines() {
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
            ui.add(Label::new(RichText::new(code.trim_end()).monospace().size(12.0)).wrap());
        });
}

fn inline(ui: &mut Ui, text: &str, strong: bool, acts: &mut Vec<Act>) {
    let link = ui.visuals().hyperlink_color;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        for seg in parse_inline(text) {
            match seg {
                Seg::Text(text, bold) => {
                    let mut rt = RichText::new(text).size(13.0);
                    if bold || strong {
                        rt = rt.strong();
                    }
                    ui.add(Label::new(rt).wrap());
                }
                Seg::Code(code) => {
                    ui.add(Label::new(RichText::new(code).code().size(12.0)).wrap());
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
    });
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

/// Zeigt die Datei im Finder (macOS), sonst den Ordner.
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

// ---------------------------------------------------------------- Eingabe

fn input(app: &mut App, ui: &mut Ui) {
    let ctx = ui.ctx().clone();
    let available = app.assistant_chat.available();
    let busy = app.assistant_chat.is_busy();
    let weak = ui.visuals().weak_text_color();

    // Bezug-Chip „Modell · Reiter“ (entfernbar)
    let label = reference(app, &ctx).label();
    if available && app.state.chat.context_dismissed.as_deref() != Some(label.as_str()) {
        let mut dismiss = false;
        let chip = Frame::new()
            .fill(ui.visuals().faint_bg_color)
            .stroke(Stroke::new(
                1.0_f32,
                ui.visuals().widgets.noninteractive.bg_stroke.color,
            ))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin {
                left: 8,
                right: 4,
                top: 1,
                bottom: 1,
            })
            .show(ui, |ui| {
                ui.set_max_width(ui.available_width() - 16.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    let x = ui
                        .add(
                            Button::new(RichText::new(X).size(11.0))
                                .frame(false)
                                .small(),
                        )
                        .on_hover_text(tr!("Send without this reference"));
                    dismiss = x.clicked();
                    ui.add(Label::new(RichText::new(&label).size(11.5).color(weak)).truncate());
                });
            });
        chip.response
            .on_hover_text(tr!("Sent along as context with the next message."));
        if dismiss {
            app.state.chat.context_dismissed = Some(label);
        }
        ui.add_space(4.0);
    }

    let id = Id::new(INPUT_ID);
    let row_h = ui.text_style_height(&egui::TextStyle::Body);
    let mut submit = false;
    let mut cancel = false;
    let st = &mut app.state.chat;
    ui.horizontal(|ui| {
        let button_w = 84.0;
        let field_w = (ui.available_width() - button_w - ui.spacing().item_spacing.x).max(80.0);
        ScrollArea::vertical()
            .id_salt("mslicer_ai_chat_input_scroll")
            .max_height(INPUT_ROWS * row_h + 8.0)
            .auto_shrink([true, true])
            .stick_to_bottom(true)
            .show(ui, |ui| {
                let hint = if available {
                    tr!("Message to Claude …")
                } else {
                    tr!("Claude CLI not found")
                };
                let edit = TextEdit::multiline(&mut st.input)
                    .id(id)
                    .desired_rows(1)
                    .desired_width(field_w)
                    .hint_text(hint)
                    .return_key(KeyboardShortcut::new(Modifiers::SHIFT, Key::Enter));
                let resp = ui.add_enabled(available, edit);
                if std::mem::take(&mut st.focus) && available {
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
        let size = vec2(button_w, 26.0);
        if busy {
            let stop = Button::new(tr!("Stop")).min_size(size);
            cancel = ui.add(stop).on_hover_text(tr!("Stop Claude")).clicked();
        } else {
            let enabled = available && !st.input.trim().is_empty();
            let text = RichText::new(tr!("Send")).color(Color32::WHITE);
            let send = Button::new(text).fill(ACCENT).min_size(size);
            submit |= ui
                .add_enabled(enabled, send)
                .on_hover_text(tr!(
                    "Enter sends, ⇧Enter starts a new line, ⌘J opens or closes the chat."
                ))
                .clicked();
        }
    });

    if cancel {
        app.assistant_chat.cancel();
    }
    if submit && !app.state.chat.input.trim().is_empty() {
        let text = std::mem::take(&mut app.state.chat.input);
        if !send(app, &ctx, &text, false) {
            app.state.chat.input = text; // nicht gesendet (z. B. CLI-Fehler): Text bleibt stehen
        }
        app.state.chat.focus = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
            },
            ChatEntry::Assistant("x".into()),
            call("1", "mcp__mslicer-ai__generate_supports"),
            result("1"),
            call("2", "mcp__mslicer-ai__render"),
            result("2"),
            call("3", "mcp__mslicer-ai__render"),
            ChatEntry::TurnEnd {
                duration: Duration::from_secs(12),
                is_error: false,
            },
            ChatEntry::User {
                text: "b".into(),
                via_button: true,
            },
            call("4", "mcp__mslicer-ai__slice"),
        ];
        let groups = group_steps(&entries, true);
        assert_eq!(groups.len(), 2);
        assert_eq!((groups[0].at, groups[0].steps.len()), (2, 3));
        assert_eq!(groups[0].end, Some((Duration::from_secs(12), false)));
        assert!(groups[0].steps[1].result.is_some() && groups[0].steps[2].result.is_none());
        assert_eq!(step_names(&groups[0].steps), "generate_supports, render");
        assert!(groups[1].running && groups[1].at == 9);
    }
}
