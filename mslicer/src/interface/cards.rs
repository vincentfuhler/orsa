//! mslicer-ai: Karten über der 3D-Ansicht nach Entwurf (Main.dc.html).
//!
//! - links „Objekte“: Modelle mit Kennzahlen zum aktiven Reiter; Klick wählt, Doppelklick
//!   benennt um, Rechtsklick öffnet Farbe, Ausblenden, Ersetzen, Sammeln, Löschen …
//! - rechts das Ergebnis des aktiven Reiters (Netz, Lage, Halt, Slice-Ergebnis, Drucker,
//!   Belichtungstest, Darstellung). Hat der Assistent (mslicer-ai) eine Karte geliefert, steht
//!   sie hier statt der Werte, die die App selbst kennt.
//!
//! Nur Information und wenige Aktionen – Einstellungen stehen im Menüband.

use common::{misc::separate_thousands, units::Centimeter};
use egui::{
    Align, Align2, Area, Button, Color32, Context, CornerRadius, CursorIcon, DragValue, FontId,
    Frame, Id, Label, Layout, Margin, Order, Pos2, Rect, RichText, ScrollArea, Sense, Shape,
    Stroke, TextEdit, Theme, Ui, Widget, pos2, text::{CCursorRange, LayoutJob}, vec2,
};
use egui_phosphor::regular::{CUBE_TRANSPARENT, EYE_SLASH, TRASH_SIMPLE};

use crate::{
    core::{
        App,
        history::{Action, ModelAction},
        project::{Collection, RenameState, model::ModelId},
        state::Tool,
    },
    interface::{
        components::{being_edited, history_tracked_model},
        keybinds::Keybind,
        panels::{models::duplicate_selected, resin, slice_config, sliced},
        ribbon::{self, RibbonTab},
    },
    system::live::{Card, LiveModelInfo, LiveRole, LogLevel},
    task::{FileDialog, ReloadModel, SplitBodies},
};

const LEFT_WIDTH: f32 = 260.0;
const RIGHT_WIDTH: f32 = 290.0;
pub(crate) const MARGIN: f32 = 16.0;
const ASSIST_WIDTH: f32 = 380.0;
/// Abstand zwischen Objekte-Karte und Assistent-Bereich
const GAP: f32 = 12.0;
/// Kopfzeile einer Karte samt Rahmen (zu `max_height` der Scroll-Fläche hinzu)
const CARD_HEAD: f32 = 40.0;
/// Schichtansicht: Leiste mit Schichtzähler und Druckzeit am unteren Rand freilassen
pub(crate) const SLICED_BAR: f32 = 34.0;
/// Platz rechts für die Ergebnis-Karte samt Abständen (Fenster „Schicht-Details“ steht links daneben)
pub(crate) const RIGHT_CARD_SPACE: f32 = MARGIN + RIGHT_WIDTH + 2.0 + GAP;
const LOG_SHOWN: usize = 5;
/// Zeilen je Protokolleintrag im Assistent-Bereich (danach „…“)
const LOG_ROWS: usize = 2;
const ASSIST_YELLOW: Color32 = Color32::from_rgb(0xe7, 0xaf, 0x00);
const PRINT_TARGET: &str = "mslicer_ai_print_target";

#[derive(Clone, Copy)]
struct Style {
    fill: Color32,
    line: Color32,
    head_bg: Color32,
    title: Color32,
    label: Color32,
    value: Color32,
    weak: Color32,
    warn: Color32,
    ok: Color32,
    active_bg: Color32,
    /// eingelassene Fläche (Vorschlag im Assistent-Bereich)
    inset: Color32,
}

fn style(theme: Theme) -> Style {
    match theme {
        Theme::Dark => Style {
            fill: Color32::from_rgb(42, 49, 56),
            line: Color32::from_rgb(61, 70, 80),
            head_bg: Color32::from_rgb(52, 64, 77),
            title: Color32::from_rgb(208, 208, 208),
            label: Color32::from_rgb(195, 201, 209),
            value: Color32::WHITE,
            weak: Color32::from_rgb(169, 176, 184),
            warn: super::theme::warn_text(Theme::Dark),
            ok: Color32::from_rgb(108, 186, 72),
            active_bg: Color32::from_rgb(47, 56, 67),
            inset: Color32::from_rgb(35, 42, 49),
        },
        Theme::Light => Style {
            fill: Color32::from_rgb(250, 251, 253),
            line: Color32::from_rgb(205, 210, 218),
            head_bg: Color32::from_rgb(225, 234, 247),
            title: Color32::from_rgb(60, 66, 76),
            label: Color32::from_rgb(80, 88, 100),
            value: Color32::from_rgb(15, 18, 24),
            weak: Color32::from_rgb(92, 100, 112), // wie theme LIGHT.text_weak: ≥ 4,5 : 1 gegen fill/head_bg/inset
            warn: super::theme::warn_text(Theme::Light),
            ok: Color32::from_rgb(46, 125, 50),
            active_bg: Color32::from_rgb(236, 241, 248),
            inset: Color32::from_rgb(240, 243, 247),
        },
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Tone {
    Normal,
    Weak,
    Warn,
    Ok,
}

impl Tone {
    fn color(self, st: &Style) -> Color32 {
        match self {
            Tone::Normal => st.value,
            Tone::Weak => st.weak,
            Tone::Warn => st.warn,
            Tone::Ok => st.ok,
        }
    }
}

fn de(x: f32, decimals: usize) -> String {
    format!("{x:.decimals$}").replace('.', ",")
}

/// Drehung „138° / −33° / −76°“ (ganze Grad, echtes Minuszeichen, keine „−0°“).
pub(crate) fn deg3(r: [f32; 3]) -> String {
    r.map(|x| format!("{:.0}°", x.round() + 0.0).replace('-', "−")).join(" / ")
}

/// Pro Frame aus der Szene: Tastenkürzel für Modelle, die Karten und der Assistent-Bereich.
/// `gizmo` ist nur in der 3D-Ansicht gesetzt; ohne ist es die Schichtansicht (Leiste am unteren
/// Rand, Schichtregler rechts): dort keine Objekte-Karte, Ergebnis kompakt und der
/// Assistent-Bereich vorübergehend eingeklappt.
pub fn ui(app: &mut App, ctx: &Context, viewport: Rect, gizmo: bool) {
    keybinds(app, ctx);
    let tab = ribbon::active_tab(ctx);
    let st = style(app.config.ui.theme);
    let layers = !gizmo;
    let bottom = MARGIN + if layers { SLICED_BAR } else { 0.0 };
    let collapsed = assistant_collapsed(app, tab, layers);
    // zuerst der Assistent-Bereich: seine Höhe begrenzt die Objekte-Karte darüber
    let ui_cfg = &app.config.ui;
    let assist_h = if ui_cfg.assistant && ui_cfg.assistant_card && app.live.is_some() {
        let (height, toggle) = assistant(app, ctx, viewport, tab, &st, bottom, collapsed);
        if toggle {
            match &mut app.state.layers_assistant_collapsed {
                Some(c) if layers => *c ^= true,
                _ => app.config.ui.assistant_collapsed ^= true,
            }
        }
        height + GAP
    } else {
        0.0
    };
    if app.config.ui.objects_card && !layers {
        objects(app, ctx, viewport, tab, &st, bottom + assist_h);
    }
    if app.config.ui.result_card {
        result(app, ctx, viewport, tab, &st, gizmo, bottom);
    }
}

/// Eingeklappt? In 3D die gespeicherte Einstellung. In der Schichtansicht ein vorübergehender
/// Zustand: anfangs eingeklappt, auf bei einem neuen Vorschlag zum aktiven Reiter, manuell
/// umschaltbar bis zum Verlassen der Schichtansicht.
fn assistant_collapsed(app: &mut App, tab: RibbonTab, layers: bool) -> bool {
    let state = &mut app.state;
    if !layers {
        state.layers_assistant_collapsed = None;
        return app.config.ui.assistant_collapsed;
    }
    let (serial, tip_tab) = app.live.as_ref().map(|l| l.last_tip()).unwrap_or((0, ""));
    let collapsed = match state.layers_assistant_collapsed {
        Some(c) => c,
        None => {
            state.layers_tip_serial = serial;
            true
        }
    };
    let collapsed = if serial != state.layers_tip_serial {
        state.layers_tip_serial = serial;
        collapsed && tip_tab != tab_key(tab)
    } else {
        collapsed
    };
    state.layers_assistant_collapsed = Some(collapsed);
    collapsed
}

// ---------------------------------------------------------------- unten links: Assistent

/// Name des Reiters wie im Menüband.
fn tab_name(tab: RibbonTab) -> &'static str {
    match tab {
        RibbonTab::Model => tr!("Model"),
        RibbonTab::Orient => tr!("Orient"),
        RibbonTab::Supports => tr!("Supports"),
        RibbonTab::Slice => tr!("Slice"),
        RibbonTab::Print => tr!("Print"),
        RibbonTab::Tools => tr!("Tools"),
        RibbonTab::View => tr!("View"),
    }
}

/// Schlüssel des Reiters im Live-Protokoll (`card`, `tip`).
fn tab_key(tab: RibbonTab) -> &'static str {
    match tab {
        RibbonTab::Model => "model",
        RibbonTab::Orient => "orient",
        RibbonTab::Supports => "supports",
        RibbonTab::Slice => "slice",
        RibbonTab::Print => "print",
        RibbonTab::Tools => "tools",
        RibbonTab::View => "view",
    }
}

