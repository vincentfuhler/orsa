//! mslicer-ai: Karten über der 3D-Ansicht nach Entwurf (Main.dc.html).
//!
//! - links „Objekte“: Modelle mit Kennzahlen zum aktiven Reiter; Klick wählt, Doppelklick
//!   benennt um, Rechtsklick öffnet Farbe, Ausblenden, Ersetzen, Sammeln, Löschen …
//! - rechts das Ergebnis des aktiven Reiters (Netz, Lage, Halt, Slice-Ergebnis, Drucker,
//!   Belichtungstest, Darstellung). Hat der Assistent (mslicer-ai) eine Karte geliefert, steht
//!   sie hier statt der Werte, die die App selbst kennt.
//!
//! Nur Information und wenige Aktionen – Einstellungen stehen im Menüband.

use common::units::Centimeter;
use egui::{
    Align, Align2, Area, Button, Color32, Context, CornerRadius, CursorIcon, FontId,
    Frame, Id, Label, Layout, Margin, Order, Pos2, Rect, RichText, ScrollArea, Sense, Shape,
    Galley, Stroke, TextEdit, Theme, ThemePreference, Ui, Widget, pos2, text::{CCursorRange, LayoutJob}, vec2,
};
use std::sync::Arc;
use egui_phosphor::regular::{CUBE_TRANSPARENT, EYE_SLASH, TRASH_SIMPLE};

use crate::{
    core::{
        App,
        history::{Action, ModelAction},
        project::{Collection, RenameState, holes::ZoneFilter, model::ModelId},
        state::Tool,
    },
    interface::{
        components::{being_edited, history_tracked_model},
        glyphs,
        keybinds::Keybind,
        panels::{models::duplicate_selected, resin, slice_config, sliced},
        ribbon::{self, RibbonTab},
        scene_hints,
        signal::{Signal, signal_color},
    },
    system::live::{Card, CardBlock, LiveModelInfo, LiveRole},
    task::{FileDialog, ReloadModel, SplitBodies},
};

mod holes;

const LEFT_WIDTH: f32 = 260.0;
const RIGHT_WIDTH: f32 = 290.0;
pub(crate) const MARGIN: f32 = 16.0;
/// Abstand zwischen den Karten
const GAP: f32 = 12.0;
/// Kopfzeile einer Karte samt Rahmen (zu `max_height` der Scroll-Fläche hinzu)
const CARD_HEAD: f32 = 40.0;
/// Schichtansicht: Leiste mit Schichtzähler und Druckzeit am unteren Rand freilassen
pub(crate) const SLICED_BAR: f32 = 34.0;
/// Platz rechts für die Ergebnis-Karte samt Abständen (Fenster „Schicht-Details“ steht links daneben)
pub(crate) const RIGHT_CARD_SPACE: f32 = MARGIN + RIGHT_WIDTH + 2.0 + GAP;
/// Zeilen je Protokolleintrag (Live-Protokoll in der Chat-Leiste, danach „…“)
const LOG_ROWS: usize = 2;
/// Gelb des Assistenten (Stern, Kante von Vorschlägen)
pub(crate) const ASSIST_YELLOW: Color32 = Color32::from_rgb(0xe7, 0xaf, 0x00);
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
    /// Rot (kritisch) – dieselbe Farbe wie der rote Ampelpunkt
    bad: Color32,
    ok: Color32,
    active_bg: Color32,
    dark: bool,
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
            bad: signal_color(true, Signal::Red),
            ok: Color32::from_rgb(108, 186, 72),
            active_bg: Color32::from_rgb(47, 56, 67),
            dark: true,
        },
        Theme::Light => Style {
            fill: Color32::from_rgb(250, 251, 253),
            line: Color32::from_rgb(205, 210, 218),
            head_bg: Color32::from_rgb(225, 234, 247),
            title: Color32::from_rgb(60, 66, 76),
            label: Color32::from_rgb(80, 88, 100),
            value: Color32::from_rgb(15, 18, 24),
            weak: Color32::from_rgb(92, 100, 112), // wie theme LIGHT.text_weak: ≥ 4,5 : 1 gegen fill/head_bg
            warn: super::theme::warn_text(Theme::Light),
            bad: signal_color(false, Signal::Red),
            ok: Color32::from_rgb(46, 125, 50),
            active_bg: Color32::from_rgb(236, 241, 248),
            dark: false,
        },
    }
}

/// Fläche und Linie der Karten – für Elemente im Kartenstil (z. B. Chat-Eingabe, Verbinden-Karte).
pub(crate) fn card_colors(dark: bool) -> (Color32, Color32) {
    let st = style(if dark { Theme::Dark } else { Theme::Light });
    (st.fill, st.line)
}

#[derive(Clone, Copy, PartialEq)]
enum Tone {
    Normal,
    Weak,
    Warn,
    /// Rot: kritisch (Risikostufe Rot)
    Bad,
    Ok,
}

impl Tone {
    fn color(self, st: &Style) -> Color32 {
        match self {
            Tone::Normal => st.value,
            Tone::Weak => st.weak,
            Tone::Warn => st.warn,
            Tone::Bad => st.bad,
            Tone::Ok => st.ok,
        }
    }

    /// Ton einer Risikostufe der Engine (Rot/Gelb/Grün).
    fn of_level(level: supportgen::risk::Level) -> Self {
        match level {
            supportgen::risk::Level::Red => Tone::Bad,
            supportgen::risk::Level::Yellow => Tone::Warn,
            supportgen::risk::Level::Green => Tone::Ok,
        }
    }
}

/// Zahl mit `decimals` Nachkommastellen nach Oberflächensprache („0,40“ bzw. „0.40“).
fn de(x: f32, decimals: usize) -> String {
    crate::i18n::fixed(x as f64, decimals)
}

/// Drehung „138,5° / −33,0° / −76,0°“ (eine Nachkommastelle wie im Menüband, Dezimalzeichen
/// nach Oberflächensprache, echtes Minuszeichen, keine „−0,0°“).
pub(crate) fn deg3(r: [f32; 3]) -> String {
    r.map(|x| {
        let x = (x * 10.0).round() / 10.0 + 0.0;
        format!("{}°", de(x, 1)).replace('-', "−")
    })
    .join(" / ")
}

/// Pro Frame aus der Szene: Tastenkürzel für Modelle und die Karten. `viewport` ist die Szene
/// (ohne Chat-Leiste). `gizmo` ist nur in der 3D-Ansicht gesetzt; ohne ist es die Schichtansicht
/// (Leiste am unteren Rand, Schichtregler rechts): dort keine Objekte-Karte und Ergebnis kompakt.
pub fn ui(app: &mut App, ctx: &Context, viewport: Rect, gizmo: bool) {
    keybinds(app, ctx);
    crate::interface::popup::set_viewport_rect(ctx, viewport);
    let tab = ribbon::active_tab(ctx);
    let st = style(app.state.theme());
    let layers = !gizmo;
    let bottom = MARGIN + if layers { SLICED_BAR } else { 0.0 };
    // schmale Szene (breite Chat-Leiste): die Objekte-Karte weicht der Ergebnis-Karte
    let room = viewport.width() >= LEFT_WIDTH + RIGHT_WIDTH + 2.0 + 2.0 * MARGIN + GAP;
    if app.config.ui.objects_card && !layers && (room || !app.config.ui.result_card) {
        objects(app, ctx, viewport, tab, &st, bottom);
    }
    if app.config.ui.result_card {
        result(app, ctx, viewport, tab, &st, gizmo, bottom);
    }
    crate::interface::update_prompt::ui(app, ctx, viewport);
}

/// mslicer-ai: Teil der 3D-Ansicht, den weder Objekte- noch Ergebnis-Karte verdecken (für
/// „Alles anzeigen“). Die Karten gelten über die ganze Höhe als belegt; bleibt zu wenig Platz,
/// zählt die ganze Ansicht.
pub(crate) fn free_area(app: &App, viewport: Rect) -> Rect {
    free_area_for(&app.config.ui, viewport)
}

/// [`free_area`] nach den Karten-Schaltern in `ui`.
pub(crate) fn free_area_for(ui: &crate::core::config::ui::UiConfig, viewport: Rect) -> Rect {
    let room = viewport.width() >= LEFT_WIDTH + RIGHT_WIDTH + 2.0 + 2.0 * MARGIN + GAP;
    let mut free = viewport;
    if ui.objects_card && (room || !ui.result_card) {
        free.min.x = viewport.left() + MARGIN + LEFT_WIDTH + 2.0;
    }
    if ui.result_card {
        free.max.x = viewport.right() - MARGIN - RIGHT_WIDTH - 2.0;
    }
    if free.width() < viewport.width() * 0.3 || free.width() < 120.0 {
        return viewport;
    }
    free
}

// ---------------------------------------------------------------- Bausteine für die Chat-Leiste

/// Name des Reiters wie im Menüband.
pub(crate) fn tab_name(tab: RibbonTab) -> &'static str {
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

/// Vierzackiger Stern des Assistenten (aus konvexen Vierecken, egui füllt nur konvex).
pub(crate) fn star(ui: &Ui, center: Pos2, r: f32, color: Color32) {
    let k = r * 0.22;
    for (dx, dy) in [(0.0, -1.0), (1.0, 0.0), (0.0, 1.0), (-1.0, 0.0)] {
        let tip = center + vec2(dx, dy) * r;
        // die beiden Innenpunkte neben der Spitze
        let a = center + vec2(dx - dy, dy + dx) * k;
        let b = center + vec2(dx + dy, dy - dx) * k;
        ui.painter().add(Shape::convex_polygon(vec![center, a, tip, b], color, Stroke::NONE));
    }
}