/// Vierzackiger Stern des Assistenten (aus konvexen Vierecken, egui füllt nur konvex).
fn star(ui: &Ui, center: Pos2, r: f32, color: Color32) {
    let k = r * 0.22;
    for (dx, dy) in [(0.0, -1.0), (1.0, 0.0), (0.0, 1.0), (-1.0, 0.0)] {
        let tip = center + vec2(dx, dy) * r;
        // die beiden Innenpunkte neben der Spitze
        let a = center + vec2(dx - dy, dy + dx) * k;
        let b = center + vec2(dx + dy, dy - dx) * k;
        ui.painter().add(Shape::convex_polygon(vec![center, a, tip, b], color, Stroke::NONE));
    }
}

/// Assistent-Bereich: Kopf (einklappbar), Verbindung, Protokoll, ggf. Vorschlag.
/// Liefert die gezeichnete Höhe und ob der Kopf angeklickt wurde (Ein-/Ausklappen).
#[allow(clippy::too_many_arguments)]
fn assistant(app: &App, ctx: &Context, viewport: Rect, tab: RibbonTab, st: &Style, bottom: f32, collapsed: bool) -> (f32, bool) {
    let Some(live) = app.live.as_ref() else {
        return (0.0, false);
    };
    let st = *st;
    let mut toggle = false;
    let pos = pos2(viewport.left() + MARGIN, viewport.bottom() - bottom);
    let area = Area::new(Id::new("mslicer_ai_assistant"))
        .fixed_pos(pos)
        .pivot(Align2::LEFT_BOTTOM)
        .order(Order::Middle)
        .constrain(false)
        .show(ctx, |ui| {
            let frame = Frame::new()
                .fill(st.fill)
                .stroke(Stroke::new(1.0_f32, st.line))
                .corner_radius(CornerRadius::same(2))
                .show(ui, |ui| {
                    ui.set_width(ASSIST_WIDTH);
                    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);

                    // Kopf: Stern, „ASSISTENT“, rechts der aktive Reiter und Pfeil
                    let (rect, head) = ui.allocate_exact_size(vec2(ASSIST_WIDTH, 34.0), Sense::click());
                    if head.hovered() {
                        ui.painter().rect_filled(rect, 0.0, st.head_bg.gamma_multiply(0.6));
                    }
                    star(ui, rect.left_center() + vec2(19.0, 0.0), 7.0, ASSIST_YELLOW);
                    let p = ui.painter();
                    p.text(rect.left_center() + vec2(34.0, 0.0), Align2::LEFT_CENTER, tr!("Assistant").to_uppercase(), FontId::proportional(11.0), st.title);
                    let arrow = if collapsed { egui_phosphor::regular::CARET_RIGHT } else { egui_phosphor::regular::CARET_DOWN };
                    p.text(rect.right_center() - vec2(12.0, 0.0), Align2::RIGHT_CENTER, format!("{}  {arrow}", tab_name(tab)), FontId::proportional(11.0), st.weak);
                    toggle = head.on_hover_cursor(CursorIcon::PointingHand).clicked();
                    if collapsed {
                        return;
                    }
                    hline(ui, &st);

                    // Verbindung, rechts der Titel der Szene
                    Frame::new().inner_margin(Margin { left: 12, right: 12, top: 8, bottom: 2 }).show(ui, |ui| {
                        ui.set_width(ASSIST_WIDTH - 24.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            let (dot, text) = if live.connected() {
                                (st.ok, format!("{} · {} {}", tr!("connected"), tr!("Port"), live.port()))
                            } else {
                                (st.weak, tr!("waiting for connection").to_owned())
                            };
                            let (r, _) = ui.allocate_exact_size(vec2(8.0, 16.0), Sense::hover());
                            ui.painter().circle_filled(r.center(), 4.0, dot);
                            ui.label(RichText::new(text).size(12.0).color(st.label));
                            if let Some(title) = live.title() {
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.add(Label::new(RichText::new(title).size(12.0).color(st.weak)).truncate());
                                });
                            }
                        });
                    });

                    // Protokoll: die letzten Einträge
                    Frame::new().inner_margin(Margin { left: 12, right: 12, top: 8, bottom: 10 }).show(ui, |ui| {
                        ui.set_width(ASSIST_WIDTH - 24.0);
                        ui.spacing_mut().item_spacing = vec2(0.0, 5.0);
                        ui.label(RichText::new(tr!("Log").to_uppercase()).size(10.0).strong().color(st.weak));
                        let log = live.log();
                        for e in &log[log.len().saturating_sub(LOG_SHOWN)..] {
                            let color = match e.level {
                                LogLevel::Info => Color32::from_rgb(0x8b, 0x95, 0xa3),
                                LogLevel::Ok => st.ok,
                                LogLevel::Warn => st.warn,
                            };
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                let (r, _) = ui.allocate_exact_size(vec2(34.0, 16.0), Sense::hover());
                                ui.painter().text(r.left_center(), Align2::LEFT_CENTER, &e.time, FontId::proportional(12.0), st.weak);
                                let (r, _) = ui.allocate_exact_size(vec2(6.0, 16.0), Sense::hover());
                                ui.painter().circle_filled(r.center(), 3.0, color);
                                log_text(ui, &st, &e.text);
                            });
                        }
                    });

                    // Vorschlag zum aktiven Reiter – nur Anzeige, bestätigt wird im Chat
                    if let Some(tip) = live.tip(tab_key(tab)) {
                        Frame::new().inner_margin(Margin { left: 12, right: 12, top: 0, bottom: 12 }).show(ui, |ui| {
                            let inner = Frame::new()
                                .fill(st.inset)
                                .stroke(Stroke::new(1.0_f32, st.line))
                                .corner_radius(CornerRadius::same(2))
                                .inner_margin(Margin::same(12))
                                .show(ui, |ui| {
                                    ui.set_width(ASSIST_WIDTH - 48.0);
                                    ui.spacing_mut().item_spacing = vec2(8.0, 6.0);
                                    ui.horizontal(|ui| {
                                        ui.add(Label::new(RichText::new(&tip.title).size(13.0).strong().color(st.value)).wrap());
                                        if !tip.kind.is_empty() {
                                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                ui.label(RichText::new(&tip.kind).size(11.0).color(st.weak));
                                            });
                                        }
                                    });
                                    if !tip.text.is_empty() {
                                        ui.add(Label::new(RichText::new(&tip.text).size(12.0).color(st.label)).wrap());
                                    }
                                    note(ui, &st, tr!("Confirm in the chat"));
                                });
                            let r = inner.response.rect;
                            ui.painter().vline(r.left() + 1.0, r.y_range(), Stroke::new(2.0_f32, ASSIST_YELLOW));
                        });
                    }
                });
            // gelbe Oberkante
            let r = frame.response.rect;
            ui.painter().hline(r.x_range(), r.top() + 1.0, Stroke::new(2.0_f32, ASSIST_YELLOW));
        });
    (area.response.rect.height(), toggle)
}

/// Protokolleintrag: Dateipfade auf den Dateinamen gekürzt, höchstens [`LOG_ROWS`] Zeilen
/// (dann „…“); der volle Text steht im Tooltip.
fn log_text(ui: &mut Ui, st: &Style, text: &str) {
    let short = short_paths(text);
    let mut job = LayoutJob::simple(short.to_string(), FontId::proportional(12.0), st.value, ui.available_width());
    job.wrap.max_rows = LOG_ROWS;
    job.wrap.overflow_character = Some('…');
    let (pos, galley, response) = Label::new(job).wrap().selectable(false).layout_in_ui(ui);
    let cut = galley.elided || short != text;
    ui.painter().galley(pos, galley, st.value);
    if cut {
        response.on_hover_text(text);
    }
}

/// Ersetzt Dateipfade („/Users/…/teil.stl“, „C:\…\teil.stl“, „~/…“) durch den Dateinamen.
fn short_paths(text: &str) -> std::borrow::Cow<'_, str> {
    if !text.contains(['/', '\\']) {
        return text.into();
    }
    let words: Vec<String> = text.split(' ').map(short_path).collect();
    words.join(" ").into()
}

fn short_path(word: &str) -> String {
    let core = word.trim_matches(|c: char| "\"'`()[]{}<>,;:!?.«»„“”‚‘’".contains(c));
    let sep = |c: char| c == '/' || c == '\\';
    let rooted = core.starts_with(['/', '~', '.', '\\']) || core.get(1..3).is_some_and(|x| x == ":\\" || x == ":/");
    let is_path = !core.contains("://") && core.contains(sep) && (rooted || core.matches(sep).count() >= 2);
    let name = core.rsplit(sep).find(|x| !x.is_empty());
    match name {
        Some(name) if is_path => word.replacen(core, name, 1),
        _ => word.to_owned(),
    }
}

// ---------------------------------------------------------------- Rahmen und Bausteine

fn card(ctx: &Context, id: &str, pos: Pos2, width: f32, max_height: f32, st: &Style, title: &str, add: impl FnOnce(&mut Ui)) {
    card_with_footer(ctx, id, pos, width, max_height, st, title, &mut (), |ui, _| add(ui), None::<fn(&mut Ui, &mut ())>);
}

/// Karte mit Kopf, scrollbarem Inhalt und optionalem festem Fuß (immer sichtbar, z. B.
/// „Weiter zu …“). Inhalt und Fuß teilen sich `max_height`; die Fußhöhe stammt aus dem
/// vorigen Frame. `data` wird an beide Teile durchgereicht (beide brauchen oft `&mut App`).
#[allow(clippy::too_many_arguments)]
fn card_with_footer<T>(
    ctx: &Context,
    id: &str,
    pos: Pos2,
    width: f32,
    max_height: f32,
    st: &Style,
    title: &str,
    data: &mut T,
    add: impl FnOnce(&mut Ui, &mut T),
    footer: Option<impl FnOnce(&mut Ui, &mut T)>,
) {
    let footer_id = Id::new(id).with("footer_height");
    let footer_h = match footer {
        Some(_) => ctx.data(|d| d.get_temp::<f32>(footer_id)).unwrap_or(0.0),
        None => 0.0,
    };
    let scroll_h = (max_height - footer_h).max(80.0);
    Area::new(Id::new(id))
        .fixed_pos(pos)
        .order(Order::Middle)
        .constrain(false)
        .show(ctx, |ui| {
            // Eine Area begrenzt ihren Inhalt sonst auf die Größe des vorigen Frames – die Karte
            // könnte dann nie wachsen (z. B. beim Reiterwechsel).
            ui.set_max_size(vec2(width + 2.0, scroll_h + footer_h + 48.0));
            Frame::new()
                .fill(st.fill)
                .stroke(Stroke::new(1.0_f32, st.line))
                .corner_radius(CornerRadius::same(2))
                .show(ui, |ui| {
                    ui.set_width(width);
                    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                    Frame::new().inner_margin(Margin { left: 12, right: 12, top: 9, bottom: 9 }).show(ui, |ui| {
                        ui.set_width(width - 24.0);
                        ui.label(RichText::new(title.to_uppercase()).size(11.0).strong().color(st.title));
                    });
                    hline(ui, st);
                    let scroll = ScrollArea::vertical()
                        .id_salt((id, "scroll"))
                        .max_height(scroll_h)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            ui.set_width(width);
                            add(ui, data)
                        });
                    let Some(footer) = footer else { return };
                    // Trennlinie nur, wenn der Inhalt abgeschnitten ist (sonst endet er mit einer)
                    let clipped = scroll.content_size.y > scroll.inner_rect.height() + 1.0;
                    clipped.then(|| hline(ui, st));
                    let height = ui
                        .scope(|ui| {
                            ui.set_width(width);
                            footer(ui, data)
                        })
                        .response
                        .rect
                        .height()
                        + 1.0;
                    if (height - footer_h).abs() > 0.5 {
                        ui.ctx().data_mut(|d| d.insert_temp(footer_id, height));
                        ui.ctx().request_repaint();
                    }
                });
        });
}

fn hline(ui: &mut Ui, st: &Style) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().hline(r.x_range(), r.center().y, Stroke::new(1.0_f32, st.line));
}

/// Block der rechten Karte: Kopf (fett, rechts Markierung), Zeilen, Trennlinie.
fn block(ui: &mut Ui, st: &Style, head: &str, tag: &str, tag_tone: Tone, add: impl FnOnce(&mut Ui)) {
    block_filled(ui, st, head, tag, tag_tone, false, add);
}

fn block_filled(ui: &mut Ui, st: &Style, head: &str, tag: &str, tag_tone: Tone, active: bool, add: impl FnOnce(&mut Ui)) {
    let fill = if active { st.active_bg } else { Color32::TRANSPARENT };
    Frame::new().fill(fill).inner_margin(Margin { left: 12, right: 12, top: 10, bottom: 10 }).show(ui, |ui| {
        ui.set_width(RIGHT_WIDTH - 24.0);
        ui.spacing_mut().item_spacing = vec2(12.0, 5.0);
        ui.horizontal(|ui| {
            ui.add(Label::new(RichText::new(head).size(12.0).strong().color(st.value)).wrap());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                (!tag.is_empty()).then(|| ui.label(RichText::new(tag).size(11.0).color(tag_tone.color(st))));
            });
        });
        add(ui);
    });
    hline(ui, st);
}

/// Zeile „Bezeichnung … Wert“ (Wert rechtsbündig).
fn row(ui: &mut Ui, st: &Style, a: &str, b: &str, tone: Tone) {
    ui.horizontal(|ui| {
        let a_color = if b.is_empty() { tone.color(st) } else { st.label };
        ui.add(Label::new(RichText::new(a).size(12.0).color(a_color)).wrap());
        if !b.is_empty() {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add(Label::new(RichText::new(b).size(12.0).color(tone.color(st))).wrap());
            });
        }
    });
}

fn note(ui: &mut Ui, st: &Style, text: &str) {
    ui.add(Label::new(RichText::new(text).size(11.5).color(st.weak)).wrap());
}

/// Blaue Aktion über die ganze Kartenbreite (wie „Weiter zu Drucken“ im Entwurf);
/// deaktiviert grau mit gedimmter Schrift.
fn action(ui: &mut Ui, label: &str, enabled: bool) -> bool {
    let mut clicked = false;
    Frame::new().inner_margin(Margin::symmetric(12, 10)).show(ui, |ui| {
        let (fill, color) = if enabled {
            (crate::interface::theme::ACCENT, Color32::WHITE)
        } else {
            (ui.visuals().widgets.inactive.weak_bg_fill, ui.visuals().weak_text_color())
        };
        let text = RichText::new(label).size(13.0).strong().color(color);
        let button = Button::new(text)
            .fill(fill)
            .corner_radius(CornerRadius::same(2))
            .min_size(vec2(RIGHT_WIDTH - 24.0, 32.0));
        clicked = ui.add_enabled(enabled, button).clicked();
    });
    clicked
}

fn assistant_card(app: &App, tab: &str) -> Option<Card> {
    app.live.as_ref()?.card(tab, app).cloned()
}

fn show_assistant_card(ui: &mut Ui, st: &Style, card: &Card) {
    for b in &card.blocks {
        let tone = |t: Option<&String>| match t.map(|s| s.as_str()) {
            Some("warn") => Tone::Warn,
            Some("ok") => Tone::Normal,
            _ => Tone::Normal,
        };
        let tag_tone = match b.tag.as_str() {
            "offen" | "unkalibriert" => Tone::Warn,
            "bestanden" | "geschlossen" => Tone::Ok,
            _ => Tone::Weak,
        };
        block_filled(ui, st, &b.head, &b.tag, tag_tone, b.active, |ui| {
            for r in &b.rows {
                let a = r.first().map(String::as_str).unwrap_or("");
                let v = r.get(1).map(String::as_str).unwrap_or("");
                row(ui, st, a, v, tone(r.get(2)));
            }
        });
    }
    Frame::new().inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| note(ui, st, tr!("Provided by the assistant (mslicer-ai).")));
}