/// Protokolleintrag: Dateipfade auf den Dateinamen gekürzt, höchstens [`LOG_ROWS`] Zeilen
/// (dann „…“); der volle Text steht im Tooltip.
pub(crate) fn log_text(ui: &mut Ui, color: Color32, text: &str) {
    let short = short_paths(text);
    let mut job = LayoutJob::simple(short.to_string(), FontId::proportional(12.0), color, ui.available_width());
    job.wrap.max_rows = LOG_ROWS;
    job.wrap.overflow_character = Some('…');
    let (pos, galley, response) = Label::new(job).wrap().selectable(false).layout_in_ui(ui);
    let cut = galley.elided || short != text;
    ui.painter().galley(pos, galley, color);
    if cut {
        response.on_hover_text(text);
    }
}

/// Ersetzt Dateipfade („/Users/…/teil.stl“, „C:\…\teil.stl“, „~/…“) durch den Dateinamen.
pub(crate) fn short_paths(text: &str) -> std::borrow::Cow<'_, str> {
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

/// Kürzt `text` in der Mitte mit „…“, bis er (gemessen mit der Schrift `font`) in `max_width`
/// passt; Anfang und Ende samt Dateiendung bleiben („AxxSolder_SDC02…ausrichtung.stl“).
pub(crate) fn elide_middle(ui: &Ui, text: &str, font: &FontId, max_width: f32) -> String {
    let painter = ui.painter();
    elide_middle_with(text, max_width, |s| {
        painter.layout_no_wrap(s.to_owned(), font.clone(), Color32::WHITE).size().x
    })
}

/// [`elide_middle`] mit beliebiger Breitenmessung (testbar ohne Schriften).
fn elide_middle_with(text: &str, max_width: f32, measure: impl Fn(&str) -> f32) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.is_empty() || measure(text) <= max_width {
        return text.to_owned();
    }
    // Dateiendung („.stl“) möglichst ganz behalten
    let ext = text
        .rfind('.')
        .map(|p| text[p..].chars().count())
        .filter(|&n| n <= 8 && n < chars.len())
        .unwrap_or(0);
    let build = |n: usize| {
        let tail = (n / 2).max(ext.min(n));
        let mut out: String = chars[..n - tail].iter().collect();
        out.push('…');
        out.extend(&chars[chars.len() - tail..]);
        out
    };
    // größte Zeichenzahl, die passt (n = 0 ergibt nur „…“)
    let (mut lo, mut hi) = (0, chars.len() - 1);
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        if measure(&build(mid)) <= max_width {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    build(lo)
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
            // ORSA (M): nie breiter zeichnen als die Karte – ein zu breiter Inhalt (z. B. eine
            // lange Zeile der Loch-Vorschau) schob sie sonst über den Chat
            let clip = Rect::from_min_size(pos - vec2(1.0, 1.0), vec2(width + 4.0, f32::INFINITY));
            ui.set_clip_rect(ui.clip_rect().intersect(clip));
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
    let (head, tag) = (&*glyphs::shown(head), &*glyphs::shown(tag));
    block_body(ui, st, active, |ui| {
        ui.horizontal(|ui| {
            // ORSA: der Kopf bricht nur in der Breite neben der Markierung um – die Markierung
            // („unkalibriert“) bleibt bei langen Harznamen ganz lesbar
            let tag_width = if tag.is_empty() {
                0.0
            } else {
                let galley = ui.painter().layout_no_wrap(tag.to_owned(), FontId::proportional(11.0), Color32::PLACEHOLDER);
                galley.size().x + ui.spacing().item_spacing.x
            };
            let head_width = (ui.available_width() - tag_width).max(0.0);
            ui.allocate_ui_with_layout(vec2(head_width, 0.0), Layout::top_down(Align::LEFT), |ui| {
                ui.set_max_width(head_width);
                ui.add(Label::new(RichText::new(head).size(12.0).strong().color(st.value)).wrap());
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                (!tag.is_empty()).then(|| ui.add(Label::new(RichText::new(tag).size(11.0).color(tag_tone.color(st))).extend()));
            });
        });
        add(ui);
    });
}

/// Rahmen eines Blocks ohne Kopf (Ränder, Zeilenabstand, Trennlinie) – auch für den Inhalt
/// eines aufgeklappten Abschnitts ([`fold`]).
fn block_body(ui: &mut Ui, st: &Style, active: bool, add: impl FnOnce(&mut Ui)) {
    let fill = if active { st.active_bg } else { Color32::TRANSPARENT };
    Frame::new().fill(fill).inner_margin(Margin { left: 12, right: 12, top: 10, bottom: 10 }).show(ui, |ui| {
        ui.set_width(RIGHT_WIDTH - 24.0);
        ui.spacing_mut().item_spacing = vec2(12.0, 5.0);
        add(ui);
    });
    hline(ui, st);
}

/// Zeile „Bezeichnung … Wert“ (Wert rechtsbündig). Der Wert hat höchstens [`VALUE_ROWS`] Zeilen:
/// bei Platzmangel bricht zuerst die Bezeichnung um, ein zu langer Wert wird mit „…“ gekürzt
/// (voller Text im Tooltip). Nie zeichenweise umbrochen.
fn row(ui: &mut Ui, st: &Style, a: &str, b: &str, tone: Tone) {
    row_signal(ui, st, None, a, b, tone);
}

/// Breite des Ampelpunkts vor einer Risiko-Zeile (Punkt + Luft) und sein Radius.
const DOT_WIDTH: f32 = 13.0;
const DOT_RADIUS: f32 = 4.0;

/// Wie [`row`], mit `signal` davor ein Ampelpunkt (wie die Statuszeichen im Chat) – Rot und
/// Gelb unterscheiden sich so nicht nur über die Schriftfarbe.
fn row_signal(ui: &mut Ui, st: &Style, signal: Option<Signal>, a: &str, b: &str, tone: Tone) {
    if b.is_empty() && signal.is_none() {
        ui.add(Label::new(RichText::new(&*glyphs::shown(a)).size(12.0).color(tone.color(st))).wrap());
        return;
    }
    let indent = if signal.is_some() { DOT_WIDTH } else { 0.0 };
    let total = ui.available_width();
    let label_color = if b.is_empty() { tone.color(st) } else { st.label };
    let (label, value, stacked) = row_layout(ui, a, b, label_color, tone.color(st), total - indent);
    // untereinander: Wert unter der Bezeichnung (weiter rechtsbündig)
    let value_top = if stacked { label.size().y } else { 0.0 };
    let height = if stacked { value_top + value.size().y } else { label.size().y.max(value.size().y) };
    let (rect, response) = ui.allocate_exact_size(vec2(total, height), Sense::hover());
    let painter = ui.painter();
    if let Some(signal) = signal {
        let line = ui.fonts_mut(|f| f.row_height(&FontId::proportional(12.0)));
        let center = pos2(rect.left() + DOT_RADIUS + 0.5, rect.top() + 0.5 * line.min(height));
        painter.circle_filled(center, DOT_RADIUS, signal_color(st.dark, signal));
    }
    painter.galley(rect.left_top() + vec2(indent, 0.0) - label.rect.min.to_vec2(), label.clone(), label_color);
    // rechtsbündig: rechte Kante des Werts an der rechten Kante der Zeile
    painter.galley(pos2(rect.right() - value.rect.max.x, rect.top() + value_top - value.rect.min.y), value.clone(), tone.color(st));
    if value.elided {
        response.on_hover_text(b);
    }
}

/// Höchstzahl Zeilen eines Werts in [`row`].
const VALUE_ROWS: usize = 2;
/// Anteil der Zeilenbreite, den ein langer Wert mindestens bekommt (der Rest bleibt der Bezeichnung).
const VALUE_SHARE: f32 = 0.6;
/// Abstand zwischen Bezeichnung und Wert
const ROW_GAP: f32 = 12.0;

/// Breiten (Bezeichnung, Wert) einer Zeile bei `total` Platz und den natürlichen (einzeiligen)
/// Breiten `label` und `value`: Der Wert behält seine volle Breite, solange er höchstens
/// [`VALUE_SHARE`] braucht oder neben die Bezeichnung passt – sonst bricht die Bezeichnung um.
/// Ist er breiter, bekommt er [`VALUE_SHARE`] bzw. alles, was die Bezeichnung frei lässt.
fn row_widths(total: f32, label: f32, value: f32) -> (f32, f32) {
    let room = (total - ROW_GAP - label).max(total * VALUE_SHARE);
    let value = value.min(room).max(1.0);
    ((total - ROW_GAP - value).max(1.0), value)
}

/// Gesetzte Bezeichnung und Wert einer Zeile (Wert rechtsbündig, höchstens [`VALUE_ROWS`] Zeilen).
/// Die Bezeichnung bricht nur zwischen Wörtern um: Passt ihr längstes Wort nicht in die Spalte
/// neben dem Wert, steht der Wert darunter (dritter Wert `true`), beide über die volle Breite.
fn row_layout(ui: &Ui, a: &str, b: &str, a_color: Color32, b_color: Color32, total: f32) -> (Arc<Galley>, Arc<Galley>, bool) {
    // Texte der Engine bzw. des Assistenten: „→“ u. Ä. in einer Form, die die Schrift kann
    let (a, b) = (&*glyphs::shown(a), &*glyphs::shown(b));
    let painter = ui.painter();
    let font = FontId::proportional(12.0);
    let natural = |text: &str| painter.layout_no_wrap(text.to_owned(), font.clone(), Color32::WHITE).size().x;
    let (mut label_w, mut value_w) = row_widths(total, natural(a), natural(b));
    let longest_word = a.split_whitespace().map(natural).fold(0.0, f32::max);
    // +1: Rundung der gemessenen Breite darf keinen Umbruch auslösen
    let stacked = !b.is_empty() && longest_word + 1.0 > label_w;
    if stacked {
        (label_w, value_w) = (total, natural(b).min(total));
    }
    let label = painter.layout(a.to_owned(), font.clone(), a_color, label_w);
    let mut job = LayoutJob::simple(b.to_owned(), font, b_color, value_w + 1.0);
    job.wrap.max_rows = VALUE_ROWS;
    job.wrap.overflow_character = Some('…');
    job.halign = Align::RIGHT;
    (label, painter.layout_job(job), stacked)
}

fn note(ui: &mut Ui, st: &Style, text: &str) {
    ui.add(Label::new(RichText::new(&*glyphs::shown(text)).size(11.5).color(st.weak)).wrap());
}

/// Blaue Aktion über die ganze Kartenbreite (wie „Weiter zu Drucken“ im Entwurf);
/// deaktiviert grau mit gedimmter Schrift.
fn action(ui: &mut Ui, label: &str, enabled: bool) -> egui::Response {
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
        ui.add_enabled(enabled, button)
    })
    .inner
}

fn assistant_card(app: &App, tab: &str) -> Option<Card> {
    // Halt-Karte des Assistenten nur, solange Stützen von ihm stammen – nach eigenem
    // Neu-Generieren gilt die ORSA-Karte zum aktuellen Stand (T12)
    if tab == "supports" && !app.project.models.iter().any(|m| m.supports.from_assistant()) {
        return None;
    }
    app.live.as_ref()?.card(tab, app).cloned()
}

/// Karte des Assistenten; `after` läuft nach jedem Block (z. B. „Lage vorschlagen“ unter den
/// Risiken). Zugeklappte Blöcke erscheinen als einklappbarer Abschnitt ([`fold`]).
/// `zones`: Zonen der Risikokarte von ORSA zum selben Stand (Text, Stufe, Id) – Risiko-Zeilen mit
/// demselben Text bekommen „Zeigen“; ein Klick landet in `clicked`.
#[allow(clippy::too_many_arguments)]
fn show_assistant_card(
    ui: &mut Ui,
    st: &Style,
    card: &Card,
    zones: &[(String, supportgen::risk::Level, u32, Option<ZoneFilter>)],
    hole_ok: bool,
    clicked: &mut Option<u32>,
    suggest: &mut Option<ZoneFilter>,
    mut after: impl FnMut(&mut Ui, &CardBlock),
) {
    for b in &card.blocks {
        let rows = |ui: &mut Ui| {
            for r in &b.rows {
                let a = r.first().map(String::as_str).unwrap_or("");
                let v = r.get(1).map(String::as_str).unwrap_or("");
                let (tone, signal) = row_tone(r);
                let zone = signal.and_then(|_| zones.iter().find(|(t, ..)| t == a));
                match zone {
                    Some((_, level, id, filter)) => {
                        if risk_row(ui, st, *level, a, v) {
                            *clicked = Some(*id);
                        }
                        // ORSA: Harzfalle, Saugnapf, Hohlraum – Abhilfe einen Klick entfernt (L4)
                        if let Some(f) = filter
                            && holes::suggest_button(ui, st, f, hole_ok)
                        {
                            *suggest = Some(f.clone());
                        }
                    }
                    None => row_signal(ui, st, signal, a, v, tone),
                }
            }
        };
        if collapsed(b) {
            fold(ui, st, &format!("mslicer_ai_card_fold_{}", b.head), &b.head, |ui| block_body(ui, st, false, rows));
        } else {
            block_filled(ui, st, &b.head, &b.tag, tag_tone(&b.tag), b.active, rows);
        }
        after(ui, b);
    }
    Frame::new().inner_margin(Margin::symmetric(12, 8)).show(ui, |ui| note(ui, st, tr!("Provided by the ORSA assistant.")));
}

/// Ton und Ampelpunkt einer Zeile der Assistenten-Karte (`[Bezeichnung, Wert, Ton, "dot"]`,
/// mslicer-mcp `cards.rs`): Ton `"bad"` Rot, `"warn"` Gelb, sonst normal; der Punkt nur bei
/// Risiko-Zeilen (viertes Element `"dot"`) mit bekanntem Ton (`"ok"` Grün).
fn row_tone(r: &[String]) -> (Tone, Option<Signal>) {
    let (tone, signal) = match r.get(2).map(String::as_str) {
        Some("bad") => (Tone::Bad, Some(Signal::Red)),
        Some("warn") => (Tone::Warn, Some(Signal::Yellow)),
        Some("ok") => (Tone::Normal, Some(Signal::Green)),
        _ => (Tone::Normal, None),
    };
    (tone, signal.filter(|_| r.get(3).is_some_and(|d| d == "dot")))
}

/// Block der Assistenten-Karte zugeklappt zeigen? Im Block-JSON `"collapsed": true` (der MCP
/// setzt es für „Details“). Solange `CardBlock` (system/live.rs) das Feld nicht kennt, gilt der
/// Kopf „Details“ als zugeklappt – dieselbe Konvention wie in der Halt-Karte von ORSA.
fn collapsed(b: &CardBlock) -> bool {
    b.collapsed || b.head == "Details"
}

/// Farbe eines Tags; Risiko-Tags der Engine: „<Stufe> · unkalibriert“ – die Stufe bestimmt sie.
/// Der MCP-Server schreibt in der Oberflächensprache (`ui_language`): deutsche und englische
/// Wörter gelten gleich (ältere Server schreiben immer deutsch).
fn tag_tone(tag: &str) -> Tone {
    match tag.split(" · ").next().unwrap_or("").trim() {
        "Kritisch" | "Critical" => Tone::Bad,
        "offen" | "unkalibriert" | "Prüfen" | "open" | "uncalibrated" | "Check" => Tone::Warn,
        "bestanden" | "geschlossen" | "Keine Risiken erkannt" | "passed" | "closed" | "No risks found" => Tone::Ok,
        _ => Tone::Weak,
    }
}