/// Modell, auf das sich die Kennzahlen beziehen: das einzeln gewählte, sonst das einzige.
/// Ein Stützen-Objekt des Assistenten steht für sein Modell.
pub(crate) fn focus_model(app: &App) -> Option<usize> {
    let i = match app.state.selected.single_model() {
        Some(id) => app.project.models.iter().position(|m| m.id == id)?,
        // nichts oder mehrere gewählt: erstes Modell (wie im Entwurf stehen die Kennzahlen immer da)
        None if !app.project.models.is_empty() => 0,
        None => return None,
    };
    Some(supports_owner(app, i).unwrap_or(i))
}

/// Angaben des Assistenten zu Modell `i` (nur für Live-Objekte).
fn live_info(app: &App, i: usize) -> Option<LiveModelInfo> {
    app.live.as_ref()?.model_info(app.project.models[i].id)
}

/// Live-Modell (Rolle „model“) – dessen Drehung und Stützenzahl kommen vom Assistenten.
pub(crate) fn assistant_model(app: &App, i: usize) -> Option<LiveModelInfo> {
    live_info(app, i).filter(|x| x.role == LiveRole::Model)
}

/// Für das Stützen-Objekt des Assistenten: Index seines Modells (falls noch in der Szene).
fn supports_owner(app: &App, i: usize) -> Option<usize> {
    let owner = live_info(app, i).filter(|x| x.role == LiveRole::Supports)?.owner?;
    app.project.models.iter().position(|m| m.id == owner)
}

/// Stützenzahl des Assistenten, solange sein Modell in der Szene ist.
pub(crate) fn assistant_supports(app: &App) -> Option<usize> {
    (0..app.project.models.len()).find_map(|i| assistant_model(app, i)?.supports)
}

// ---------------------------------------------------------------- links: Objekte

/// `bottom`: frei zu lassender Abstand unten (Rand, ggf. Assistent-Bereich samt Lücke).
fn objects(app: &mut App, ctx: &Context, viewport: Rect, tab: RibbonTab, st: &Style, bottom: f32) {
    let pos = viewport.min + vec2(MARGIN, MARGIN);
    let max_h = viewport.height() - MARGIN - bottom - CARD_HEAD;
    let st = *st;
    card(ctx, "mslicer_ai_objects", pos, LEFT_WIDTH, max_h, &st, tr!("Objects"), |ui| {
        ui.add_space(6.0);
        if app.project.models.is_empty() {
            Frame::new().inner_margin(Margin::symmetric(12, 6)).show(ui, |ui| {
                note(ui, &st, tr!("No models loaded yet. Import one under Model › Import Model or drop a file here."));
            });
            ui.add_space(6.0);
            return;
        }
        let focus = focus_model(app);
        let mut delete = None;

        // Sammlungen mit ihren Modellen, danach die übrigen
        for c in 0..app.project.collections.len() {
            if c >= app.project.collections.len() {
                break;
            }
            let coll = &app.project.collections[c];
            let (cid, collapsed) = (coll.id, coll.collapsed);
            let members: Vec<usize> = (0..app.project.models.len()).filter(|&i| app.project.models[i].collection == Some(cid)).collect();
            collection_row(app, ui, &st, c, members.len());
            if !collapsed {
                for i in members {
                    model_entry(app, ui, &st, i, 26.0, focus, tab, &mut delete);
                }
            }
        }
        for i in 0..app.project.models.len() {
            if app.project.models.get(i).is_some_and(|m| m.collection.is_none()) {
                model_entry(app, ui, &st, i, 12.0, focus, tab, &mut delete);
            }
        }
        ui.add_space(6.0);

        // erst nach dem Zeichnen löschen, damit Indizes und Kennzahlen im Frame stimmen
        if let Some(id) = delete
            && let Some(index) = app.project.models.iter().position(|m| m.id == id)
        {
            let model = Box::new(app.project.models.remove(index));
            app.history.track(Action::ModelRemoved { index, model });
            app.state.selected.clear();
        }

        // Klick ins Leere hebt die Auswahl auf
        let rest = ui.available_rect_before_wrap();
        if rest.height() > 0.0 && ui.interact(rest, ui.id().with("deselect"), Sense::click()).clicked() {
            app.state.selected.clear();
        }
    });
}

fn collection_row(app: &mut App, ui: &mut Ui, st: &Style, c: usize, count: usize) {
    let coll = &mut app.project.collections[c];
    let (rect, resp) = ui.allocate_exact_size(vec2(LEFT_WIDTH, 26.0), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(rect, 0.0, st.head_bg.gamma_multiply(0.6));
    }
    let arrow = if coll.collapsed { egui_phosphor::regular::CARET_RIGHT } else { egui_phosphor::regular::CARET_DOWN };
    let p = ui.painter();
    p.text(rect.left_center() + vec2(12.0, 0.0), egui::Align2::LEFT_CENTER, format!("{arrow} {}", coll.name), egui::FontId::proportional(12.5), st.value);
    p.text(rect.right_center() - vec2(12.0, 0.0), egui::Align2::RIGHT_CENTER, count.to_string(), egui::FontId::proportional(12.0), st.weak);
    if resp.clicked() {
        coll.collapsed ^= true;
    }
    let id = coll.id;
    resp.context_menu(|ui| {
        ui.set_min_width(220.0);
        crate::interface::panels::models::collection_properties(app, ui, id);
    });
}

/// Modellzeile, darunter eingerückt sein Stützen-Objekt (Assistent), dann die Kennzahlen.
/// Stützen-Objekte mit Modell in der Szene werden nur dort gezeigt.
#[allow(clippy::too_many_arguments)]
fn model_entry(app: &mut App, ui: &mut Ui, st: &Style, i: usize, left: f32, focus: Option<usize>, tab: RibbonTab, delete: &mut Option<ModelId>) {
    if supports_owner(app, i).is_some() {
        return;
    }
    model_row(app, ui, st, i, left, None, delete);
    let children: Vec<usize> = (0..app.project.models.len()).filter(|&j| supports_owner(app, j) == Some(i)).collect();
    for j in children {
        let label = format!("{} · {}", tr!("Supports + Raft"), app.project.models[i].name);
        model_row(app, ui, st, j, left + 14.0, Some(label), delete);
    }
    if focus == Some(i) {
        details(app, ui, st, i, tab);
    }
}

/// Eine Zeile der Objekte-Karte; `label` ersetzt nur die Anzeige des Namens.
fn model_row(app: &mut App, ui: &mut Ui, st: &Style, i: usize, left: f32, label: Option<String>, delete: &mut Option<ModelId>) {
    let (id, selected) = {
        let m = &app.project.models[i];
        (m.id, app.state.selected.contains_model(m.id))
    };
    let (rect, resp) = ui.allocate_exact_size(vec2(LEFT_WIDTH, 28.0), Sense::click());
    let p = ui.painter();
    if selected {
        p.rect_filled(rect, 0.0, st.head_bg);
        p.vline(rect.left() + 1.0, rect.y_range(), Stroke::new(2.0_f32, crate::interface::theme::ACCENT));
    } else if resp.hovered() {
        p.rect_filled(rect, 0.0, st.head_bg.gamma_multiply(0.6));
    }

    let model = &mut app.project.models[i];
    let faces = format!("{} {}", separate_thousands(model.mesh.face_count()), tr!("triangles"));
    let right = p.text(rect.right_center() - vec2(12.0, 0.0), egui::Align2::RIGHT_CENTER, &faces, egui::FontId::proportional(11.5), st.weak);

    let name_rect = Rect::from_min_max(pos2(rect.left() + left, rect.top()), pos2(right.left() - 8.0, rect.bottom()));
    if matches!(model.ui.rename, RenameState::None) {
        let mut name = label.unwrap_or_else(|| model.name.clone());
        if model.hidden {
            name = format!("{EYE_SLASH} {name}");
        }
        let color = if model.hidden { st.weak } else { st.value };
        let galley = ui.painter().layout(name, egui::FontId::proportional(12.5), color, name_rect.width());
        let y = name_rect.center().y - galley.size().y / 2.0;
        ui.painter().with_clip_rect(name_rect).galley(pos2(name_rect.left(), y), galley, color);
    } else {
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(name_rect.shrink2(vec2(0.0, 3.0))));
        let text_edit = TextEdit::singleline(&mut model.name).desired_width(name_rect.width()).show(&mut child);
        if matches!(model.ui.rename, RenameState::Starting) {
            text_edit.response.request_focus();
            let mut state = text_edit.state;
            state.cursor.set_char_range(Some(CCursorRange::select_all(&text_edit.galley)));
            state.store(ui.ctx(), text_edit.response.id);
            model.ui.rename = RenameState::Editing;
        }
        let editing = being_edited(&text_edit.response);
        (!editing).then(|| model.ui.rename = RenameState::None);
        history_tracked_model((editing, &mut child, &mut app.history), (id, || ModelAction::Name(model.name.clone())));
    }

    if resp.clicked() {
        app.state.selected.model_clicked(id, ui.input(|x| x.modifiers.shift));
    }
    if resp.double_clicked() {
        app.project.models[i].ui.rename = RenameState::Starting;
    }
    resp.context_menu(|ui| model_menu(app, ui, i, delete));
}

/// Kennzahlen zum aktiven Reiter unter dem Modell (eingerückt wie im Entwurf).
fn details(app: &App, ui: &mut Ui, st: &Style, i: usize, tab: RibbonTab) {
    let m = &app.project.models[i];
    let size = m.bounds.size();
    let assist = assistant_model(app, i);
    let supports = match assist.and_then(|x| x.supports) {
        Some(n) => format!("{n} · {}", tr!("from the assistant")),
        None => m.supports.count().to_string(),
    };
    let rows: Vec<(&str, String)> = match tab {
        RibbonTab::Model => {
            let mut r = vec![(tr!("Dimensions"), format!("{} × {} × {} mm", de(size.x, 1), de(size.y, 1), de(size.z, 1)))];
            if let Some(v) = m.volume() {
                r.push((tr!("Volume"), format!("{} cm³", de(v.get::<Centimeter>(), 2))));
            }
            r
        }
        RibbonTab::Orient => {
            let rotation = match assist.and_then(|x| x.rotation_deg) {
                Some(r) => format!("{} · {}", deg3(r), tr!("from the assistant")),
                None => {
                    let r = m.mesh.rotation().map(|x| x.to_degrees());
                    deg3([r.x, r.y, r.z])
                }
            };
            vec![
                (tr!("Rotation"), rotation),
                (tr!("Height"), format!("{} mm", de(size.z, 1))),
            ]
        }
        RibbonTab::Supports => vec![
            (tr!("Supports"), supports),
            (tr!("Raft Height"), format!("{} mm", de(app.project.support_config.raft_height.raw(), 1))),
        ],
        RibbonTab::Slice => vec![(tr!("Supports"), supports), (tr!("Total Height"), format!("{} mm", de(m.bounds.max.z, 1)))],
        RibbonTab::Print => match sliced::summary(app) {
            Some(s) if !s.vector => vec![(tr!("Layers"), s.layers.to_string()), (tr!("Print Time"), s.print_time)],
            _ => vec![(tr!("Slice Result"), tr!("not sliced yet").to_owned())],
        },
        RibbonTab::Tools | RibbonTab::View => vec![(tr!("Supports"), supports)],
    };
    Frame::new().inner_margin(Margin { left: 26, right: 12, top: 2, bottom: 4 }).show(ui, |ui| {
        ui.set_width(LEFT_WIDTH - 38.0);
        ui.spacing_mut().item_spacing = vec2(8.0, 4.0);
        for (a, b) in rows {
            row(ui, st, a, &b, Tone::Normal);
        }
        if !m.warnings.is_empty() {
            row(ui, st, tr!("Mesh has warnings – see Model › Mesh"), "", Tone::Warn);
        }
    });
}

fn model_menu(app: &mut App, ui: &mut Ui, i: usize, delete: &mut Option<ModelId>) {
    ui.set_min_width(200.0);
    let id = app.project.models[i].id;
    if ui.button(tr!("Rename")).clicked() {
        app.project.models[i].ui.rename = RenameState::Starting;
        ui.close();
    }
    let hidden = app.project.models[i].hidden;
    if ui.button(if hidden { tr!("Show") } else { tr!("Hide") }).clicked() {
        app.history.track_model(id, ModelAction::Hidden(hidden));
        app.project.models[i].hidden ^= true;
        ui.close();
    }
    ui.horizontal(|ui| {
        ui.label(tr!("Color"));
        let model = &mut app.project.models[i];
        let editing = egui::Popup::is_id_open(ui.ctx(), ui.auto_id_with("popup"));
        let original = model.color;
        let mut color = model.color;
        ui.color_edit_button_rgb(color.as_slice_mut()).changed().then(|| model.color = color);
        history_tracked_model((editing, ui, &mut app.history), (id, || ModelAction::Color(original)));
        if ui.button(tr!("Random")).clicked() {
            app.history.track_model(id, ModelAction::Color(app.project.models[i].color));
            app.project.models[i].randomize_color();
        }
    });
    ui.horizontal(|ui| {
        ui.label(tr!("Exposure"));
        let model = &mut app.project.models[i];
        let mut value = model.exposure as f32 / 2.55;
        let editing = being_edited(&DragValue::new(&mut value).range(0.0..=100.0).max_decimals(0).suffix("%").ui(ui));
        history_tracked_model((editing, ui, &mut app.history), (id, || ModelAction::RelativeExposure(model.exposure)));
        editing.then(|| model.exposure = (value * 2.55).round() as u8);
    });
    ui.separator();
    if ui.button(tr!("Duplicate")).clicked() {
        app.state.selected.model_clicked(id, false);
        duplicate_selected(app);
        ui.close();
    }
    if ui.button(tr!("Collect")).clicked() {
        let collection = Collection::new_unnamed();
        app.history.track_model(id, ModelAction::Collection(app.project.models[i].collection));
        app.project.models[i].collection = Some(collection.id);
        app.history.track(Action::CollectionAdded { id: collection.id });
        app.project.collections.push(collection);
        ui.close();
    }
    if ui.button(tr!("Replace")).clicked() {
        let name = app.project.models[i].name.clone();
        app.tasks.add(FileDialog::pick_file((tr!("Mesh"), &["stl", "obj"]), move |_app, path, tasks| {
            tasks.push(Box::new(ReloadModel::new(id, name, path.to_path_buf())));
        }));
        ui.close();
    }
    if let Some(file) = app.project.models[i].file.clone()
        && ui.button(tr!("Reload")).clicked()
    {
        app.tasks.add(ReloadModel::new(id, app.project.models[i].name.clone(), file));
        ui.close();
    }
    ui.separator();
    if ui.button(RichText::new(tr!("Delete")).color(Color32::from_rgb(226, 76, 76))).clicked() {
        *delete = Some(id);
        ui.close();
    }
}

/// Tastenkürzel, die früher im Bereich „Modelle“ hingen (Löschen, Umbenennen, Sammeln …).
fn keybinds(app: &mut App, ctx: &Context) {
    // Texteingabe aktiv oder Stützen-Modus (dort löscht Entf die gewählten Stützen)
    if ctx.wants_keyboard_input() || app.state.tool == Tool::Support {
        return;
    }
    let kb = &app.config.keybinds;
    let selected: Vec<_> = app.state.selected.selected_models().collect();
    if selected.is_empty() {
        return;
    }
    if kb.consume(ctx, Keybind::Delete) {
        for id in &selected {
            if let Some(index) = app.project.models.iter().position(|x| x.id == *id) {
                let model = Box::new(app.project.models.remove(index));
                app.history.track(Action::ModelRemoved { index, model });
            }
        }
        app.state.selected.clear();
        return;
    }
    let kb = &app.config.keybinds;
    if kb.consume(ctx, Keybind::Duplicate) {
        duplicate_selected(app);
    }
    let kb = &app.config.keybinds;
    if selected.len() == 1
        && let Some(i) = app.project.models.iter().position(|m| m.id == selected[0])
    {
        if kb.consume(ctx, Keybind::Rename) {
            app.project.models[i].ui.rename = RenameState::Starting;
        }
        let kb = &app.config.keybinds;
        if kb.consume(ctx, Keybind::Split) {
            app.tasks.add(SplitBodies::new(&mut app.project.models[i]));
        }
    }
    let kb = &app.config.keybinds;
    if kb.consume(ctx, Keybind::Collect) {
        let collection = Collection::new_unnamed();
        for id in &selected {
            if let Some(model) = app.project.models.iter_mut().find(|x| x.id == *id) {
                app.history.track_model(*id, ModelAction::Collection(model.collection));
                model.collection = Some(collection.id);
            }
        }
        app.history.track(Action::CollectionAdded { id: collection.id });
        app.project.collections.push(collection);
    }
    let kb = &app.config.keybinds;
    if kb.consume(ctx, Keybind::Align) {
        let platform = app.project.slice_config.platform_size;
        for id in &selected {
            if let Some(model) = app.project.models.iter_mut().find(|x| x.id == *id) {
                app.history.track_model(*id, ModelAction::Position(model.mesh.position()));
                model.align_to_bed();
                model.update_oob(&platform);
            }
        }
    }
}