/// Zeigt ein Block des Assistenten den Hinweis „Große flache Unterseite“ (Text der Engine, in
/// jeder Sprache)?
fn block_has_flat_underside(b: &CardBlock) -> bool {
    b.rows.iter().any(|r| r.first().is_some_and(|a| supportgen::risk::is_flat_underside_text(a)))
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
    // ORSA: höchstens etwa die halbe Ansicht hoch, darüber scrollt die Liste (viele Teile
    // würden sonst die Szene verdecken)
    let max_h = (viewport.height() - MARGIN - bottom - CARD_HEAD).min((viewport.height() * 0.5).max(220.0));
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

        // ORSA: in der Reihenfolge der Modelle – eine Sammlung steht dort, wo ihr erstes Modell
        // steht (neue Modelle und Gruppen also immer unten); leere Sammlungen am Ende
        for entry in object_order(&app.project.models.iter().map(|m| m.collection).collect::<Vec<_>>(), &app.project.collections.iter().map(|c| c.id).collect::<Vec<_>>()) {
            match entry {
                ObjectEntry::Model(i) => {
                    if app.project.models.get(i).is_some() {
                        model_entry(app, ui, &st, i, 12.0, focus, tab, &mut delete);
                    }
                }
                ObjectEntry::Collection(c, members) => {
                    if c >= app.project.collections.len() || members.iter().any(|&i| i >= app.project.models.len()) {
                        continue;
                    }
                    let ids: Vec<ModelId> = members.iter().map(|&i| app.project.models[i].id).collect();
                    let collapsed = app.project.collections[c].collapsed;
                    collection_row(app, ui, &st, c, &ids);
                    if !collapsed {
                        for i in members {
                            model_entry(app, ui, &st, i, 26.0, focus, tab, &mut delete);
                        }
                    }
                }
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

/// Kopfzeile einer Sammlung: Pfeil klappt auf/zu, Klick auf den Namen wählt alle Teile
/// (⇧: zur Auswahl dazu).
/// ORSA: Eintrag der Objekte-Karte.
#[derive(Debug, PartialEq)]
enum ObjectEntry {
    Model(usize),
    /// Sammlung (Index) mit den Indizes ihrer Modelle
    Collection(usize, Vec<usize>),
}

/// ORSA: Reihenfolge der Objekte-Karte aus der Sammlung jedes Modells (`models`) und den
/// Sammlungen: Modelle in Projektreihenfolge, eine Sammlung beim ersten ihrer Modelle (mit allen
/// Mitgliedern), leere Sammlungen am Ende. Modelle mit unbekannter Sammlung stehen für sich.
fn object_order(models: &[Option<crate::core::project::CollectionId>], collections: &[crate::core::project::CollectionId]) -> Vec<ObjectEntry> {
    let mut out = Vec::new();
    let mut shown = vec![false; collections.len()];
    for (i, coll) in models.iter().enumerate() {
        match coll.and_then(|id| collections.iter().position(|c| *c == id)) {
            Some(c) if shown[c] => {}
            Some(c) => {
                shown[c] = true;
                let members = (0..models.len()).filter(|&j| models[j] == Some(collections[c])).collect();
                out.push(ObjectEntry::Collection(c, members));
            }
            None => out.push(ObjectEntry::Model(i)),
        }
    }
    (0..collections.len()).filter(|&c| !shown[c]).for_each(|c| out.push(ObjectEntry::Collection(c, Vec::new())));
    out
}

fn collection_row(app: &mut App, ui: &mut Ui, st: &Style, c: usize, members: &[ModelId]) {
    let count = members.len();
    let all_selected = count > 0 && members.iter().all(|id| app.state.selected.contains_model(*id));
    let coll = &mut app.project.collections[c];
    let (rect, resp) = ui.allocate_exact_size(vec2(LEFT_WIDTH, 26.0), Sense::click());
    let caret = Rect::from_min_max(rect.min, pos2(rect.left() + 28.0, rect.bottom()));
    let caret_resp = ui.interact(caret, resp.id.with("caret"), Sense::click());
    let label = format!("{} ({count})", coll.name);
    let toggle_name = if coll.collapsed { tr!("Expand group") } else { tr!("Collapse group") };
    caret_resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, format!("{toggle_name}: {label}")));
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &label));
    if all_selected {
        ui.painter().rect_filled(rect, 0.0, st.head_bg);
        ui.painter().vline(rect.left() + 1.0, rect.y_range(), Stroke::new(2.0_f32, crate::interface::theme::ACCENT));
    } else if resp.hovered() || caret_resp.hovered() {
        ui.painter().rect_filled(rect, 0.0, st.head_bg.gamma_multiply(0.6));
    }
    let arrow = if coll.collapsed { egui_phosphor::regular::CARET_RIGHT } else { egui_phosphor::regular::CARET_DOWN };
    let p = ui.painter();
    p.text(rect.left_center() + vec2(12.0, 0.0), egui::Align2::LEFT_CENTER, format!("{arrow} {}", coll.name), egui::FontId::proportional(12.5), st.value);
    p.text(rect.right_center() - vec2(12.0, 0.0), egui::Align2::RIGHT_CENTER, crate::i18n::thousands(count), egui::FontId::proportional(12.0), st.weak);
    if caret_resp.on_hover_text(toggle_name).clicked() {
        coll.collapsed ^= true;
    } else if resp.clicked() {
        let shift = ui.input(|x| x.modifiers.shift);
        if !shift {
            app.state.selected.clear();
        }
        members.iter().for_each(|id| app.state.selected.select_model(*id));
    }
    let resp = resp.on_hover_text(tr!("Click selects all parts · arrow expands or collapses"));
    let id = app.project.collections[c].id;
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
        // ORSA: gebohrte Löcher aufklappbar (Bedienkonzept L4: nur wenn welche da sind)
        Frame::new().inner_margin(Margin { left: 26, right: 12, top: 0, bottom: 4 }).show(ui, |ui| {
            ui.set_width(LEFT_WIDTH - 38.0);
            ui.spacing_mut().item_spacing = vec2(8.0, 4.0);
            holes::objects_rows(app, ui, st, i);
        });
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

    let mut tooltip = None;
    let model = &mut app.project.models[i];
    let faces = crate::i18n::count(model.mesh.face_count(), tr!("triangle"), tr!("triangles"));
    let mut right = p.text(rect.right_center() - vec2(12.0, 0.0), egui::Align2::RIGHT_CENTER, &faces, egui::FontId::proportional(11.5), st.weak);
    // ORSA (L6): gebohrtes Modell entspricht nicht mehr der Datei – Etikett „bearbeitet“
    let mut tag_tip = None;
    if model.holes.count() > 0 {
        right = holes::edited_tag(ui, st, rect, right);
        if resp.hover_pos().is_some_and(|q| right.contains(q)) {
            tag_tip = Some(tr!("Holes drilled – the mesh differs from the original file. Restore Original removes them.").to_owned());
        }
    }

    let name_rect = Rect::from_min_max(pos2(rect.left() + left, rect.top()), pos2(right.left() - 8.0, rect.bottom()));
    if matches!(model.ui.rename, RenameState::None) {
        let mut name = label.unwrap_or_else(|| model.name.clone());
        if model.hidden {
            name = format!("{EYE_SLASH} {name}");
        }
        // ORSA (T2/T3): Werkzeugteil mit Werkzeug-Symbol
        if model.is_tool_part() {
            name = format!("{} {name}", egui_phosphor::regular::WRENCH);
        }
        let color = if model.hidden { st.weak } else { st.value };
        // einzeilig, in der Mitte gekürzt; voller Name im Tooltip
        let font = egui::FontId::proportional(12.5);
        let short = elide_middle(ui, &name, &font, name_rect.width());
        let galley = ui.painter().layout_no_wrap(short.clone(), font, color);
        let y = name_rect.center().y - galley.size().y / 2.0;
        ui.painter().with_clip_rect(name_rect).galley(pos2(name_rect.left(), y), galley, color);
        // ORSA: voller Name (falls gekürzt) und Quelldatei im Tooltip
        let mut tip = Vec::new();
        if short != name {
            tip.push(name);
        }
        if let Some(file) = &model.file {
            tip.push(file.display().to_string());
        }
        if model.is_tool_part() {
            tip.push(tr!("Tool part – printed without supports").to_owned());
        }
        tooltip = (!tip.is_empty()).then(|| tip.join("\n"));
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

    let resp = match tag_tip.or(tooltip) {
        Some(name) => resp.on_hover_text(name),
        None => resp,
    };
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
        Some(n) => format!("{} · {}", crate::i18n::thousands(n), tr!("from the assistant")),
        None => crate::i18n::thousands(m.supports.count()),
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
            let visible = match m.visible_faces.len() {
                0 => "–".to_owned(),
                n => {
                    let sides = crate::core::visible_faces::sides(&m.mesh, &m.visible_faces);
                    let mut labels: Vec<&str> = sides.iter().map(|s| s.label()).collect();
                    labels.dedup();
                    format!("{} ({})", crate::i18n::thousands(n), labels.join(", "))
                }
            };
            vec![
                (tr!("Rotation"), rotation),
                (tr!("Height"), format!("{} mm", de(size.z, 1))),
                (tr!("Visible Faces"), visible),
            ]
        }
        // ORSA (T3a): Werkzeugteile liegen ohne Raft auf der Platte – keine Raft-Zeile
        RibbonTab::Supports if m.is_tool_part() => vec![(tr!("Supports"), supports)],
        RibbonTab::Supports => vec![
            (tr!("Supports"), supports),
            (tr!("Raft Height"), format!("{} mm", de(m.supports.active().map_or(app.project.support_config.params.raft_thickness_mm, |s| s.raft.thickness_mm), 1))),
        ],
        RibbonTab::Slice => vec![(tr!("Supports"), supports), (tr!("Total Height"), format!("{} mm", de(m.bounds.max.z, 1)))],
        RibbonTab::Print => match sliced::summary(app) {
            Some(s) if !s.vector => vec![(tr!("Layers"), crate::i18n::thousands(s.layers)), (tr!("Print Time"), s.print_time)],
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
        let editing = being_edited(&crate::interface::components::drag_value(&mut value).range(0.0..=100.0).max_decimals(0).suffix("%").ui(ui));
        history_tracked_model((editing, ui, &mut app.history), (id, || ModelAction::RelativeExposure(model.exposure)));
        editing.then(|| model.exposure = (value * 2.55).round() as u8);
    });
    if ui.button(tr!("Set Visible Faces")).on_hover_text(tr!("Click the faces in the 3D view that should look good – Claude keeps supports off them.")).clicked() {
        crate::interface::face_pick::start(app, Some(id), None);
        ui.close();
    }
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
        app.tasks.add(FileDialog::pick_file((tr!("Mesh"), &mesh_format::Format::EXTENSIONS), move |_app, path, tasks| {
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
    // ORSA (L3): Im Modus „Loch setzen“, mit offener Loch-Vorschau oder gewähltem Loch löschen
    // ⌘⌫ bzw. Entf ein Loch – nie das Modell; ohne gewähltes Loch nur ein Hinweis
    if crate::interface::holes::delete_keys_for_holes(app) {
        let delete = kb.consume(ctx, Keybind::Delete) || ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Delete));
        if delete {
            tracing::info!("Delete hole via keyboard");
            crate::interface::holes::delete_selected(app);
            return;
        }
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
    // offene Lage-Vorschau des Assistenten (nur 3D-Ansicht): Übernehmen/Verwerfen im Fuß
    let preview = with_gizmo && app.config.ui.assistant && app.live.as_ref().and_then(|l| l.preview()).is_some();
    // ORSA: offene Loch-Vorschau bzw. laufender Vorschlag (nur 3D-Ansicht): Karte „Löcher“ im Fuß
    let hole_preview = with_gizmo && holes::footer_needed(app);
    // fester Fuß: nächster Schritt im Ablauf, beim Slicen dazu die Aktionen zum Ergebnis
    let footer = (preview || hole_preview || tab == RibbonTab::Slice || continue_to(tab).is_some()).then_some(|ui: &mut Ui, app: &mut App| {
        if preview {
            preview_footer(app, ui, &st);
        }
        if hole_preview {
            holes::preview_footer(app, ui, &st);
        }
        if tab == RibbonTab::Slice {
            slice_footer(app, ui);
        } else if let Some((label, next)) = continue_to(tab) {
            // offene Vorschau: „Weiter“ wäre mehrdeutig (mit oder ohne die neue Lage?)
            let open = app.live.as_ref().and_then(|l| l.preview()).is_some();
            let holes_open = crate::interface::holes::active_model(app).is_some();
            let response = action(ui, label, !app.project.models.is_empty() && !open && !holes_open);
            let response = if open {
                response.on_disabled_hover_text(tr!("Apply or discard the placement first"))
            } else if holes_open {
                response.on_disabled_hover_text(tr!("Drill or discard the holes first"))
            } else {
                response
            };
            if response.clicked() {
                ribbon::set_active_tab(ui.ctx(), next);
            }
        }
    });
    // Halt-Karte während der Lage-Vorschau: Werte gehören zur aktuellen Lage (gekennzeichnet, gedimmt)
    let stale = tab == RibbonTab::Supports && app.live.as_ref().and_then(|l| l.preview()).is_some();
    card_with_footer(ctx, "mslicer_ai_result", pos, RIGHT_WIDTH, max_h, &st, &title, app, |ui, app| {
        if stale {
            current_placement_hint(ui, &st);
            ui.multiply_opacity(STALE_OPACITY);
        }
        // ORSA: Rückmeldung nach dem Bohren (L5) oben in Ausrichten und Stützen
        if with_gizmo && matches!(tab, RibbonTab::Orient | RibbonTab::Supports) {
            holes::feedback(app, ui, &st);
        }
        if let Some(c) = &assist {
            // „Zeigen“ an den Risiko-Zeilen: Zonen der eigenen Karte zum selben Stand
            let focus = (tab == RibbonTab::Supports).then(|| focus_model(app)).flatten();
            let zones: Vec<_> = focus
                .and_then(|i| app.project.models[i].supports.risks())
                .map(|m| {
                    // Zeilen der Assistenten-Karte in der Oberflächensprache, von älteren
                    // MCP-Servern deutsch: beide Texte jeder Zone erkennen
                    let lang = crate::i18n::engine_lang();
                    (m.zones.iter())
                        .flat_map(|z| {
                            let own = z.plain(lang)[0].clone();
                            let de = (own != z.text).then(|| z.text.clone());
                            [Some(own), de].into_iter().flatten().map(|t| (t, z.level, z.id, ZoneFilter::of_zone(z)))
                        })
                        .collect()
                })
                .unwrap_or_default();
            let hole_ok = focus.is_some_and(|i| hole_suggest_enabled(app, i));
            let mut clicked = None;
            let mut suggest = None;
            // Streben ausgeblendet: Hinweis auch hier (P9b), nicht nur in der Halt-Karte von ORSA
            let braces_hidden = focus.is_some_and(|i| braces_hint(app.config.ui.show_braces, &app.project.models[i].supports));
            let mut show_braces = false;
            show_assistant_card(ui, &st, c, &zones, hole_ok, &mut clicked, &mut suggest, |ui, b| {
                if tab == RibbonTab::Supports {
                    show_braces |= assistant_braces_note(ui, &st, b, braces_hidden);
                    if block_has_flat_underside(b) {
                        suggest_placement(app, ui, &st);
                    }
                }
            });
            if show_braces {
                app.config.ui.show_braces = true;
                app.save_config();
            }
            if let (Some(id), Some(i)) = (clicked, focus) {
                let model = app.project.models[i].id;
                crate::interface::risk_overlay::show_zone(&mut app.state, model, id);
            }
            if let (Some(filter), Some(i)) = (suggest, focus) {
                crate::interface::holes::suggest(app, i, Some(filter));
            }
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

/// Deckkraft der Halt-Karte während der Lage-Vorschau (Werte der aktuellen, nicht der neuen Lage).
const STALE_OPACITY: f32 = 0.5;

/// Kopf der Halt-Karte während der Lage-Vorschau: „Aktuelle Lage“ (gelb umrandet wie der
/// Vorschau-Abschnitt im Fuß) – die Werte darunter gelten nicht für die Vorschau.
fn current_placement_hint(ui: &mut Ui, st: &Style) {
    Frame::new().inner_margin(Margin { left: 12, right: 12, top: 10, bottom: 10 }).show(ui, |ui| {
        ui.set_width(RIGHT_WIDTH - 24.0);
        Frame::new()
            .stroke(Stroke::new(1.0_f32, ASSIST_YELLOW))
            .corner_radius(CornerRadius::same(2))
            .inner_margin(Margin::symmetric(10, 6))
            .show(ui, |ui| {
                ui.set_width(RIGHT_WIDTH - 24.0 - 22.0);
                ui.spacing_mut().item_spacing = vec2(8.0, 4.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(tr!("Applied placement")).size(12.0).strong().color(st.value));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new(tr!("not the preview")).size(11.0).color(st.weak));
                    });
                });
                note(ui, st, tr!("These values belong to the current placement. The preview is checked after applying."));
            });
    });
    hline(ui, st);
}