// ---------------------------------------------------------------- rechts: Ergebnis

fn result(app: &mut App, ctx: &Context, viewport: Rect, tab: RibbonTab, st: &Style, with_gizmo: bool, bottom: f32) {
    let gizmo = if with_gizmo { app.config.render.basis_size.max(0.0) } else { 0.0 };
    let top = MARGIN + if gizmo > 0.0 { gizmo + 20.0 } else { 0.0 };
    let pos = pos2(viewport.right() - MARGIN - RIGHT_WIDTH - 2.0, viewport.top() + top);
    let max_h = viewport.height() - top - bottom - CARD_HEAD;

    let key = match tab {
        RibbonTab::Model => Some("model"),
        RibbonTab::Orient => Some("orient"),
        RibbonTab::Supports => Some("supports"),
        _ => None,
    };
    let assist = key.and_then(|k| assistant_card(app, k)).filter(|_| app.config.ui.assistant);
    let title = match (&assist, tab) {
        (Some(c), _) if !c.title.is_empty() => c.title.clone(),
        (_, RibbonTab::Model) => tr!("Mesh").to_owned(),
        (_, RibbonTab::Orient) => tr!("Current Placement").to_owned(),
        (_, RibbonTab::Supports) => tr!("Hold").to_owned(),
        (_, RibbonTab::Slice) => tr!("Slice Result").to_owned(),
        (_, RibbonTab::Print) => tr!("Printers on the Network").to_owned(),
        (_, RibbonTab::Tools) => tr!("Exposure Test").to_owned(),
        (_, RibbonTab::View) => tr!("Display").to_owned(),
    };
    let st = *st;
    // fester Fuß: nächster Schritt im Ablauf, beim Slicen dazu die Aktionen zum Ergebnis
    let footer = (tab == RibbonTab::Slice || continue_to(tab).is_some()).then_some(|ui: &mut Ui, app: &mut App| {
        if tab == RibbonTab::Slice {
            slice_footer(app, ui);
        } else if let Some((label, next)) = continue_to(tab)
            && action(ui, label, !app.project.models.is_empty())
        {
            ribbon::set_active_tab(ui.ctx(), next);
        }
    });
    card_with_footer(ctx, "mslicer_ai_result", pos, RIGHT_WIDTH, max_h, &st, &title, app, |ui, app| {
        if let Some(c) = &assist {
            show_assistant_card(ui, &st, c);
        } else {
            match tab {
                RibbonTab::Model => mesh_result(app, ui, &st),
                RibbonTab::Orient => orient_result(app, ui, &st),
                RibbonTab::Supports => supports_result(app, ui, &st),
                RibbonTab::Slice => slice_result(app, ui, &st, !with_gizmo),
                RibbonTab::Print => print_result(app, ui, &st),
                RibbonTab::Tools => tools_result(app, ui, &st),
                RibbonTab::View => view_result(app, ui, &st),
            }
        }
    }, footer);
}

/// „Weiter zu …“ unter der Ergebnis-Karte von Modell, Ausrichten und Stützen.
fn continue_to(tab: RibbonTab) -> Option<(&'static str, RibbonTab)> {
    match tab {
        RibbonTab::Model => Some((tr!("Continue to “Orient”"), RibbonTab::Orient)),
        RibbonTab::Orient => Some((tr!("Continue to “Supports”"), RibbonTab::Supports)),
        RibbonTab::Supports => Some((tr!("Continue to “Slice”"), RibbonTab::Slice)),
        _ => None,
    }
}

fn no_model(ui: &mut Ui, st: &Style) {
    block(ui, st, tr!("No model"), "", Tone::Weak, |ui| note(ui, st, tr!("Import a model under Model › Import Model.")));
}

fn islands_text(app: &App) -> (&'static str, Tone) {
    match sliced::islands_state(app) {
        None => (tr!("checked after slicing"), Tone::Weak),
        Some(false) => (tr!("not checked yet"), Tone::Weak),
        Some(true) => (tr!("marked red in the layer preview"), Tone::Normal),
    }
}

fn mesh_result(app: &mut App, ui: &mut Ui, st: &Style) {
    let Some(i) = focus_model(app) else {
        if app.project.models.is_empty() {
            no_model(ui, st);
        } else {
            block(ui, st, tr!("Several models"), "", Tone::Weak, |ui| note(ui, st, tr!("Select one model to see its mesh check.")));
        }
        return;
    };
    let m = &app.project.models[i];
    use crate::core::project::model::MeshWarnings;
    let defective = m.warnings.contains(MeshWarnings::Defective);
    let oob = m.warnings.contains(MeshWarnings::OutOfBounds);
    let size = m.bounds.size();
    let longest = size.x.max(size.y).max(size.z);
    block(ui, st, tr!("Topology"), if defective { tr!("defective") } else { tr!("ok") }, if defective { Tone::Warn } else { Tone::Ok }, |ui| {
        row(ui, st, tr!("Triangles"), &separate_thousands(m.mesh.face_count()), Tone::Normal);
        let (state, tone) = if defective { (tr!("repair recommended"), Tone::Warn) } else { (tr!("no defects found"), Tone::Normal) };
        row(ui, st, tr!("Condition"), state, tone);
        row(ui, st, tr!("Outside the build volume"), if oob { tr!("yes") } else { tr!("no") }, if oob { Tone::Warn } else { Tone::Normal });
    });
    block(ui, st, tr!("Unit"), "", Tone::Weak, |ui| {
        row(ui, st, tr!("Assumed"), m.unit.name(), Tone::Normal);
        row(ui, st, tr!("Longest Edge"), &format!("{} mm", de(longest, 1)), Tone::Normal);
    });
}

fn orient_result(app: &mut App, ui: &mut Ui, st: &Style) {
    let Some(i) = focus_model(app) else {
        no_model(ui, st);
        return;
    };
    let m = &app.project.models[i];
    let (head, tag) = match assistant_model(app, i).and_then(|x| x.rotation_deg) {
        Some(r) => (deg3(r), tr!("from the assistant")),
        None => {
            let r = m.mesh.rotation().map(|x| x.to_degrees());
            (deg3([r.x, r.y, r.z]), tr!("current"))
        }
    };
    let (overhangs, angle) = app.config.render.overhangs;
    let (islands, tone) = islands_text(app);
    block(ui, st, &head, tag, Tone::Ok, |ui| {
        row(ui, st, tr!("Height"), &format!("{} mm", de(m.bounds.size().z, 1)), Tone::Normal);
        let text = if overhangs { format!("{} {}°", tr!("from"), de(angle, 0)) } else { tr!("off").to_owned() };
        row(ui, st, tr!("Color Overhangs"), &text, Tone::Normal);
        row(ui, st, tr!("Islands"), islands, tone);
    });
    if app.config.ui.assistant {
        Frame::new().inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| {
            note(ui, st, tr!("Position suggestions with supports, suction cups and peel area come from the assistant."));
        });
    }
}

fn supports_result(app: &mut App, ui: &mut Ui, st: &Style) {
    if app.project.models.is_empty() {
        no_model(ui, st);
        return;
    }
    let local: usize = app.project.models.iter().map(|m| m.supports.count()).sum();
    let count = match assistant_supports(app) {
        Some(n) if local == 0 => format!("{n} · {}", tr!("from the assistant")),
        Some(n) => format!("{local} + {n} · {}", tr!("from the assistant")),
        None => local.to_string(),
    };
    let cfg = &app.project.support_config;
    let (islands, tone) = islands_text(app);
    block(ui, st, tr!("Supports"), "", Tone::Weak, |ui| {
        row(ui, st, tr!("Count"), &count, Tone::Normal);
        let sel = &app.state.selected_supports;
        if sel.count() > 0 {
            row(ui, st, tr!("Selected"), &format!("{} ({} {})", sel.count(), sel.model_count(), tr!("models")), Tone::Normal);
        }
        row(ui, st, tr!("Tip Ø"), &format!("{} mm", de(cfg.preset.tip_radius.raw() * 2.0, 2)), Tone::Normal);
        row(ui, st, tr!("Spacing"), &format!("{} mm", de(cfg.auto_placement.face_support_spacing, 1)), Tone::Normal);
        row(ui, st, tr!("Raft"), &format!("{} mm", de(cfg.raft_height.raw(), 1)), Tone::Normal);
        row(ui, st, tr!("Lift off Plate"), &format!("{} mm", de(cfg.default_lift.raw(), 1)), Tone::Normal);
    });
    block(ui, st, tr!("Inspection"), "", Tone::Weak, |ui| row(ui, st, tr!("Islands"), islands, tone));
}

/// `compact` (Schichtansicht): oben nur Druckzeit, Harz, Schichten und Fehler, der Rest
/// (Dichte, Belichtung, Quelle, Kosten, Dauer) im einklappbaren Abschnitt „Details“.
fn slice_result(app: &mut App, ui: &mut Ui, st: &Style, compact: bool) {
    if compact {
        return slice_result_compact(app, ui, st);
    }
    let resin = resin::current(ui, app);
    let cfg = &app.project.slice_config;
    let exposure = format!(
        "{} s · {} {} s",
        de(cfg.exposure_config.exposure_time.raw(), 1),
        tr!("bottom"),
        de(cfg.first_exposure_config.exposure_time.raw(), 0)
    );
    match &resin {
        Some((_, r)) => {
            let (tag, tone) = if r.calibrated { (tr!("calibrated"), Tone::Ok) } else { (tr!("uncalibrated"), Tone::Warn) };
            block(ui, st, &r.name, tag, tone, |ui| {
                row(ui, st, tr!("Density"), &format!("{} g/ml", de(app.config.sliced.resin_density, 2)), Tone::Normal);
                row(ui, st, tr!("Exposure"), &exposure, Tone::Normal);
                row(ui, st, tr!("Source"), &r.source, if r.calibrated { Tone::Normal } else { Tone::Warn });
            });
        }
        None => block(ui, st, tr!("No resin selected"), tr!("uncalibrated"), Tone::Warn, |ui| {
            row(ui, st, tr!("Exposure"), &exposure, Tone::Normal);
            note(ui, st, tr!("Choose a resin under Slice › Resin."));
        }),
    }

    let summary = sliced::summary(app);
    let printer = slice_config::printer_name(app);
    block(ui, st, &printer, "", Tone::Weak, |ui| match &summary {
        Some(s) if !s.vector => {
            let volume = s.volume_ml;
            let sliced = &app.config.sliced;
            ui.scope(|ui| row(ui, st, tr!("Duration"), &duration_text(s), Tone::Normal)).response.on_hover_text(&s.speed);
            row(ui, st, tr!("Layers"), &s.layers.to_string(), Tone::Normal);
            row(ui, st, tr!("Print Time"), &s.print_time, Tone::Normal);
            row(ui, st, tr!("Resin Usage"), &format!("{} ml · {} g", de(volume, 1), de(volume * sliced.resin_density, 1)), Tone::Normal);
            row(ui, st, tr!("Cost"), &format!("{} {}", de(volume * sliced.resin_cost / 1000.0, 2), sliced.currency.symbol()), Tone::Normal);
            let (text, tone) = if s.defect_layers == 0 { (tr!("none").to_owned(), Tone::Normal) } else { (format!("{} {}", s.defect_layers, tr!("layers")), Tone::Warn) };
            row(ui, st, tr!("Slicing Errors"), &text, tone);
        }
        Some(s) => {
            row(ui, st, tr!("Duration"), &duration_text(s), Tone::Normal);
            row(ui, st, tr!("Vector result"), tr!("see layer preview"), Tone::Weak);
        }
        None => row(ui, st, tr!("Not sliced yet"), "⌘R", Tone::Weak),
    });
}

fn slice_result_compact(app: &mut App, ui: &mut Ui, st: &Style) {
    let resin = resin::current(ui, app);
    let summary = sliced::summary(app);
    let printer = slice_config::printer_name(app);
    let sliced = &app.config.sliced;
    let (resin_name, resin_tone) = match &resin {
        Some((_, r)) => (r.name.clone(), if r.calibrated { Tone::Normal } else { Tone::Warn }),
        None => (tr!("No resin selected").to_owned(), Tone::Warn),
    };
    block(ui, st, &printer, "", Tone::Weak, |ui| match &summary {
        Some(s) if !s.vector => {
            let volume = s.volume_ml;
            row(ui, st, tr!("Print Time"), &s.print_time, Tone::Normal);
            row(ui, st, tr!("Resin"), &resin_name, resin_tone);
            row(ui, st, tr!("Resin Usage"), &format!("{} ml · {} g", de(volume, 1), de(volume * sliced.resin_density, 1)), Tone::Normal);
            row(ui, st, tr!("Layers"), &s.layers.to_string(), Tone::Normal);
            let (text, tone) = if s.defect_layers == 0 { (tr!("none").to_owned(), Tone::Normal) } else { (format!("{} {}", s.defect_layers, tr!("layers")), Tone::Warn) };
            row(ui, st, tr!("Slicing Errors"), &text, tone);
        }
        Some(_) => {
            row(ui, st, tr!("Resin"), &resin_name, resin_tone);
            row(ui, st, tr!("Vector result"), tr!("see layer preview"), Tone::Weak);
        }
        None => row(ui, st, tr!("Not sliced yet"), "⌘R", Tone::Weak),
    });

    fold(ui, st, "mslicer_ai_result_details", tr!("Details"), |ui| {
        let cfg = &app.project.slice_config;
        let exposure = format!(
            "{} s · {} {} s",
            de(cfg.exposure_config.exposure_time.raw(), 1),
            tr!("bottom"),
            de(cfg.first_exposure_config.exposure_time.raw(), 0)
        );
        let (tag, tag_tone) = match &resin {
            Some((_, r)) if r.calibrated => (tr!("calibrated"), Tone::Ok),
            _ => (tr!("uncalibrated"), Tone::Warn),
        };
        block(ui, st, &resin_name, tag, tag_tone, |ui| {
            if resin.is_some() {
                row(ui, st, tr!("Density"), &format!("{} g/ml", de(sliced.resin_density, 2)), Tone::Normal);
            }
            row(ui, st, tr!("Exposure"), &exposure, Tone::Normal);
            match &resin {
                Some((_, r)) => row(ui, st, tr!("Source"), &r.source, if r.calibrated { Tone::Normal } else { Tone::Warn }),
                None => note(ui, st, tr!("Choose a resin under Slice › Resin.")),
            }
        });
        if let Some(s) = &summary {
            block(ui, st, tr!("Slice Result"), "", Tone::Weak, |ui| {
                ui.scope(|ui| row(ui, st, tr!("Duration"), &duration_text(s), Tone::Normal)).response.on_hover_text(&s.speed);
                if !s.vector {
                    let cost = s.volume_ml * sliced.resin_cost / 1000.0;
                    row(ui, st, tr!("Cost"), &format!("{} {}", de(cost, 2), sliced.currency.symbol()), Tone::Normal);
                }
            });
        }
    });
}

/// Einklappbarer Abschnitt der Ergebnis-Karte (Kopfzeile „▸ DETAILS“, anfangs zu).
fn fold(ui: &mut Ui, st: &Style, id: &str, title: &str, add: impl FnOnce(&mut Ui)) {
    let id = Id::new(id);
    let open = ui.ctx().data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    let (rect, resp) = ui.allocate_exact_size(vec2(RIGHT_WIDTH, 30.0), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(rect, 0.0, st.head_bg.gamma_multiply(0.6));
    }
    let arrow = if open { egui_phosphor::regular::CARET_DOWN } else { egui_phosphor::regular::CARET_RIGHT };
    let text = format!("{arrow}  {}", title.to_uppercase());
    ui.painter().text(rect.left_center() + vec2(12.0, 0.0), Align2::LEFT_CENTER, text, FontId::proportional(11.0), st.title);
    if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
        ui.ctx().data_mut(|d| d.insert_temp(id, !open));
    }
    hline(ui, st);
    if open {
        add(ui);
    }
}

/// „Gesliced in 32 ms“ bzw. „Geladen in …“ (ehemals Kopfzeile der Schichtansicht).
fn duration_text(s: &sliced::Summary) -> String {
    let what = if s.sliced { tr!("Sliced in") } else { tr!("Loaded in") };
    format!("{what} {}", s.duration)
}