/// Fuß-Abschnitt zur offenen Lage-Vorschau: Bezeichnung, Drehung, „Übernehmen“ und „Verwerfen“
/// (in der Karte statt als Leiste über der Szene – so überdeckt er nie eine Karte).
fn preview_footer(app: &mut App, ui: &mut Ui, st: &Style) {
    let Some((rotation, model)) = app.live.as_ref().and_then(|l| l.preview()).map(|p| (p.rotation_deg, p.model)) else { return };
    let with_supports = app.project.models.iter().any(|m| m.id == model && m.supports.active().is_some());
    let mut clicked = None;
    Frame::new().inner_margin(Margin { left: 12, right: 12, top: 10, bottom: 0 }).show(ui, |ui| {
        ui.set_width(RIGHT_WIDTH - 24.0);
        Frame::new()
            .stroke(Stroke::new(1.0_f32, ASSIST_YELLOW))
            .corner_radius(CornerRadius::same(2))
            .inner_margin(Margin::symmetric(10, 8))
            .show(ui, |ui| {
                ui.set_width(RIGHT_WIDTH - 24.0 - 22.0);
                ui.spacing_mut().item_spacing = vec2(8.0, 6.0);
                ui.horizontal(|ui| {
                    let title = scene_hints::preview_label(app).unwrap_or_else(|| tr!("Suggested placement").to_owned());
                    ui.add(Label::new(RichText::new(title).size(12.0).strong().color(st.value)).wrap());
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new(tr!("Preview")).size(11.0).color(ASSIST_YELLOW));
                    });
                });
                if let Some(r) = rotation {
                    ui.label(RichText::new(deg3(r)).size(12.0).color(st.weak));
                }
                // Stützen der alten Lage sind in der Vorschau ausgeblendet (render/…/base.rs)
                if with_supports {
                    ui.add(Label::new(RichText::new(tr!("Supports are generated again after applying.")).size(11.5).color(st.weak)).wrap());
                }
                ui.horizontal(|ui| clicked = scene_hints::preview_buttons(ui, Some(ui.available_width())));
            });
    });
    if let Some(apply) = clicked {
        scene_hints::resolve(app, apply);
    }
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
        row(ui, st, tr!("Triangles"), &crate::i18n::thousands(m.mesh.face_count()), Tone::Normal);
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

/// Halt-Karte – gleiche Reihenfolge und Bezeichnungen wie die Karte des Assistenten
/// (mslicer-mcp `cards::supports`): „Stützen“ (Anzahl, davon selbst gesetzt, längste Stütze …),
/// „Risiken“ (Tag + Top-3), „Details“ zugeklappt (Halt-Quote, Prüfung der Schichten).
/// Jede Kennzahl steht genau einmal.
fn supports_result(app: &mut App, ui: &mut Ui, st: &Style) {
    if app.project.models.is_empty() {
        no_model(ui, st);
        return;
    }
    let thousands = crate::i18n::thousands;
    let local: usize = app.project.models.iter().map(|m| m.supports.count()).sum();
    let count = match assistant_supports(app) {
        Some(n) if local == 0 => format!("{} · {}", thousands(n), tr!("from the assistant")),
        Some(n) => format!("{} + {} · {}", thousands(local), thousands(n), tr!("from the assistant")),
        None => thousands(local),
    };
    let cfg = &app.project.support_config;
    let mut preset = crate::interface::panels::supports::preset_name(cfg.preset).to_owned();
    if cfg.customized() {
        preset.push('*');
    }
    let focus = focus_model(app);
    let model = focus.map(|i| &app.project.models[i]);
    let set = model.and_then(|m| m.supports.active());
    let tool_part = model.is_some_and(|m| m.is_tool_part());
    let changed = !tool_part && focus.is_some_and(|i| crate::interface::panels::supports::settings_changed(&app.project, i));
    // Zeilen nach Wichtigkeit; höchstens [`MAX_SUPPORT_ROWS`] im Block, der Rest unter „Details“
    let mut rows: Vec<(String, String, Tone)> = vec![(tr!("Count").to_owned(), count, Tone::Normal)];
    let sel = &app.state.selected_supports;
    if sel.count() > 0 {
        let text = format!("{} ({})", thousands(sel.count()), crate::i18n::count(sel.model_count(), tr!("model"), tr!("models")));
        rows.push((tr!("Selected").to_owned(), text, Tone::Normal));
    }
    if let Some(set) = set.filter(|s| !s.supports.is_empty()) {
        let longest = set.supports.iter().map(|s| s.length_mm()).fold(0.0, f32::max);
        let tone = if longest >= LONG_SUPPORT_MM { Tone::Warn } else { Tone::Normal };
        rows.push((tr!("Longest support").to_owned(), format!("{} mm", de(longest, 0)), tone));
    }
    if let Some(r) = model.and_then(|m| m.supports.report.as_ref()).filter(|_| set.is_some()) {
        let tone = if r.islands > 0 { Tone::Warn } else { Tone::Normal };
        rows.push((tr!("Islands without hold").to_owned(), thousands(r.islands), tone));
        if r.on_cosmetic > 0 {
            rows.push((tr!("Contacts on visible faces").to_owned(), thousands(r.on_cosmetic), Tone::Warn));
        }
    }
    rows.push((tr!("Preset").to_owned(), preset, Tone::Normal));
    if let Some(set) = set {
        let own = set.locked().count();
        if own > 0 {
            rows.push((tr!("of which placed by you").to_owned(), thousands(own), Tone::Normal));
        }
        let on_model = set.supports.iter().filter(|s| s.on_model).count();
        if on_model > 0 {
            rows.push((tr!("Standing on the model").to_owned(), thousands(on_model), Tone::Normal));
        }
    }
    let more = rows.split_off(rows.len().min(MAX_SUPPORT_ROWS));
    let braces_hidden = model.is_some_and(|m| braces_hint(app.config.ui.show_braces, &m.supports));
    let mut show_braces = false;
    block(ui, st, tr!("Supports"), "", Tone::Weak, |ui| {
        for (a, b, tone) in rows {
            row(ui, st, &a, &b, tone);
        }
        if tool_part {
            note(ui, st, tr!("Tool part – printed without supports"));
        } else if changed {
            note(ui, st, tr!("Settings changed – generate again"));
        } else if model.is_some_and(|m| m.supports.from_assistant()) {
            note(ui, st, tr!("Adjusted by the assistant"));
        }
        if let Some(e) = model.and_then(|m| m.supports.error.as_deref()) {
            note(ui, st, &format!("{} {e}", tr!("Support not possible:")));
        }
        // gespeicherte Einstellung: sichtbar machen, dass Streben nur ausgeblendet sind
        if braces_hidden {
            show_braces = braces_hidden_note(ui, st);
        }
    });
    if show_braces {
        app.config.ui.show_braces = true;
        app.save_config();
    }
    // ORSA (T3): keine Risiken an Werkzeugteilen
    let with_set = focus.filter(|&i| !app.project.models[i].is_tool_part() && app.project.models[i].supports.active().is_some());
    if let Some(i) = with_set {
        risks_block(app, ui, st, i);
    }
    let (islands, tone) = islands_text(app);
    let hold = with_set.and_then(|i| app.project.models[i].supports.risks()).and_then(|m| {
        // steht die Halt-Quote schon unter den Risiken, nicht noch einmal
        let shown = m.top(3).iter().any(|z| z.kind == supportgen::risk::RiskKind::Hold);
        m.min_hold_pct.filter(|_| !shown).map(|q| (q, m.q_min_pct))
    });
    fold(ui, st, "mslicer_ai_card_fold_Details", tr!("Details"), |ui| {
        block_body(ui, st, false, |ui| {
            for (a, b, tone) in more {
                row(ui, st, &a, &b, tone);
            }
            if let Some((q, target)) = hold {
                let text = format!("{} % ({} {} %)", de(q, 2), tr!("target"), de(target, 1));
                row(ui, st, tr!("Hold ratio (min.)"), &text, if q < target { Tone::Warn } else { Tone::Normal });
            }
            row(ui, st, tr!("Islands in the layers"), islands, tone);
        });
    });
}