/// Fuß der Slice-Ergebnis-Karte: kleine Aktionen zum Ergebnis, darunter „Weiter zu Drucken“.
fn slice_footer(app: &mut App, ui: &mut Ui) {
    let summary = sliced::summary(app);
    if let Some(s) = &summary {
        let mut unload = false;
        Frame::new().inner_margin(Margin { left: 12, right: 12, top: 10, bottom: 0 }).show(ui, |ui| {
            ui.set_width(RIGHT_WIDTH - 24.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 6.0);
                if !s.vector {
                    let text = RichText::new(format!("{CUBE_TRANSPARENT} {}", tr!("Reconstruct Mesh"))).size(12.0);
                    ui.menu_button(text, |ui| sliced::reconstruct_menu(app, ui));
                }
                let red = Color32::from_rgb(226, 76, 76);
                let text = RichText::new(format!("{TRASH_SIMPLE} {}", tr!("Unload Slice Result"))).size(12.0).color(red);
                unload = ui.add(Button::new(text).frame(false)).clicked();
            });
        });
        if unload {
            sliced::unload(app);
        }
    }
    if action(ui, tr!("Continue to “Print”"), summary.is_some()) {
        ribbon::set_active_tab(ui.ctx(), RibbonTab::Print);
    }
}

fn print_result(app: &mut App, ui: &mut Ui, st: &Style) {
    use ::remote_print::client::{PrintState, TransferState};
    if !app.remote_print.is_initialized() {
        block(ui, st, tr!("Remote print is off"), "", Tone::Weak, |ui| {
            note(ui, st, tr!("Switch it on in the ribbon under Printers on the Network. Only Chitu mainboard printers are supported."));
        });
        notification_block(app, ui, st);
        return;
    }
    let clients = app.remote_print.clients();
    let wanted: Option<String> = ui.ctx().data(|d| d.get_temp(Id::new(PRINT_TARGET)));
    let target = clients.iter().find(|c| Some(&c.mainboard) == wanted.as_ref()).or(clients.first());
    let mut remove = None;
    if clients.is_empty() {
        block(ui, st, tr!("No printer connected"), "", Tone::Weak, |ui| {
            note(ui, st, tr!("Search the network or add a printer by its IP address (Print › Printers on the Network)."));
        });
    }
    for client in &clients {
        let (tag, tone) = match (&client.print, &client.transfer) {
            (PrintState::Printing { .. }, _) => (tr!("printing"), Tone::Ok),
            (PrintState::Stopped { pause: true, .. }, _) => (tr!("paused"), Tone::Warn),
            (PrintState::Stopped { .. } | PrintState::Error { .. }, _) => (tr!("interrupted"), Tone::Warn),
            (PrintState::Complete { .. }, _) => (tr!("finished"), Tone::Ok),
            (_, TransferState::Transferring { .. } | TransferState::Checking { .. }) => (tr!("uploading"), Tone::Normal),
            (_, TransferState::Failed { .. }) => (tr!("upload failed"), Tone::Warn),
            _ => (tr!("ready"), Tone::Ok),
        };
        let uploaded = match &client.transfer {
            TransferState::Complete { file } => file.clone(),
            TransferState::Transferring { size, downloaded, .. } if *size > 0 => format!("{} %", downloaded * 100 / size),
            TransferState::Checking { .. } => tr!("verifying").to_owned(),
            TransferState::Failed { file } => format!("{} {file}", tr!("failed:")),
            _ => "–".to_owned(),
        };
        let print = match &client.print {
            PrintState::None => tr!("not started").to_owned(),
            PrintState::Printing { base } => format!("{} {} / {}", tr!("layer"), base.layer, base.total_layers),
            PrintState::Stopped { pause: true, .. } => tr!("paused").to_owned(),
            PrintState::Stopped { .. } | PrintState::Error { .. } => tr!("interrupted").to_owned(),
            PrintState::Complete { .. } => tr!("finished").to_owned(),
        };
        block(ui, st, &client.name, tag, tone, |ui| {
            row(ui, st, tr!("Mainboard"), &client.mainboard, Tone::Normal);
            row(ui, st, tr!("Uploaded"), &uploaded, Tone::Normal);
            row(ui, st, tr!("Print Job"), &print, Tone::Normal);
            ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                if ui.small_button(format!("{TRASH_SIMPLE} {}", tr!("Remove Printer"))).clicked() {
                    remove = Some(client.mainboard.clone());
                }
            });
        });
    }
    notification_block(app, ui, st);

    let uploaded = target.and_then(|t| match (&t.print, &t.transfer) {
        (PrintState::None, TransferState::Complete { file }) => Some((t.mainboard.clone(), file.clone())),
        _ => None,
    });
    let sliced_raster = sliced::summary(app).is_some_and(|s| !s.vector);
    if let Some((mb, file)) = uploaded {
        if action(ui, tr!("Start Print"), true)
            && let Err(e) = app.remote_print.print(&mb, &file)
        {
            tracing::warn!("Failed to start print: {e:?}");
        }
    } else {
        let can = sliced_raster && target.is_some_and(|t| t.can_transfer());
        let mb = target.map(|t| t.mainboard.clone());
        if action(ui, tr!("Upload Slice Result"), can)
            && let Some(mb) = mb
        {
            sliced::remote_send(app, mb);
        }
    }
    if let Some(mb) = remove
        && let Err(e) = app.remote_print.remove_printer(&mb)
    {
        tracing::warn!("Failed to remove printer: {e:?}");
    }
}

fn notification_block(app: &App, ui: &mut Ui, st: &Style) {
    let cfg = &app.config.remote_print;
    let on_off = |b: bool| if b { tr!("on") } else { tr!("off") };
    block(ui, st, tr!("Notification"), "", Tone::Weak, |ui| {
        row(ui, st, tr!("Notify on print completion"), on_off(cfg.alert_completion), Tone::Normal);
        row(ui, st, tr!("Webhook"), on_off(cfg.webhook.enabled), Tone::Normal);
    });
}

fn tools_result(app: &mut App, ui: &mut Ui, st: &Style) {
    let printer = slice_config::printer_name(app);
    block(ui, st, tr!("Purpose"), "", Tone::Weak, |ui| {
        row(ui, st, tr!("Determines"), tr!("exposure time"), Tone::Normal);
        row(ui, st, tr!("Uses"), &printer, Tone::Normal);
    });
    if action(ui, tr!("Create Test"), true) {
        ribbon::open_tool(app, crate::interface::tools::exposure_test::NAME, crate::interface::tools::exposure_test::interface);
    }
}

fn view_result(app: &mut App, ui: &mut Ui, st: &Style) {
    use crate::core::config::render::{Projection, RenderStyle};
    let r = &app.config.render;
    let projection = match r.projection {
        Projection::Perspective => tr!("Perspective"),
        Projection::Orthographic => tr!("Orthographic"),
    };
    let style = match r.style {
        RenderStyle::Rendered => tr!("Rendered"),
        RenderStyle::Normals => tr!("Normals"),
        RenderStyle::RandomTriangle => tr!("Triangles"),
    };
    let overhangs = if r.overhangs.0 { format!("{} {}°", tr!("from"), de(r.overhangs.1, 0)) } else { tr!("off").to_owned() };
    block(ui, st, tr!("View"), "", Tone::Weak, |ui| {
        row(ui, st, tr!("Projection"), projection, Tone::Normal);
        row(ui, st, tr!("Style"), style, Tone::Normal);
        row(ui, st, tr!("Color Overhangs"), &overhangs, Tone::Normal);
    });
    let theme = if app.config.ui.theme == Theme::Dark { tr!("Dark") } else { tr!("Light") };
    block(ui, st, tr!("Window"), "", Tone::Weak, |ui| {
        row(ui, st, tr!("Design"), theme, Tone::Normal);
        row(ui, st, tr!("Language"), app.config.ui.language.native_name(), Tone::Normal);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interface::theme::contrast;

    #[test]
    fn log_paths_shortened() {
        assert_eq!(short_paths("Geladen: /Users/a/Modelle/teil.stl."), "Geladen: teil.stl.");
        assert_eq!(short_paths("„C:\\Daten\\x.ctb“ gespeichert"), "„x.ctb“ gespeichert");
        assert_eq!(short_paths("~/out/a.goo"), "a.goo");
        assert_eq!(short_paths("10 mm/s bei 1/2 Höhe"), "10 mm/s bei 1/2 Höhe");
        assert_eq!(short_paths("siehe https://x.org/a/b"), "siehe https://x.org/a/b");
    }

    #[test]
    fn weak_text_contrast() {
        for theme in [Theme::Dark, Theme::Light] {
            let st = style(theme);
            for bg in [st.fill, st.head_bg, st.inset, st.active_bg] {
                let c = contrast(st.weak, bg);
                assert!(c >= 4.5, "{theme:?}: weak {c:.2} < 4.5 gegen {bg:?}");
            }
        }
    }
}