/// Höchstzahl Zeilen im Block „Stützen“ der Halt-Karte (UI/UX: keine Zahlenwand); der Rest
/// steht unter „Details“.
const MAX_SUPPORT_ROWS: usize = 5;

/// Hinweis „Streben ausgeblendet“ in der Halt-Karte: Streben in der Anzeige aus und der Satz hat
/// welche (sonst gibt es nichts auszublenden).
pub(crate) fn braces_hint(show_braces: bool, supports: &crate::core::project::supports::Supports) -> bool {
    !show_braces && supports.has_braces()
}

/// Zeile „Streben ausgeblendet“ (Halt-Karte von ORSA und Karte des Assistenten); `true` bei
/// Klick – dann sollen die Streben wieder eingeblendet werden.
fn braces_hidden_note(ui: &mut Ui, st: &Style) -> bool {
    let text = RichText::new(format!("{}  {}", egui_phosphor::regular::EYE_SLASH, tr!("Braces hidden"))).size(11.5).color(st.weak);
    let resp = ui.add(Label::new(text).sense(Sense::click()));
    // Für Bedienungshilfen ein Knopf (sonst nur statischer Text, per AXPress nicht auslösbar)
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, tr!("Braces hidden")));
    resp.on_hover_text(tr!("Only hidden in the view – slicing keeps them. Click to show them again."))
        .on_hover_cursor(CursorIcon::PointingHand)
        .clicked()
}

/// Kopf des Blocks mit den Stützen-Kennzahlen in der Karte des Assistenten (mslicer-mcp
/// `cards::supports`), je nach Sprache des MCP-Servers deutsch oder englisch.
fn is_assistant_supports_head(head: &str) -> bool {
    matches!(head, "Stützen" | "Supports")
}

/// Karte des Assistenten, Reiter Stützen: Hinweis „Streben ausgeblendet“ unter dem Block
/// „Stützen“ (wie in der Halt-Karte von ORSA). `true` bei Klick auf den Hinweis.
fn assistant_braces_note(ui: &mut Ui, st: &Style, b: &CardBlock, braces_hidden: bool) -> bool {
    if !braces_hidden || !is_assistant_supports_head(&b.head) {
        return false;
    }
    let mut clicked = false;
    Frame::new().inner_margin(Margin { left: 12, right: 12, top: 0, bottom: 6 }).show(ui, |ui| clicked = braces_hidden_note(ui, st));
    clicked
}

/// Ab dieser Länge gilt eine Stütze als lang (wie die Karte des Assistenten: Schwelle 40 mm).
const LONG_SUPPORT_MM: f32 = 40.0;

/// Breite des Knopfs „Zeigen“ hinter einer Risiko-Zeile.
const SHOW_WIDTH: f32 = 50.0;

/// Risiko-Zeile mit Ampelpunkt und Knopf „Zeigen“ dahinter; `true` bei Klick.
fn risk_row(ui: &mut Ui, st: &Style, level: supportgen::risk::Level, a: &str, b: &str) -> bool {
    let total = ui.available_width();
    let mut clicked = false;
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let w = total - SHOW_WIDTH - 6.0;
        ui.allocate_ui(vec2(w, 0.0), |ui| {
            ui.set_width(w);
            row_signal(ui, st, Some(Signal::of_level(level)), a, b, Tone::of_level(level));
        });
        let text = RichText::new(crate::i18n::tr_ctx("risk zone", "Show")).size(11.0).color(st.value);
        clicked = ui
            .add_sized(vec2(SHOW_WIDTH, 18.0), Button::new(text).corner_radius(CornerRadius::same(2)))
            .on_hover_text(tr!("Move the view to this spot and let it flash"))
            .clicked();
    });
    clicked
}

/// Block „Risiken“ der Halt-Karte von ORSA: Tag, die Top-3 (dazu ggf. die flache Unterseite) je
/// mit „Zeigen“, der Rest aufklappbar unter „Alle (n)“.
fn risks_block(app: &mut App, ui: &mut Ui, st: &Style, i: usize) {
    let supports = &app.project.models[i].supports;
    let Some(map) = supports.risks() else {
        let tag = if supports.risks_pending() { tr!("checking …") } else { tr!("not calculated") };
        block(ui, st, tr!("Risks"), tag, Tone::Weak, |_| {});
        return;
    };
    let lang = crate::i18n::engine_lang();
    let tag = map.tag_in(lang);
    // Auswahl und Texte der Engine wie in der Karte des Assistenten: Top-3 (Stützen- und
    // Analyse-Risiken wie Saugnapf, Hohlraum, Harzfalle), „flache Unterseite“ immer, Rest
    // aufklappbar. Jede Risiko-Zeile in der Farbe ihrer Stufe mit Ampelpunkt und „Zeigen“.
    type Line = (u32, supportgen::risk::Level, String, String, Option<ZoneFilter>);
    let line = |z: &supportgen::RiskZone| {
        let [text, value] = z.plain(lang);
        (z.id, z.level, text, value, ZoneFilter::of_zone(z))
    };
    let shown: Vec<Line> = map.shown(3).into_iter().map(line).collect();
    let rest: Vec<Line> = map.zones.iter().filter(|z| !shown.iter().any(|s| s.0 == z.id)).map(line).collect();
    let (level, total, flat) = (map.level, map.zones.len(), map.flat_underside().is_some());
    let model = app.project.models[i].id;
    let hole_ok = hole_suggest_enabled(app, i);
    let mut clicked = None;
    let mut suggest = None;
    let mut rows = |ui: &mut Ui, lines: &[Line]| {
        for (id, level, a, b, filter) in lines {
            if risk_row(ui, st, *level, a, b) {
                clicked = Some(*id);
            }
            // ORSA: Harzfalle, Saugnapf, Hohlraum – „Loch vorschlagen“ öffnet die Vorschau (L4)
            if let Some(f) = filter
                && holes::suggest_button(ui, st, f, hole_ok)
            {
                suggest = Some(f.clone());
            }
        }
    };
    block(ui, st, tr!("Risks"), &tag, Tone::of_level(level), |ui| rows(ui, &shown));
    if !rest.is_empty() {
        let title = format!("{} ({})", tr!("All"), crate::i18n::thousands(total));
        fold(ui, st, "orsa_card_fold_all_risks", &title, |ui| {
            block_body(ui, st, false, |ui| rows(ui, &rest));
        });
    }
    if let Some(id) = clicked {
        crate::interface::risk_overlay::show_zone(&mut app.state, model, id);
    }
    if let Some(filter) = suggest {
        crate::interface::holes::suggest(app, i, Some(filter));
    }
    if flat {
        suggest_placement(app, ui, st);
    }
}

/// „Loch vorschlagen“ an Risiko-Zeilen bedienbar: keine Loch-Aufgabe und keine offene
/// Loch-Vorschau an Modell `i`, keine Lage-Vorschau.
fn hole_suggest_enabled(app: &App, i: usize) -> bool {
    let h = &app.project.models[i].holes;
    h.busy.is_none() && h.preview.is_none() && app.live.as_ref().and_then(|l| l.preview()).is_none()
}

/// Knopf „Lage vorschlagen“: bittet Claude im verbundenen Chat um eine gekippte Lage. Ohne
/// verbundenen Chat bzw. während Claude arbeitet gesperrt (mit Hinweis).
fn suggest_placement(app: &mut App, ui: &mut Ui, st: &Style) {
    use crate::interface::chat;
    let model = focus_model(app).map(|i| app.project.models[i].name.clone());
    let usable = chat::usable(app) && app.config.ui.assistant;
    let busy = app.assistant_chat.is_busy();
    let preview = app.live.as_ref().and_then(|l| l.preview()).is_some();
    let mut clicked = false;
    Frame::new().inner_margin(Margin { left: 12, right: 12, top: 8, bottom: 10 }).show(ui, |ui| {
        ui.set_width(RIGHT_WIDTH - 24.0);
        let text = RichText::new(tr!("Suggest Placement")).size(12.5).color(st.value);
        let button = Button::new(text).corner_radius(CornerRadius::same(2)).min_size(vec2(RIGHT_WIDTH - 24.0, 26.0));
        let resp = ui.add_enabled(usable && !busy && !preview && model.is_some(), button);
        let resp = if !usable {
            resp.on_disabled_hover_text(tr!("Connect Claude in the chat bar to get a placement suggestion."))
        } else if preview {
            resp.on_disabled_hover_text(tr!("Apply or discard the placement first"))
        } else if busy {
            resp.on_disabled_hover_text(tr!("Claude is working …"))
        } else {
            resp.on_hover_text(tr!("Asks Claude in the chat for a tilted placement with fewer supports."))
        };
        clicked = resp.clicked();
    });
    if clicked && let Some(model) = model {
        let text = tr!("{model} has a large flat underside – suggest a tilted placement").replace("{model}", &model);
        let ctx = ui.ctx().clone();
        chat::send(app, &ctx, &text, true);
    }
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
        slice_config::exposure_number(cfg.exposure_config.exposure_time.raw() as f64),
        tr!("bottom"),
        slice_config::exposure_number(cfg.first_exposure_config.exposure_time.raw() as f64)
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
            row(ui, st, tr!("Layers"), &crate::i18n::thousands(s.layers), Tone::Normal);
            row(ui, st, tr!("Print Time"), &s.print_time, Tone::Normal);
            row(ui, st, tr!("Resin Usage"), &format!("{} ml · {} g", de(volume, 1), de(volume * sliced.resin_density, 1)), Tone::Normal);
            row(ui, st, tr!("Cost"), &format!("{} {}", de(volume * sliced.resin_cost / 1000.0, 2), sliced.currency.symbol()), Tone::Normal);
            let (text, tone) = if s.defect_layers == 0 { (tr!("none").to_owned(), Tone::Normal) } else { (crate::i18n::count(s.defect_layers, tr!("layer"), tr!("layers")), Tone::Warn) };
            row(ui, st, tr!("Slicing Errors"), &text, tone);
            holes::slice_rows(app, ui, st);
        }
        Some(s) => {
            row(ui, st, tr!("Duration"), &duration_text(s), Tone::Normal);
            row(ui, st, tr!("Vector result"), tr!("see layer preview"), Tone::Weak);
        }
        None => row(ui, st, tr!("Not sliced yet"), &crate::interface::keybinds::command_label("R"), Tone::Weak),
    });
    stale_slice_note(app, ui);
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
            row(ui, st, tr!("Layers"), &crate::i18n::thousands(s.layers), Tone::Normal);
            let (text, tone) = if s.defect_layers == 0 { (tr!("none").to_owned(), Tone::Normal) } else { (crate::i18n::count(s.defect_layers, tr!("layer"), tr!("layers")), Tone::Warn) };
            row(ui, st, tr!("Slicing Errors"), &text, tone);
            holes::slice_rows(app, ui, st);
        }
        Some(_) => {
            row(ui, st, tr!("Resin"), &resin_name, resin_tone);
            row(ui, st, tr!("Vector result"), tr!("see layer preview"), Tone::Weak);
        }
        None => row(ui, st, tr!("Not sliced yet"), &crate::interface::keybinds::command_label("R"), Tone::Weak),
    });
    stale_slice_note(app, ui);

    fold(ui, st, "mslicer_ai_result_details", tr!("Details"), |ui| {
        let cfg = &app.project.slice_config;
        let exposure = format!(
            "{} s · {} {} s",
            slice_config::exposure_number(cfg.exposure_config.exposure_time.raw() as f64),
            tr!("bottom"),
            slice_config::exposure_number(cfg.first_exposure_config.exposure_time.raw() as f64)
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

/// ORSA (D5): Slice-Ergebnis passt nicht mehr zur Platte (Drucker gewechselt).
fn stale_slice_note(app: &App, ui: &mut Ui) {
    if let Some(text) = crate::interface::printer_select::stale_note(app) {
        let color = crate::interface::theme::warn_text_for(ui.visuals());
        Frame::new().inner_margin(Margin::symmetric(12, 6)).show(ui, |ui| {
            ui.set_width(RIGHT_WIDTH - 24.0);
            ui.add(Label::new(RichText::new(format!("{} {text}", egui_phosphor::regular::WARNING)).size(12.0).color(color)).wrap());
        });
    }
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
    if action(ui, tr!("Continue to “Print”"), summary.is_some()).clicked() {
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
        if action(ui, tr!("Start Print"), true).clicked()
            && let Err(e) = app.remote_print.print(&mb, &file)
        {
            tracing::warn!("Failed to start print: {e:?}");
        }
    } else {
        let can = sliced_raster && target.is_some_and(|t| t.can_transfer());
        let mb = target.map(|t| t.mainboard.clone());
        if action(ui, tr!("Upload Slice Result"), can).clicked()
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
    if action(ui, tr!("Create Test"), true).clicked() {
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
    let theme = match app.config.ui.theme {
        ThemePreference::System => tr!("System"),
        ThemePreference::Dark => tr!("Dark"),
        ThemePreference::Light => tr!("Light"),
    };
    block(ui, st, tr!("Window"), "", Tone::Weak, |ui| {
        row(ui, st, tr!("Design"), theme, Tone::Normal);
        row(ui, st, tr!("Language"), app.config.ui.language.native_name(), Tone::Normal);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ORSA (O): Gruppen stehen beim ersten ihrer Modelle – neu geöffnete also unten.
    #[test]
    fn object_order_appends_groups_where_they_were_added() {
        use crate::core::project::CollectionId;
        let (a, b) = (CollectionId::new(), CollectionId::new());
        let order = object_order(&[None, Some(a), Some(a), None, Some(a)], &[b, a]);
        assert_eq!(
            order,
            vec![ObjectEntry::Model(0), ObjectEntry::Collection(1, vec![1, 2, 4]), ObjectEntry::Model(3), ObjectEntry::Collection(0, vec![])]
        );
    }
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
    fn middle_elision() {
        // jedes Zeichen 1 px breit
        let w = |s: &str| s.chars().count() as f32;
        let name = "AxxSolder_SDC02_Halter_Variante_mit_ausrichtung.stl";
        assert_eq!(elide_middle_with(name, 100.0, w), name);
        let short = elide_middle_with(name, 31.0, w);
        assert_eq!(short, "AxxSolder_SDC02…ausrichtung.stl");
        assert_eq!(short.chars().count(), 31);
        // sehr schmal: Endung bleibt
        assert_eq!(elide_middle_with(name, 6.0, w), "A….stl");
        assert_eq!(elide_middle_with(name, 0.5, w), "…");
        assert_eq!(elide_middle_with("", 0.0, w), "");
    }

    /// Breitenaufteilung: kurzer Wert bleibt einzeilig (Bezeichnung bricht um), langer Wert bekommt
    /// höchstens [`VALUE_SHARE`] neben einer langen Bezeichnung, eine kurze Bezeichnung lässt mehr.
    #[test]
    fn row_widths_keep_value_readable() {
        let total = RIGHT_WIDTH - 24.0;
        // kurzer Wert neben langer Bezeichnung: volle Wertbreite
        let (l, v) = row_widths(total, 250.0, 95.0);
        assert_eq!(v, 95.0);
        assert_eq!(l, total - ROW_GAP - 95.0);
        // langer Wert, lange Bezeichnung: Wert bekommt seinen Anteil, nie fast nichts
        let (l, v) = row_widths(total, 250.0, 400.0);
        assert_eq!(v, total * VALUE_SHARE);
        assert!(l > 0.3 * total);
        // kurze Bezeichnung: Wert nimmt den Rest
        let (l, v) = row_widths(total, 40.0, 400.0);
        assert_eq!((l, v), (40.0, total - ROW_GAP - 40.0));
        // passt alles nebeneinander: unverändert
        assert_eq!(row_widths(total, 60.0, 50.0).1, 50.0);
    }

    /// Lange Bezeichnung + langer Wert (Befund: Wert stand Buchstabe für Buchstabe untereinander):
    /// Wert höchstens zwei Zeilen, keine Ein-Zeichen-Zeilen; zu lang → mit „…“ gekürzt.
    #[test]
    fn long_row_wraps_label_not_value() {
        let ctx = Context::default();
        let label = supportgen::risk::FLAT_UNDERSIDE_DE;
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let total = RIGHT_WIDTH - 24.0;
                for value in ["10.360 mm² flach, 2.179 Stützen", "10.360 mm² flach", "42"] {
                    let (l, v, stacked) = row_layout(ui, label, value, Color32::WHITE, Color32::WHITE, total);
                    assert!(!stacked, "{value}: untereinander");
                    assert!(v.rows.len() <= VALUE_ROWS, "{value}: {} Zeilen", v.rows.len());
                    assert!(v.rows.iter().all(|r| r.char_count_excluding_newline() >= 2.min(value.chars().count())), "{value}");
                    assert!(!v.elided, "{value}: gekürzt");
                    assert!(l.size().x + ROW_GAP + v.size().x <= total + 1.0, "{value}: zu breit");
                    if value.len() > 20 {
                        assert!(l.rows.len() >= 2, "{value}: Bezeichnung bricht um");
                    }
                }
                let long = "sehr langer Wert, der auch in zwei Zeilen nicht in die Karte passt, weil er so lang ist";
                let (_, v, _) = row_layout(ui, label, long, Color32::WHITE, Color32::WHITE, total);
                assert_eq!(v.rows.len(), VALUE_ROWS);
                assert!(v.elided);
            });
        });
    }

    /// Risiko-Zeile der Halt-Karte (Befund: „Unsupporte / d overhang at the back“): Die
    /// Bezeichnung bricht nur zwischen Wörtern um; reicht der Platz neben dem Wert nicht, steht
    /// der Wert darunter.
    #[test]
    fn risk_name_wraps_at_words() {
        let ctx = Context::default();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                // Breite wie in `risk_row`: Karte (Block mit 12 px Rand), „Zeigen“, Ampelpunkt
                for card in [RIGHT_WIDTH, 300.0] {
                    let total = card - 24.0 - SHOW_WIDTH - 6.0 - DOT_WIDTH;
                    for (name, value) in [
                        ("Unsupported overhang at the back", "1.5 mm to the nearest support"),
                        ("Freitragender Überhang hinten", "1,5 mm zur nächsten Stütze"),
                        (supportgen::risk::FLAT_UNDERSIDE_DE, "10.360 mm² flach, 2.179 Stützen"),
                    ] {
                        let (l, v, stacked) = row_layout(ui, name, value, Color32::WHITE, Color32::WHITE, total);
                        let rows: Vec<String> =
                            l.rows.iter().map(|r| r.glyphs.iter().map(|g| g.chr).collect()).collect();
                        for pair in rows.windows(2) {
                            let (end, next) = (pair[0].trim_end(), &pair[1]);
                            let mid_word = end.ends_with(char::is_alphanumeric)
                                && next.starts_with(char::is_alphanumeric)
                                && !pair[0].ends_with(char::is_whitespace);
                            assert!(!mid_word, "{name} ({card}): {rows:?}");
                        }
                        assert!(l.size().x <= total + 1.0 && v.size().x <= total + 1.0, "{name}");
                        if !stacked {
                            assert!(l.size().x + ROW_GAP + v.size().x <= total + 1.0, "{name}: zu breit");
                        }
                        assert!(!v.elided, "{name}: {value} gekürzt");
                    }
                }
            });
        });
    }

    /// T11a: Ampelpunkte (Rot, Gelb, Grün) ≥ 3 : 1 gegen den Kartengrund, roter Text ≥ 4,5 : 1;
    /// Rot ist eine eigene Farbe, nicht die von Gelb (hell und dunkel).
    #[test]
    fn signal_dots_and_red_text_contrast() {
        for theme in [Theme::Dark, Theme::Light] {
            let st = style(theme);
            assert_eq!(st.dark, theme == Theme::Dark);
            for signal in [Signal::Red, Signal::Yellow, Signal::Green] {
                for bg in [st.fill, st.active_bg] {
                    let c = contrast(signal_color(st.dark, signal), bg);
                    assert!(c >= 3.0, "{theme:?} {signal:?}: {c:.2} < 3 gegen {bg:?}");
                }
            }
            let c = contrast(st.bad, st.fill);
            assert!(c >= 4.5, "{theme:?}: Rot als Text {c:.2} < 4,5");
            assert_eq!(st.bad, signal_color(st.dark, Signal::Red));
            assert_ne!(Tone::Bad.color(&st), Tone::Warn.color(&st));
            let (red, _) = crate::interface::signal::hue_sat(st.bad);
            let (yellow, _) = crate::interface::signal::hue_sat(st.warn);
            assert!((yellow - red).abs() >= 30.0, "{theme:?}: Rot {red:.0}° zu nah an Gelb {yellow:.0}°");
        }
    }

    /// T11a: Der Tag hat die Farbe der schwersten Stufe; Risiko-Zeilen der Assistenten-Karte
    /// bekommen ihre Stufe als Farbe und Ampelpunkt, alte Zeilen ohne „dot“ keinen Punkt,
    /// unbekannte Töne bleiben normal.
    #[test]
    fn risk_tones_follow_level() {
        assert!(tag_tone("Kritisch · unkalibriert") == Tone::Bad);
        assert!(tag_tone("Prüfen · unkalibriert") == Tone::Warn);
        assert!(tag_tone("Keine Risiken erkannt · unkalibriert") == Tone::Ok);
        let r = |v: &[&str]| row_tone(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert!(r(&["Große Abzugsfläche – 30–45° kippen", "10.499 mm²", "bad", "dot"]) == (Tone::Bad, Some(Signal::Red)));
        assert!(r(&["Harzfalle – kippen", "120 mm³", "warn", "dot"]) == (Tone::Warn, Some(Signal::Yellow)));
        assert!(r(&["Längste Stütze", "45 mm", "warn"]) == (Tone::Warn, None));
        assert!(r(&["Inseln ohne Halt", "0", "ok"]) == (Tone::Normal, None));
        assert!(r(&["Etwas", "1", "neu", "dot"]) == (Tone::Normal, None));
        assert!(r(&["Weitere Risiken", "2"]) == (Tone::Normal, None));
        use supportgen::risk::Level;
        assert!(Tone::of_level(Level::Red) == Tone::Bad && Tone::of_level(Level::Yellow) == Tone::Warn);
    }

    /// T11a: große flache Platte (wie `tray.stl` flach) → Zeile „Große Abzugsfläche“ in der
    /// Halt-Karte von ORSA rot mit rotem Punkt, Tag rot.
    #[test]
    fn native_card_peel_area_is_red() {
        use supportgen::risk::{Level, RiskKind};
        let m = meshkit::primitives::cuboid(meshkit::V3::zeros(), meshkit::V3::new(120.0, 90.0, 3.0));
        let (set, rep) = supportgen::generate(&m, [0.0; 3], &Default::default(), &Default::default());
        let map = supportgen::risks_full(&m, &set, &rep, &Default::default());
        let z = map.zones.iter().find(|z| z.kind == RiskKind::PeelArea).expect("Abzugsfläche");
        assert!(z.value > 3000.0 && z.level == Level::Red, "{z:?}");
        assert!(Tone::of_level(map.level) == Tone::Bad);
        let rows = map.summary_levels_de(3);
        let (level, _) = rows.iter().find(|(_, r)| r[0] == z.text).expect("Zeile");
        let level = level.expect("Stufe");
        assert!(Tone::of_level(level) == Tone::Bad && Signal::of_level(level) == Signal::Red);
    }

    /// Texte aller gezeichneten Formen.
    fn texts(out: &egui::FullOutput) -> Vec<String> {
        fn walk(s: &egui::Shape, out: &mut Vec<String>) {
            match s {
                egui::Shape::Text(t) => out.push(t.galley.text().to_owned()),
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                _ => {}
            }
        }
        let mut v = Vec::new();
        out.shapes.iter().for_each(|c| walk(&c.shape, &mut v));
        v
    }

    /// P9b: „Streben ausgeblendet“ steht in beiden Karten-Varianten – in der Halt-Karte von ORSA
    /// (`supports_result`) und in der Karte des Assistenten unter dem Block „Stützen“; dieselbe
    /// Zeile, ein Klick blendet die Streben ein. Ohne ausgeblendete Streben kein Hinweis.
    #[test]
    fn braces_hint_in_both_cards() {
        let st = style(Theme::Dark);
        let card = Card {
            title: "Halt".into(),
            blocks: vec![
                CardBlock { head: "Stützen".into(), rows: vec![vec!["Anzahl".into(), "181".into()]], ..Default::default() },
                CardBlock { head: "Risiken".into(), tag: "Kritisch · unkalibriert".into(), ..Default::default() },
            ],
        };
        let hint = format!("{}  {}", egui_phosphor::regular::EYE_SLASH, tr!("Braces hidden"));
        let run = |hidden: bool, assistant: bool| {
            let ctx = Context::default();
            let out = ctx.run(egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    if assistant {
                        let mut clicked = None;
                        let mut after = Vec::new();
                        show_assistant_card(ui, &st, &card, &[], false, &mut clicked, &mut None, |ui, b| {
                            assistant_braces_note(ui, &st, b, hidden);
                            after.push(b.head.clone());
                        });
                        assert_eq!(after, ["Stützen", "Risiken"]);
                    } else if hidden {
                        // Halt-Karte von ORSA: dieselbe Zeile im Block „Stützen“
                        block(ui, &st, tr!("Supports"), "", Tone::Weak, |ui| {
                            braces_hidden_note(ui, &st);
                        });
                    }
                });
            });
            texts(&out)
        };
        for assistant in [true, false] {
            let shown = run(true, assistant);
            assert_eq!(shown.iter().filter(|t| **t == hint).count(), 1, "assistant {assistant}: {shown:?}");
            assert!(!run(false, assistant).contains(&hint));
        }
        // in der Assistenten-Karte direkt unter dem Block „Stützen“ (vor „Risiken“)
        let shown = run(true, true);
        let at = |t: &str| shown.iter().position(|x| x == t).unwrap_or_else(|| panic!("{t} fehlt: {shown:?}"));
        assert!(at("181") < at(&hint) && at(&hint) < at("Risiken"), "{shown:?}");
    }

    #[test]
    fn weak_text_contrast() {
        for theme in [Theme::Dark, Theme::Light] {
            let st = style(theme);
            for bg in [st.fill, st.head_bg, st.active_bg] {
                let c = contrast(st.weak, bg);
                assert!(c >= 4.5, "{theme:?}: weak {c:.2} < 4.5 gegen {bg:?}");
            }
        }
    }
}
