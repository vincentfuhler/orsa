//! ORSA: Druckerwahl (Bedienkonzept „Druckerauswahl“ D1–D6).
//!
//! - Auswahl mit Suche, Liste (geprüfte Modelle oben), maßstäblicher Plattenskizze und
//!   „Eigener Drucker …“ – als Schritt 2 im Begrüßungsdialog ([`welcome_page`]) und als eigenes
//!   Fenster (Chip in der Titelleiste, [`open_chooser`]).
//! - Chip links neben „Slicen“ ([`chip`]): gelb, solange der Drucker nicht bestätigt ist.
//! - Rückfragen: übernommene Konfiguration bestätigen (D4), „Slicen für …?“ vor dem ersten Slicen
//!   ohne bewusste Wahl (D2), „passt nicht auf die Platte“ nach einem Wechsel (D5).
//! - Ein Wechsel ([`switch_printer`]) ändert die Platte sofort (ein ⌘Z-Schritt), setzt das
//!   Ausgabeformat und steht als Systemzeile im Chat (D6).
//!
//! Alle Dialogknöpfe über [`popup::armed_dialog_buttons`] (feste Ids, Klick erst nach 300 ms,
//! Namen für Bedienungshilfen). Return löst die hervorgehobene Aktion aus, Esc die Ausweichaktion.

use std::mem;

use asset_data::DEFAULT_PRINTERS;
use common::slice::format::RasterFormat;
use egui::{
    Align2, Color32, ComboBox, Context, FontId, Frame, Id, Key, Label, Modal, Modifiers, RichText,
    ScrollArea, Sense, Stroke, StrokeKind, TextEdit, Ui, vec2,
};
use egui_phosphor::regular::{CARET_DOWN, CHECK, PRINTER};

use crate::{
    core::{
        App,
        config::{
            Config,
            printers::{
                self, FALLBACK_FORMAT, Printer, check_custom, format_label, preset_names, resolve,
                search_presets,
            },
        },
        selected::SelectedPrinter,
    },
    interface::{chat, panels::slice_config, popup},
};

/// Breite der Liste bzw. des Formulars und der Skizze im Auswahlfenster.
const LIST_WIDTH: f32 = 380.0;
const SKETCH_WIDTH: f32 = 280.0;
/// Höhe des Bereichs mit Liste und Skizze: höchstens so hoch, mindestens so hoch (bei kleinen
/// Fenstern scrollen beide Spalten).
const BODY_MAX: f32 = 440.0;
const BODY_MIN: f32 = 180.0;
/// Platz für Kopf (Schritt, Überschrift, Hinweis) und Knopfreihe samt Rändern.
const CHROME_HEIGHT: f32 = 200.0;
/// Breite der Trennlinie zwischen Liste und Skizze.
const SEPARATOR_WIDTH: f32 = 9.0;
/// Anteil der Fensterhöhe, den der Dialog höchstens einnimmt.
const MAX_SCREEN_SHARE: f32 = 0.8;
/// So viele Zeichen zeigt der Chip vom Modellnamen (Rest „…“, voller Name im Tooltip).
const CHIP_CHARS: usize = 22;

/// Zustand der Druckerwahl in der Oberfläche (nicht gespeichert).
#[derive(Default)]
pub struct PrinterUi {
    /// Auswahl als eigenes Fenster (Chip, „Ändern …“, „Drucker wählen …“, Claude „Anderer …“)
    pub window: Option<Chooser>,
    /// Begrüßungsdialog: Seite 2 (Drucker) offen; deren Auswahl
    pub welcome: Option<Chooser>,
    /// D2: „Slicen für …?“ offen
    pub ask_slice: bool,
    /// D5: Modelle passen nach einem Wechsel nicht auf die Platte
    pub fit_warning: Option<FitWarning>,
    /// D4 in dieser Sitzung schon beantwortet oder geschlossen
    pub inherited_done: bool,
    /// Konfiguration stammt aus mslicer (Text der D4-Rückfrage)
    pub from_mslicer: bool,
}

pub struct FitWarning {
    pub count: usize,
    pub printer: String,
}

/// Auswahl im Dialog.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Entry {
    Preset(usize, usize),
    /// eigener Drucker aus `config.printers`
    Own(usize),
}

impl Entry {
    fn selection(self) -> SelectedPrinter {
        match self {
            Self::Preset(i, j) => SelectedPrinter::Preset(i, j),
            Self::Own(i) => SelectedPrinter::Custom(i),
        }
    }
}

/// Werte für „Eigener Drucker …“.
#[derive(Clone)]
struct CustomForm {
    name: String,
    /// Eingaben als Text (rechtsbündige Felder; Komma oder Punkt)
    res_text: [String; 2],
    size_text: [String; 3],
    format: RasterFormat,
}

impl CustomForm {
    fn new(name: String, resolution: [i64; 2], size: [f32; 3], format: RasterFormat) -> Self {
        Self {
            name,
            res_text: resolution.map(|r| r.to_string()),
            size_text: size.map(|v| crate::i18n::format_number(v as f64, 0..=3)),
            format,
        }
    }

    /// Auflösung (px); nicht lesbar: 0 (rot markiert)
    fn resolution(&self) -> [i64; 2] {
        std::array::from_fn(|k| crate::i18n::parse_number(&self.res_text[k]).map_or(0, |v| v.round() as i64))
    }

    /// Bauraum (mm); nicht lesbar: NaN (rot markiert)
    fn size(&self) -> [f32; 3] {
        std::array::from_fn(|k| crate::i18n::parse_number(&self.size_text[k]).map_or(f32::NAN, |v| v as f32))
    }
}

/// Zustand einer offenen Auswahl.
pub struct Chooser {
    query: String,
    /// Suche beim letzten Zeichnen (ändert sie sich, wird der erste Treffer gewählt)
    seen_query: String,
    selected: Option<Entry>,
    custom: Option<CustomForm>,
    /// nach „Übernehmen“ slicen (geöffnet über „Slicen für …?“ › „Drucker wählen …“)
    slice_after: bool,
    focus_search: bool,
    /// Rückfrage „Welches Dateiformat?“ für die Auswahl `.0` (Drucker ohne bekanntes Format)
    format_pick: Option<(Entry, RasterFormat)>,
}

impl Chooser {
    fn new(app: &App) -> Self {
        Self::with_selection(match app.state.selected_printer {
            SelectedPrinter::Preset(i, j) => Some(Entry::Preset(i, j)),
            SelectedPrinter::Custom(i) => Some(Entry::Own(i)),
            SelectedPrinter::Project => None,
        })
    }

    fn with_selection(selected: Option<Entry>) -> Self {
        Self {
            query: String::new(),
            seen_query: String::new(),
            selected,
            custom: None,
            slice_after: false,
            focus_search: true,
            format_pick: None,
        }
    }
}

// ---------------------------------------------------------------- Kern

/// Ausgabeformat des gewählten Druckers (unbekannt: .goo wie bisher).
pub fn output_format(app: &App) -> RasterFormat {
    printers::selected_format(&app.config, app.state.selected_printer).unwrap_or(FALLBACK_FORMAT)
}

/// Kurzname für Chip und Chat: Modell ohne Hersteller bzw. eigener Name.
pub fn short_name(config: &Config, selected: SelectedPrinter) -> String {
    match selected {
        SelectedPrinter::Preset(i, j) => preset_names(i, j).map(|(_, m)| m.to_owned()).unwrap_or_default(),
        other => slice_config::selected_name(config, other),
    }
}

/// Drucker wechseln (D3): Platte sofort ändern (ein ⌘Z-Schritt), als bewusst gewählt merken,
/// Systemzeile im Chat; passen danach Modelle nicht, erscheint die Warnung (D5).
pub fn switch_printer(app: &mut App, selected: SelectedPrinter) {
    let before = app.state.selected_printer;
    app.state.selected_printer = selected;
    app.config.printer.confirmation = app.config.printer.confirmation.confirm();
    app.config.printer.preset = match selected {
        SelectedPrinter::Preset(i, j) => preset_names(i, j).map(|(b, m)| (b.to_owned(), m.to_owned())),
        _ => None,
    };
    let mut changed = before != selected;
    if let Some(printer) = resolve(&app.config, selected)
        && printers::apply_platform(&mut app.project, &mut app.history, &printer)
    {
        changed = true;
        let default = &mut app.config.default_slice_config;
        default.platform_resolution = printer.resolution;
        default.platform_size = printer.volume;
    }
    if !changed {
        return;
    }
    let name = short_name(&app.config, selected);
    let text = tr!("Printer: {printer}").replace("{printer}", &name);
    app.state.chat_notes.push((text.clone(), app.history.last_step()));
    if let Some(live) = app.live.as_mut() {
        live.note(text);
    }
    let count = printers::out_of_bounds(&app.project).len();
    app.state.printer_ui.fit_warning = (count > 0).then(|| FitWarning { count, printer: name });
}

/// Nach ⌘Z/⇧⌘Z eines Druckerwechsels: Auswahl, gemerkte Vorlage und Vorgabe für neue Projekte
/// an die zurückgeholte Platte anpassen (sonst stellte der Abgleich den Wechsel wieder her).
pub fn sync_after_history(app: &mut App) {
    let selected = printers::selected_printer(&app.config, &app.project.slice_config);
    app.state.selected_printer = selected;
    if let SelectedPrinter::Preset(i, j) = selected {
        app.config.printer.preset = preset_names(i, j).map(|(b, m)| (b.to_owned(), m.to_owned()));
    }
    let cfg = &app.project.slice_config;
    let default = &mut app.config.default_slice_config;
    default.platform_resolution = cfg.platform_resolution;
    default.platform_size = cfg.platform_size;
}

/// Auswahl als Fenster öffnen; `slice_after`: nach „Übernehmen“ slicen.
pub fn open_chooser(app: &mut App, slice_after: bool) {
    let mut chooser = Chooser::new(app);
    chooser.slice_after = slice_after;
    app.state.printer_ui.window = Some(chooser);
}

/// Vor dem Slicen (D2): ohne bewusste Wahl einmal fragen. `true` = jetzt slicen.
pub fn may_slice(app: &mut App) -> bool {
    if app.config.printer.confirmation.asks_before_slice() && !app.project.models.is_empty() {
        app.state.printer_ui.ask_slice = true;
        return false;
    }
    true
}

/// Druckerwahl über Claude (Auswahlblock): Vorlage zu einem Namen („Elegoo Saturn 4 Ultra 16K“,
/// „Saturn 4 Ultra 16K“) oder eigener Drucker gleichen Namens.
pub fn find_by_name(config: &Config, name: &str) -> Option<SelectedPrinter> {
    let wanted = name.trim().to_lowercase();
    if wanted.is_empty() {
        return None;
    }
    if let Some(i) = config.printers.iter().position(|p| p.name.to_lowercase() == wanted) {
        return Some(SelectedPrinter::Custom(i));
    }
    let exact = DEFAULT_PRINTERS.iter().enumerate().find_map(|(i, (brand, list))| {
        list.iter().position(|p| {
            p.name.to_lowercase() == wanted || format!("{brand} {}", p.name).to_lowercase() == wanted
        }).map(|j| SelectedPrinter::Preset(i, j))
    });
    exact.or_else(|| {
        // eindeutiger Suchtreffer
        let hits = search_presets(name);
        (hits.len() == 1).then(|| SelectedPrinter::Preset(hits[0].0, hits[0].1))
    })
}

/// Drucker für Claude (Antwort von `list_models`/`list_printers`, D6).
pub fn printer_json(app: &App) -> serde_json::Value {
    let cfg = &app.project.slice_config;
    let printer = Printer {
        name: slice_config::printer_name(app).into(),
        resolution: cfg.platform_resolution,
        volume: cfg.platform_size,
        validated: false,
        format: None,
    };
    let validated = resolve(&app.config, app.state.selected_printer).is_some_and(|p| p.validated);
    serde_json::json!({
        "name": printer.name,
        "confirmed": app.config.printer.confirmation.is_confirmed(),
        "validated": validated,
        "resolution_px": [cfg.platform_resolution.x, cfg.platform_resolution.y],
        "size_mm": [cfg.platform_size.x.raw(), cfg.platform_size.y.raw(), cfg.platform_size.z.raw()],
        "pixel_um": printer.pixel_um(),
        "format": printers::format_key(output_format(app)),
        "extension": output_format(app).extension(),
        "format_known": printers::selected_format(&app.config, app.state.selected_printer).is_some(),
    })
}

// ---------------------------------------------------------------- Anzeige-Helfer

/// mm für die Anzeige: ganze Zahl ohne Nachkommastelle, sonst eine („211,7“, „220“).
fn mm(value: f32) -> String {
    if (value - value.round()).abs() < 0.05 {
        format!("{:.0}", value)
    } else {
        crate::i18n::fixed(value as f64, 1)
    }
}

fn size_text(p: &Printer, with_height: bool) -> String {
    let v = p.volume.map(|x| x.raw());
    if with_height {
        format!("{} × {} × {} mm", mm(v.x), mm(v.y), mm(v.z))
    } else {
        format!("{} × {} mm", mm(v.x), mm(v.y))
    }
}

fn pixel_text(um: [f32; 2]) -> String {
    let one = |x: f32| if x < 10.0 { crate::i18n::fixed(x as f64, 1) } else { format!("{:.0}", x) };
    let (a, b) = (one(um[0]), one(um[1]));
    if a == b { format!("{a} μm") } else { format!("{a} × {b} μm") }
}

fn format_text(format: Option<RasterFormat>) -> String {
    match format {
        Some(f) => format_label(f),
        None => tr!("unknown – asked on Apply").to_owned(),
    }
}

/// Drucker zur Auswahl im Dialog (Formular: dessen Werte, sofern plausibel genug zum Zeichnen).
fn chosen_printer(config: &Config, chooser: &Chooser) -> Option<Printer> {
    if let Some(form) = &chooser.custom {
        let check = check_custom(form.resolution(), form.size());
        if !(check.resolution.iter().all(|x| *x) && check.size.iter().all(|x| *x)) {
            return None;
        }
        let res = form.resolution();
        let mut p = Printer::new("", [res[0] as u32, res[1] as u32], form.size());
        p.name = form.name.clone().into();
        p.format = Some(form.format);
        return Some(p);
    }
    resolve(config, chooser.selected?.selection())
}

/// Einträge der Liste in Anzeigereihenfolge: eigene Drucker, dann Vorlagen (geprüfte zuerst).
fn entries(config: &Config, query: &str) -> Vec<Entry> {
    let own = (config.printers.iter().enumerate())
        .filter(|(_, p)| printers::matches(query, "", &p.name))
        .map(|(i, _)| Entry::Own(i));
    own.chain(search_presets(query).into_iter().map(|(i, j)| Entry::Preset(i, j))).collect()
}

/// Seit wann (s) ist der Dialog `id` ohne Unterbrechung zu sehen? Für Return (wie die Knöpfe erst
/// nach [`chat::ARM_DELAY`]).
fn shown_for(ctx: &Context, id: Id) -> f64 {
    let now = ctx.input(|i| i.time);
    let pass = ctx.cumulative_pass_nr();
    let key = id.with("orsa_dialog_shown");
    let (since, last) = ctx.data(|d| d.get_temp::<(f64, u64)>(key)).unwrap_or((now, pass));
    let since = if last + 1 < pass { now } else { since };
    ctx.data_mut(|d| d.insert_temp(key, (since, pass)));
    now - since
}

/// Return für die hervorgehobene Aktion: nur, wenn `free` (kein Zahlen-/Textfeld und kein
/// anderer Knopf hatte den Fokus – ein fokussierter Knopf reagiert selbst auf Return) und der
/// Dialog lange genug zu sehen war.
fn enter_pressed(ctx: &Context, free: bool, id: Id) -> bool {
    let armed = shown_for(ctx, id) >= chat::ARM_DELAY;
    free && armed && ctx.input(|i| i.key_pressed(Key::Enter) && i.modifiers.is_none())
}

/// Darf Return in der Auswahl übernehmen? In der Liste immer (Suchfeld oder Eintrag mit Fokus;
/// Abbrechen/Zurück/Später gehen vor), im Formular „Eigener Drucker“ nur ohne Fokus (Return
/// bestätigt dort ein Zahlenfeld).
fn chooser_enter_free(chooser: &Chooser, focus_before: Option<Id>) -> bool {
    chooser.custom.is_none() || focus_before.is_none()
}

/// Esc im obersten Dialog (kein Menü/Aufklapper offen).
fn escape_pressed<T>(ctx: &Context, resp: &egui::ModalResponse<T>) -> bool {
    resp.is_top_modal && !resp.any_popup_open && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape))
}

fn modal(id: &str) -> Modal {
    Modal::new(Id::new(id)).backdrop_color(Color32::from_black_alpha(100))
}

// ---------------------------------------------------------------- Auswahl (D1)

/// Höhe des Bereichs mit Liste und Skizze für eine Fensterhöhe `screen`: fest (wächst nie mit dem
/// Inhalt) und so, dass der ganze Dialog in [`MAX_SCREEN_SHARE`] des Fensters passt.
fn body_height(screen: f32) -> f32 {
    (screen * MAX_SCREEN_SHARE - CHROME_HEIGHT).clamp(BODY_MIN, BODY_MAX)
}

/// Spalte fester Größe (die Höhe hängt nie vom Inhalt des vorigen Frames ab); Inhalt scrollt.
fn fixed_column<R>(ui: &mut Ui, id: &str, size: egui::Vec2, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.allocate_ui_with_layout(size, egui::Layout::top_down(egui::Align::Min), |ui| {
        ui.set_min_size(size);
        ui.set_max_size(size);
        // `max_width`: sonst folgte die Breite (nicht scrollbare Richtung) dem Inhalt
        ScrollArea::vertical().id_salt(id).max_width(size.x).auto_shrink([false, false]).show(ui, add).inner
    })
    .inner
}

/// Inhalt der Auswahl: links Suche und Liste bzw. Formular, rechts die Skizze – beide Spalten
/// `body` hoch. Liefert `true` bei Doppelklick auf einen Eintrag (= Übernehmen).
fn chooser_body(ui: &mut Ui, config: &Config, chooser: &mut Chooser, body: f32) -> bool {
    let mut apply = false;
    if format_step_active(chooser) {
        let size = vec2(LIST_WIDTH + SEPARATOR_WIDTH + SKETCH_WIDTH, body);
        ui.allocate_ui_with_layout(size, egui::Layout::top_down(egui::Align::Min), |ui| {
            ui.set_min_size(size);
            ui.set_max_size(size);
            format_step(ui, config, chooser);
        });
        return false;
    }
    ui.horizontal_top(|ui| {
        ui.allocate_ui_with_layout(vec2(LIST_WIDTH, body), egui::Layout::top_down(egui::Align::Min), |ui| {
            ui.set_min_size(vec2(LIST_WIDTH, body));
            ui.set_max_size(vec2(LIST_WIDTH, body));
            if chooser.custom.is_some() {
                ScrollArea::vertical().id_salt("orsa_custom_scroll").max_width(LIST_WIDTH).auto_shrink([false, false]).show(ui, |ui| custom_form(ui, chooser));
            } else {
                apply = list(ui, config, chooser, body);
            }
        });
        // Trennlinie fester Höhe (ein `separator()` füllte die ganze verfügbare Höhe aus)
        let (line, _) = ui.allocate_exact_size(vec2(SEPARATOR_WIDTH, body), Sense::hover());
        ui.painter().vline(line.center().x, line.y_range(), ui.visuals().widgets.noninteractive.bg_stroke);
        fixed_column(ui, "orsa_sketch_scroll", vec2(SKETCH_WIDTH, body), |ui| sketch(ui, config, chooser));
    });
    apply
}

fn search_id() -> Id {
    Id::new("orsa_printer_search")
}

/// Abstand zwischen Listenende und „Eigener Drucker …“.
const LIST_GAP: f32 = 8.0;

/// Höhe der Liste: Spalte minus Suchfeld, „Eigener Drucker …“ (Höhe der Dialogknöpfe) und
/// Abstände – so überdeckt der Knopf nie eine Zeile.
fn list_height(body: f32, item_spacing: f32) -> f32 {
    let chrome = TEXT_FIELD_HEIGHT + 4.0 + LIST_GAP + popup::DIALOG_BUTTON_HEIGHT + 4.0 * item_spacing;
    (body - chrome).max(60.0)
}

/// Fläche der sichtbaren Liste im letzten Frame (für Tests der Anordnung).
fn list_rect_id() -> Id {
    Id::new("orsa_printer_list_rect")
}

fn list(ui: &mut Ui, config: &Config, chooser: &mut Chooser, body: f32) -> bool {
    let all = entries(config, &chooser.query);
    // Pfeiltasten bewegen sich in der Liste (vor dem Suchfeld abgefangen)
    let (down, up) = ui.input_mut(|i| {
        (i.consume_key(Modifiers::NONE, Key::ArrowDown), i.consume_key(Modifiers::NONE, Key::ArrowUp))
    });
    let mut moved = false;
    if (down || up) && !all.is_empty() {
        let pos = chooser.selected.and_then(|s| all.iter().position(|e| *e == s));
        let next = match (pos, down) {
            (None, _) => 0,
            (Some(p), true) => (p + 1).min(all.len() - 1),
            (Some(p), false) => p.saturating_sub(1),
        };
        chooser.selected = Some(all[next]);
        moved = true;
    }

    // so breit wie die Liste darunter, gut 24 pt hoch
    let search = ui.add_sized(
        vec2(LIST_WIDTH, TEXT_FIELD_HEIGHT),
        TextEdit::singleline(&mut chooser.query)
            .id(search_id())
            .hint_text(tr!("Search: model, maker or e.g. “16K”"))
            .vertical_align(egui::Align::Center)
            .min_size(vec2(LIST_WIDTH, TEXT_FIELD_HEIGHT)),
    );
    search.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, tr!("Search printer")));
    if mem::take(&mut chooser.focus_search) {
        search.request_focus();
        // Schreibmarke ans Ende (auch nach umgeleitetem Tippen)
        let mut state = egui::text_edit::TextEditState::load(ui.ctx(), search_id()).unwrap_or_default();
        let end = egui::text::CCursor::new(chooser.query.chars().count());
        state.cursor.set_char_range(Some(egui::text::CCursorRange::one(end)));
        state.store(ui.ctx(), search_id());
    }
    if chooser.query != chooser.seen_query {
        chooser.seen_query = chooser.query.clone();
        chooser.selected = entries(config, &chooser.query).first().copied();
        moved = true;
    }
    let all = entries(config, &chooser.query);

    let mut apply = false;
    ui.add_space(4.0);
    let list_size = vec2(LIST_WIDTH, list_height(body, ui.spacing().item_spacing.y));
    let list_top = ui.cursor().min;
    ui.ctx().data_mut(|d| d.insert_temp(list_rect_id(), egui::Rect::from_min_size(list_top, list_size)));
    fixed_column(ui, "orsa_printer_list", list_size, |ui| {
        if all.is_empty() {
            ui.label(RichText::new(tr!("No printer found.")).weak());
        }
        let mut section = None;
        for entry in all {
            let (kind, text, validated) = match entry {
                Entry::Own(i) => (0, config.printers[i].name.to_string(), false),
                Entry::Preset(i, j) => {
                    let (brand, p) = (DEFAULT_PRINTERS[i].0, &DEFAULT_PRINTERS[i].1[j]);
                    let kind = if p.validated { 1 } else { 2 };
                    (kind, format!("{brand} › {}", p.name), p.validated)
                }
            };
            if section != Some(kind) {
                section = Some(kind);
                let head = match kind {
                    0 => tr!("Your Printers").to_owned(),
                    1 => tr!("Tested in ORSA").to_owned(),
                    _ => format!("{} – {}", tr!("More models"), tr!("Dimensions per manufacturer, not tested")),
                };
                ui.add_space(2.0);
                ui.add(Label::new(RichText::new(head).small().weak()).wrap());
            }
            let label = if validated { format!("{CHECK} {text}") } else { format!("    {text}") };
            let selected = chooser.selected == Some(entry);
            let mut resp = ui.add(egui::Button::selectable(selected, label).min_size(vec2(LIST_WIDTH - 24.0, 0.0)));
            // Name für Bedienungshilfen ohne Symbolzeichen
            let name = if validated { format!("{text} ({})", tr!("Tested in ORSA")) } else { text.clone() };
            resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::SelectableLabel, true, selected, &name));
            resp = match kind {
                1 => resp.on_hover_text(tr!("Tested in ORSA")),
                2 => resp.on_hover_text(tr!("Dimensions per manufacturer, not tested")),
                _ => resp,
            };
            if resp.clicked() {
                chooser.selected = Some(entry);
            }
            if resp.double_clicked() {
                chooser.selected = Some(entry);
                apply = true;
            }
            if selected && moved {
                resp.scroll_to_me(None);
            }
        }
    });
    ui.add_space(LIST_GAP);
    if ui.add(egui::Button::new(tr!("Custom Printer …")).min_size(vec2(0.0, popup::DIALOG_BUTTON_HEIGHT))).clicked() {
        let base = chosen_printer(config, chooser);
        chooser.custom = Some(CustomForm::new(
            tr!("My Printer").to_owned(),
            base.as_ref().map_or([10_000, 5_000], |p| [p.resolution.x as i64, p.resolution.y as i64]),
            base.as_ref().map_or([100.0; 3], |p| p.volume.map(|x| x.raw()).into()),
            base.and_then(|p| p.format).unwrap_or(FALLBACK_FORMAT),
        ));
    }
    apply
}

/// Breite und Höhe eines Zahlenfelds im Formular („15120“, „330,24“ samt Rand).
const NUMBER_FIELD: egui::Vec2 = vec2(76.0, 24.0);
/// Höhe von Such- und Namensfeld.
const TEXT_FIELD_HEIGHT: f32 = 26.0;

/// Zahl im Format der Oberflächensprache („118.37“ → „118,37“), `decimals` höchstens; nicht
/// lesbar: `None` (Eingabe bleibt stehen und ist rot markiert).
fn normalized_number(text: &str, decimals: usize) -> Option<String> {
    let value = crate::i18n::parse_number(text)?;
    Some(if decimals == 0 {
        format!("{}", value.round() as i64)
    } else {
        crate::i18n::format_number(value, 0..=decimals)
    })
}

/// Id eines Zahlenfelds im Formular (fest, für Fokus und Tests).
fn number_field_id(what: &str, k: usize) -> Id {
    Id::new(("orsa_custom_number", what, k))
}

/// Rechtsbündiges, senkrecht mittiges Zahlenfeld fester Größe mit Namen für Bedienungshilfen.
/// Verliert es den Fokus, steht der Wert danach im Format der Oberflächensprache da.
fn number_field(ui: &mut Ui, id: Id, text: &mut String, decimals: usize, name: &str, ok: bool) -> egui::Response {
    let edit = TextEdit::singleline(text)
        .id(id)
        .horizontal_align(egui::Align::RIGHT)
        .vertical_align(egui::Align::Center)
        .min_size(NUMBER_FIELD);
    let resp = ui.add_sized(NUMBER_FIELD, edit);
    // Fokus verloren – egal wie (Tab, Return, Klick in ein anderes Feld oder daneben). Selbst
    // verfolgt: `lost_focus()` meldet ihn nicht, wenn ein später gezeichnetes Feld den Fokus per
    // Klick übernimmt.
    let had_focus_id = id.with("had_focus");
    let had_focus = ui.ctx().data(|d| d.get_temp::<bool>(had_focus_id)).unwrap_or(false);
    let has_focus = resp.has_focus();
    ui.ctx().data_mut(|d| d.insert_temp(had_focus_id, has_focus));
    if (had_focus || resp.lost_focus())
        && !has_focus
        && let Some(clean) = normalized_number(text, decimals)
    {
        *text = clean;
    }
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, name));
    if !ok {
        let red = ui.visuals().error_fg_color;
        ui.painter().rect_stroke(resp.rect.expand(1.0), 3.0, Stroke::new(1.5_f32, red), StrokeKind::Outside);
    }
    resp
}

fn custom_form(ui: &mut Ui, chooser: &mut Chooser) {
    let Some(form) = chooser.custom.as_mut() else { return };
    let check = check_custom(form.resolution(), form.size());
    let red = ui.visuals().error_fg_color;
    // volle Spaltenbreite (abzüglich Rollbalken)
    let width = ui.available_width() - 4.0;
    ui.label(RichText::new(tr!("Custom Printer")).strong());
    ui.add_space(4.0);

    ui.label(tr!("Name"));
    let name = ui.add_sized(
        vec2(width, TEXT_FIELD_HEIGHT),
        TextEdit::singleline(&mut form.name).vertical_align(egui::Align::Center).min_size(vec2(width, TEXT_FIELD_HEIGHT)),
    );
    name.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, tr!("Printer name")));
    ui.add_space(6.0);

    ui.label(tr!("Resolution"));
    ui.horizontal(|ui| {
        let names = [tr!("Resolution X (px)"), tr!("Resolution Y (px)")];
        for k in 0..2 {
            if k == 1 {
                ui.label("×");
            }
            number_field(ui, number_field_id("res", k), &mut form.res_text[k], 0, names[k], check.resolution[k]);
        }
        ui.label("px");
    });
    ui.add_space(6.0);

    ui.label(tr!("Build Volume"));
    ui.horizontal(|ui| {
        let names = [tr!("Build volume X (mm)"), tr!("Build volume Y (mm)"), tr!("Build volume Z (mm)")];
        for k in 0..3 {
            if k > 0 {
                ui.label("×");
            }
            number_field(ui, number_field_id("size", k), &mut form.size_text[k], 3, names[k], check.size[k]);
        }
        ui.label("mm");
    });
    ui.add_space(6.0);

    ui.horizontal(|ui| {
        ui.label(tr!("Pixel Size"));
        let (text, ok) = match check.pixel_um {
            Some(um) => (pixel_text(um), check.pixel),
            None => ("–".to_owned(), false),
        };
        let color = if ok { ui.visuals().text_color() } else { red };
        ui.label(RichText::new(text).color(color));
    });
    ui.add_space(6.0);

    ui.label(tr!("File Format"));
    ComboBox::from_id_salt("orsa_custom_format")
        .width(width)
        .selected_text(format!("{} ({})", form.format.name(), format_label(form.format)))
        .show_ui(ui, |ui| {
            for f in RasterFormat::ALL {
                ui.selectable_value(&mut form.format, f, format!("{} ({})", f.name(), format_label(f)));
            }
        });
    ui.add_space(4.0);
    if !(check.resolution.iter().chain(&check.size).all(|x| *x)) {
        ui.add(Label::new(RichText::new(tr!("Values must be greater than 0.")).color(red)).wrap());
    } else if !check.pixel {
        ui.add(Label::new(RichText::new(tr!("Pixels larger than 200 μm – check resolution and build volume.")).color(red)).wrap());
    }
    ui.add_space(4.0);
    if ui.button(tr!("Back to List")).clicked() {
        chooser.custom = None;
        chooser.focus_search = true;
    }
}

/// Zeile „Bezeichnung  Wert“ der Skizze; der Wert bricht um statt die Spalte zu verbreitern.
fn info_row(ui: &mut Ui, label: &str, value: &str) {
    const LABEL: f32 = 92.0;
    let width = (ui.available_width() - LABEL - 8.0).max(40.0);
    ui.horizontal_top(|ui| {
        ui.allocate_ui_with_layout(vec2(LABEL, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
            ui.set_width(LABEL);
            ui.add(Label::new(RichText::new(label).weak()).wrap());
        });
        ui.vertical(|ui| {
            ui.set_width(width);
            ui.add(Label::new(value).wrap());
        });
    });
}

/// Maßstäbliche Plattenskizze mit Maßen, Auflösung, Pixelgröße und Format.
fn sketch(ui: &mut Ui, config: &Config, chooser: &Chooser) {
    let Some(p) = chosen_printer(config, chooser) else {
        let text = if chooser.custom.is_some() {
            "–"
        } else if entries(config, &chooser.query).is_empty() {
            tr!("No printer found.")
        } else {
            tr!("Choose your printer on the left.")
        };
        ui.label(RichText::new(text).weak());
        return;
    };
    let validated = chooser.custom.is_none() && p.validated;
    let own = chooser.custom.is_some() || matches!(chooser.selected, Some(Entry::Own(_)));
    let name = match chooser.selected {
        Some(Entry::Preset(i, j)) if chooser.custom.is_none() => {
            preset_names(i, j).map(|(b, m)| format!("{b} {m}")).unwrap_or_default()
        }
        _ => p.name.to_string(),
    };
    ui.add(Label::new(RichText::new(&name).strong()).wrap());

    // Platte im Maßstab (feste Fläche, längere Seite füllt sie)
    let area = vec2(SKETCH_WIDTH - 16.0, 140.0);
    let (rect, _) = ui.allocate_exact_size(area, Sense::hover());
    let v = p.volume.map(|x| x.raw());
    if v.x > 0.0 && v.y > 0.0 {
        let scale = ((area.x - 40.0) / v.x).min((area.y - 30.0) / v.y);
        let plate = egui::Rect::from_center_size(rect.center() + vec2(8.0, 0.0), vec2(v.x, v.y) * scale);
        let visuals = ui.visuals();
        let painter = ui.painter();
        painter.rect_filled(plate, 2.0, visuals.faint_bg_color);
        painter.rect_stroke(plate, 2.0, Stroke::new(1.5_f32, visuals.widgets.inactive.fg_stroke.color), StrokeKind::Inside);
        let weak = visuals.weak_text_color();
        let font = FontId::proportional(11.0);
        painter.text(plate.center_top() - vec2(0.0, 3.0), Align2::CENTER_BOTTOM, format!("{} mm", mm(v.x)), font.clone(), weak);
        painter.text(plate.left_center() - vec2(4.0, 0.0), Align2::RIGHT_CENTER, mm(v.y), font.clone(), weak);
        painter.text(plate.center(), Align2::CENTER_CENTER, format!("{} × {} px", p.resolution.x, p.resolution.y), font, weak);
    }

    info_row(ui, tr!("Build Volume"), &size_text(&p, true));
    info_row(ui, tr!("Resolution"), &format!("{} × {} px", p.resolution.x, p.resolution.y));
    info_row(ui, tr!("Pixel Size"), &pixel_text(p.pixel_um()));
    info_row(ui, tr!("File Format"), &format_text(p.format));
    ui.add_space(4.0);
    if validated {
        ui.label(RichText::new(format!("{CHECK} {}", tr!("Tested in ORSA"))).color(crate::interface::theme::ACCENT));
    } else if !own {
        let warn = crate::interface::theme::warn_text_for(ui.visuals());
        ui.add(Label::new(RichText::new(tr!("Dimensions per manufacturer, not tested")).color(warn)).wrap());
    }
}

/// Läuft die Rückfrage „Welches Dateiformat?“ (für die aktuelle Auswahl)?
fn format_step_active(chooser: &Chooser) -> bool {
    chooser.custom.is_none() && chooser.format_pick.is_some_and(|(e, _)| chooser.selected == Some(e))
}

/// Eigener Schritt „Welches Dateiformat?“ anstelle von Liste und Skizze: alle Formate in normaler
/// Schrift, ohne Scrollen. Bestätigt wird mit „Format übernehmen“, „Zurück“ führt zur Auswahl.
fn format_step(ui: &mut Ui, config: &Config, chooser: &mut Chooser) {
    let Some((entry, mut format)) = chooser.format_pick else { return };
    let brand = match entry {
        Entry::Preset(i, _) => DEFAULT_PRINTERS[i].0,
        Entry::Own(_) => "",
    };
    let name = match entry {
        Entry::Preset(i, j) => printers::preset_key(i, j).unwrap_or_default(),
        Entry::Own(i) => config.printers.get(i).map(|p| p.name.to_string()).unwrap_or_default(),
    };
    ui.add(Label::new(RichText::new(tr!("Which file format does your printer accept?")).heading()).wrap());
    ui.add_space(4.0);
    if let Some(p) = resolve(config, entry.selection()) {
        let line = format!("{name} · {} · {} × {} px", size_text(&p, true), p.resolution.x, p.resolution.y);
        ui.add(Label::new(RichText::new(line).strong()).wrap());
    }
    ui.add(Label::new(tr!("The file format isn't known for this model. You find it in the printer's manual or in the manufacturer's slicer.")).wrap());
    ui.add_space(8.0);
    for f in printers::format_order(brand) {
        let text = format!("{} ({})", f.name(), format_label(f));
        let resp = ui.radio_value(&mut format, f, text);
        if let Some(tip) = f.tip() {
            resp.on_hover_text(tip);
        }
    }
    chooser.format_pick = Some((entry, format));
}

/// Was „Übernehmen“ als Nächstes braucht.
#[derive(Debug, PartialEq)]
enum ApplyStep {
    /// nichts (Gültiges) gewählt
    Nothing,
    /// Drucker ohne bekanntes Format: erst nach dem Format fragen (Vorauswahl nach Hersteller)
    AskFormat(Entry, RasterFormat),
    /// übernehmen (ggf. mit dem gewählten Format)
    Ready,
}

fn apply_step(config: &Config, chooser: &Chooser) -> ApplyStep {
    if let Some(form) = &chooser.custom {
        return if check_custom(form.resolution(), form.size()).ok() { ApplyStep::Ready } else { ApplyStep::Nothing };
    }
    let Some(entry) = chooser.selected else { return ApplyStep::Nothing };
    let Some(printer) = resolve(config, entry.selection()) else { return ApplyStep::Nothing };
    if printer.format.is_some() || chooser.format_pick.is_some_and(|(e, _)| e == entry) {
        return ApplyStep::Ready;
    }
    let brand = match entry {
        Entry::Preset(i, _) => DEFAULT_PRINTERS[i].0,
        Entry::Own(_) => "",
    };
    ApplyStep::AskFormat(entry, printers::format_order(brand)[0])
}

/// Gewähltes Format an der Auswahl merken (Vorlage: in der Druckerwahl der Konfiguration,
/// eigener Drucker: an ihm selbst).
fn store_format(config: &mut Config, entry: Entry, format: RasterFormat) {
    match entry {
        Entry::Preset(i, j) => {
            if let Some(key) = printers::preset_key(i, j) {
                config.printer.formats.insert(key, printers::format_key(format).to_owned());
            }
        }
        Entry::Own(i) => {
            if let Some(p) = config.printers.get_mut(i) {
                p.format = Some(format);
            }
        }
    }
}

/// „Übernehmen“: Auswahl bzw. eigenen Drucker setzen. `false`, wenn nichts (Gültiges) gewählt ist
/// oder erst noch das Format gefragt wird.
fn apply_chooser(app: &mut App, chooser: &mut Chooser) -> bool {
    match apply_step(&app.config, chooser) {
        ApplyStep::Nothing => return false,
        ApplyStep::AskFormat(entry, format) => {
            chooser.format_pick = Some((entry, format));
            return false;
        }
        ApplyStep::Ready => {}
    }
    if let Some(form) = &chooser.custom {
        let name = form.name.trim();
        let name = if name.is_empty() { tr!("Custom Printer") } else { name };
        let res = form.resolution();
        let mut printer = Printer::new("", [res[0] as u32, res[1] as u32], form.size());
        printer.name = name.to_owned().into();
        printer.format = Some(form.format);
        let index = match app.config.printers.iter().position(|p| p.name == name) {
            Some(i) => {
                app.config.printers[i] = printer;
                i
            }
            None => {
                app.config.printers.push(printer);
                app.config.printers.len() - 1
            }
        };
        switch_printer(app, SelectedPrinter::Custom(index));
        return true;
    }
    let Some(entry) = chooser.selected else { return false };
    if let Some((e, format)) = chooser.format_pick.take()
        && e == entry
    {
        store_format(&mut app.config, entry, format);
    }
    switch_printer(app, entry.selection());
    true
}

/// Getippter Text, solange ein Druckerdialog offen ist: in die Suche der Auswahl (sonst
/// verworfen) statt in den Chat hinter dem Dialog. `false`, wenn kein Dialog offen ist.
pub fn take_typing(app: &mut App, ctx: &Context) -> bool {
    let ui = &mut app.state.printer_ui;
    let welcome_open = app.config.ui.about || app.config.printer.confirmation == printers::PrinterConfirmation::Fresh;
    let any = welcome_open || ui.window.is_some() || ui.ask_slice || ui.fit_warning.is_some() || inherited_due(app);
    if !any {
        return false;
    }
    let text = chat::take_typed_text(ctx);
    let ui = &mut app.state.printer_ui;
    let chooser = ui.window.as_mut().or(ui.welcome.as_mut());
    if let Some(chooser) = chooser
        && chooser.custom.is_none()
        && !text.is_empty()
    {
        chooser.query.push_str(&text);
        chooser.focus_search = true;
    }
    true
}

fn inherited_due(app: &App) -> bool {
    app.config.printer.confirmation.wants_inherited_prompt() && !app.state.printer_ui.inherited_done
}

/// Steht eine Druckerfrage an oder ist ein Druckerdialog offen (Auswahl, Seite 2 der Begrüßung,
/// D2, D4, D5)? Die einmalige Nachfrage „Update-Hinweise“ wartet so lange.
pub(crate) fn busy(app: &App) -> bool {
    let ui = &app.state.printer_ui;
    ui.window.is_some() || ui.welcome.is_some() || ui.ask_slice || ui.fit_warning.is_some() || inherited_due(app)
}

// ---------------------------------------------------------------- Begrüßungsdialog (D1)

/// Art der Auswahl: eigenes Fenster (Abbrechen · Übernehmen) oder Seite 2 der Begrüßung
/// (Zurück · Später · Übernehmen).
#[derive(Clone, Copy, Debug, PartialEq)]
enum ChooserKind {
    Window,
    Welcome,
}

/// Knopf bzw. Taste in der Auswahl.
#[derive(Clone, Copy, Debug, PartialEq)]
enum ChooserAction {
    None,
    Apply,
    /// Abbrechen bzw. Esc (Fenster)
    Cancel,
    /// Zurück zu Seite 1 (Begrüßung)
    Back,
    /// Später bzw. Esc (Begrüßung)
    Later,
}

/// Die Auswahl als Dialog fester Größe: höchstens [`MAX_SCREEN_SHARE`] des Fensters hoch, mittig.
/// Suche, Liste, Skizze und Knöpfe sind immer zu sehen (Liste und Skizze scrollen). Liefert die
/// Aktion und die Fläche des Dialogs.
fn chooser_modal(ctx: &Context, config: &Config, chooser: &mut Chooser, kind: ChooserKind) -> (ChooserAction, egui::Rect) {
    let focus_before = ctx.memory(|m| m.focused());
    let free = chooser_enter_free(chooser, focus_before);
    let screen = ctx.content_rect();
    let body = body_height(screen.height());
    let width = LIST_WIDTH + SEPARATOR_WIDTH + SKETCH_WIDTH + 2.0 * ctx.style().spacing.item_spacing.x;
    let format_step = format_step_active(chooser);
    let id = match kind {
        ChooserKind::Window => "orsa_printer_chooser",
        ChooserKind::Welcome => "orsa_welcome_printer",
    };
    let mut action = ChooserAction::None;
    let resp = modal(id).frame(Frame::window(&ctx.style())).show(ctx, |ui| {
        ui.set_width(width);
        ui.set_max_height(screen.height() * MAX_SCREEN_SHARE);
        if kind == ChooserKind::Welcome {
            ui.label(RichText::new(tr!("Step {n} of 2").replace("{n}", "2")).weak());
            ui.heading(tr!("Which printer do you have?"));
            ui.add(Label::new(RichText::new(tr!("The printer sets the build plate and the file format. You can change it any time in the title bar.")).weak()).truncate());
        } else {
            ui.heading(tr!("Choose Printer"));
        }
        ui.add_space(6.0);
        if chooser_body(ui, config, chooser, body) {
            action = ChooserAction::Apply;
        }
        ui.add_space(8.0);
        let (mut apply, mut cancel, mut back, mut later) = (false, false, false, false);
        if format_step {
            // Schritt „Dateiformat“: Zurück führt zur Auswahl, Hauptknopf „Format übernehmen“
            let mut to_list = false;
            match kind {
                ChooserKind::Window => popup::armed_dialog_buttons(
                    ui,
                    "orsa_printer_format_buttons",
                    [
                        (tr!("Back"), "File format: back", &mut || to_list = true),
                        (tr!("Apply Format"), "File format: apply", &mut || apply = true),
                    ],
                    1,
                ),
                ChooserKind::Welcome => popup::armed_dialog_buttons(
                    ui,
                    "orsa_welcome_format_buttons",
                    [
                        (tr!("Back"), "Welcome file format: back", &mut || to_list = true),
                        (tr!("Later"), "Welcome file format: later", &mut || later = true),
                        (tr!("Apply Format"), "Welcome file format: apply", &mut || apply = true),
                    ],
                    2,
                ),
            }
            if to_list {
                chooser.format_pick = None;
                chooser.focus_search = true;
            }
        } else {
            // „Übernehmen“ erst, wenn ein Drucker markiert ist
            let can_apply = apply_step(config, chooser) != ApplyStep::Nothing;
            match kind {
                ChooserKind::Window => popup::armed_dialog_buttons_enabled(
                    ui,
                    "orsa_printer_chooser_buttons",
                    [
                        (tr!("Cancel"), "Printer choice: cancel", &mut || cancel = true),
                        (tr!("Apply"), "Printer choice: apply", &mut || apply = true),
                    ],
                    1,
                    [true, can_apply],
                ),
                ChooserKind::Welcome => popup::armed_dialog_buttons_enabled(
                    ui,
                    "orsa_welcome_printer_buttons",
                    [
                        (tr!("Back"), "Welcome: back", &mut || back = true),
                        (tr!("Later"), "Welcome: later", &mut || later = true),
                        (tr!("Apply"), "Welcome: apply", &mut || apply = true),
                    ],
                    2,
                    [true, true, can_apply],
                ),
            }
        }
        // Ausweichaktionen gehen vor (Return auf einem fokussierten Knopf löst auch Übernehmen aus)
        if cancel {
            action = ChooserAction::Cancel;
        } else if back {
            action = ChooserAction::Back;
        } else if later {
            action = ChooserAction::Later;
        } else if apply {
            action = ChooserAction::Apply;
        }
    });
    if action == ChooserAction::None && enter_pressed(ctx, free, Id::new(id)) {
        action = ChooserAction::Apply;
    }
    if escape_pressed(ctx, &resp) {
        if format_step {
            // Esc im Schritt „Dateiformat“: zurück zur Auswahl
            chooser.format_pick = None;
            action = ChooserAction::None;
        } else {
            action = match kind {
                ChooserKind::Window => ChooserAction::Cancel,
                ChooserKind::Welcome => ChooserAction::Later,
            };
        }
    }
    (action, resp.response.rect)
}

/// Ergebnis von Seite 2 der Begrüßung.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WelcomeOutcome {
    Stay,
    Back,
    Close,
}

/// Seite 2 des Begrüßungsdialogs („Welchen Drucker hast du?“) als eigener Dialog.
pub fn welcome_page(app: &mut App, ctx: &Context) -> WelcomeOutcome {
    let mut chooser = app.state.printer_ui.welcome.take().unwrap_or_else(|| Chooser::new(app));
    let (action, _) = chooser_modal(ctx, &app.config, &mut chooser, ChooserKind::Welcome);
    match action {
        ChooserAction::Back => {
            app.state.printer_ui.welcome = Some(chooser);
            WelcomeOutcome::Back
        }
        ChooserAction::Later | ChooserAction::Cancel => {
            welcome_later(app);
            WelcomeOutcome::Close
        }
        ChooserAction::Apply if apply_chooser(app, &mut chooser) => WelcomeOutcome::Close,
        _ => {
            app.state.printer_ui.welcome = Some(chooser);
            WelcomeOutcome::Stay
        }
    }
}

/// Esc auf Seite 2 bzw. im Begrüßungsdialog mit Druckerschritt: wie „Später“.
pub fn welcome_later(app: &mut App) {
    app.config.printer.confirmation = app.config.printer.confirmation.later();
    app.state.printer_ui.welcome = None;
}

// ---------------------------------------------------------------- Dialoge

/// Pro Frame (nach dem Begrüßungsdialog): Auswahlfenster und Rückfragen, höchstens einer davon.
pub fn ui(app: &mut App, ctx: &Context) {
    // während der Begrüßung nichts anderes
    if app.config.ui.about {
        return;
    }
    if app.state.printer_ui.window.is_some() {
        chooser_window(app, ctx);
    } else if app.state.printer_ui.ask_slice {
        ask_slice(app, ctx);
    } else if app.state.printer_ui.fit_warning.is_some() {
        fit_warning(app, ctx);
    } else if inherited_due(app) {
        inherited_prompt(app, ctx);
    }
}

fn chooser_window(app: &mut App, ctx: &Context) {
    let Some(mut chooser) = app.state.printer_ui.window.take() else { return };
    let (action, _) = chooser_modal(ctx, &app.config, &mut chooser, ChooserKind::Window);
    match action {
        ChooserAction::Cancel | ChooserAction::Later | ChooserAction::Back => {}
        ChooserAction::Apply if apply_chooser(app, &mut chooser) => {
            if chooser.slice_after {
                app.slice_now();
            }
        }
        _ => app.state.printer_ui.window = Some(chooser),
    }
}

/// Kleines Fenster mit Text und zwei Knöpfen (links Ausweichaktion, rechts hervorgehoben).
/// Liefert (links, rechts, Esc).
fn small_dialog(ctx: &Context, id: &str, title: &str, body: &str, left: (&str, &str), right: (&str, &str)) -> (bool, bool, bool) {
    let focus_before = ctx.memory(|m| m.focused());
    let (mut l, mut r) = (false, false);
    let resp = modal(id).frame(Frame::window(&ctx.style())).show(ctx, |ui| {
        ui.set_width(380.0);
        ui.add(Label::new(RichText::new(title).heading()).wrap());
        ui.add_space(4.0);
        ui.add(Label::new(body).wrap());
        ui.add_space(8.0);
        popup::armed_dialog_buttons(ui, (id, "buttons"), [(left.0, left.1, &mut || l = true), (right.0, right.1, &mut || r = true)], 1);
    });
    r |= enter_pressed(ctx, focus_before.is_none(), Id::new(id));
    let esc = escape_pressed(ctx, &resp);
    (l, r, esc)
}

/// D4: übernommene Konfiguration einmal bestätigen.
fn inherited_prompt(app: &mut App, ctx: &Context) {
    let cfg = &app.project.slice_config;
    let current = Printer {
        name: "".into(),
        resolution: cfg.platform_resolution,
        volume: cfg.platform_size,
        validated: false,
        format: None,
    };
    let text = if app.state.printer_ui.from_mslicer {
        tr!("Taken over from mslicer: {printer} ({size}, {format}) – is that right?")
    } else {
        tr!("Current printer: {printer} ({size}, {format}) – is that right?")
    };
    let text = text
        .replace("{printer}", &slice_config::printer_name(app))
        .replace("{size}", &size_text(&current, false))
        .replace("{format}", &format_label(output_format(app)));
    let body = tr!("ORSA uses the printer for the build plate, supports and the file format.");
    let (change, correct, esc) = small_dialog(
        ctx,
        "orsa_printer_inherited",
        &text,
        body,
        (tr!("Change …"), "Printer taken over: change"),
        (tr!("Correct"), "Printer taken over: correct"),
    );
    if correct {
        app.config.printer.confirmation = app.config.printer.confirmation.confirm();
        app.state.printer_ui.inherited_done = true;
    } else if change {
        app.state.printer_ui.inherited_done = true;
        open_chooser(app, false);
    } else if esc {
        app.config.printer.confirmation = app.config.printer.confirmation.later();
        app.state.printer_ui.inherited_done = true;
    }
}

/// D2: vor dem ersten Slicen ohne bewusste Wahl.
fn ask_slice(app: &mut App, ctx: &Context) {
    let title = tr!("Slice for {printer}?").replace("{printer}", &described_name(app));
    let body = tr!("No printer has been chosen yet. Choose yours, or slice with these values.");
    let (choose, yes, esc) = small_dialog(
        ctx,
        "orsa_printer_ask_slice",
        &title,
        &body,
        (tr!("Choose Printer …"), "Slice for: choose printer"),
        (tr!("Yes"), "Slice for: yes"),
    );
    if yes {
        app.state.printer_ui.ask_slice = false;
        app.config.printer.confirmation = app.config.printer.confirmation.confirm();
        app.slice_now();
    } else if choose {
        app.state.printer_ui.ask_slice = false;
        open_chooser(app, true);
    } else if esc {
        app.state.printer_ui.ask_slice = false;
    }
}

/// D5: Modelle passen nach dem Wechsel nicht auf die Platte.
fn fit_warning(app: &mut App, ctx: &Context) {
    let Some(warning) = app.state.printer_ui.fit_warning.as_ref() else { return };
    let title = if warning.count == 1 {
        tr!("1 model doesn't fit on {printer}").replace("{printer}", &warning.printer)
    } else {
        tr!("{n} models don't fit on {printer}")
            .replace("{n}", &warning.count.to_string())
            .replace("{printer}", &warning.printer)
    };
    let (leave, fit, esc) = small_dialog(
        ctx,
        "orsa_printer_fit",
        &title,
        tr!("“Fit” moves them onto the plate without scaling. Slice results made before stay marked as outdated."),
        (tr!("Leave as Is"), "Does not fit: leave as is"),
        (tr!("Fit"), "Does not fit: fit"),
    );
    if fit {
        app.state.printer_ui.fit_warning = None;
        let left = printers::fit_models(&mut app.project, &mut app.history);
        if left > 0 {
            let text = tr!("{n} models are too large for the plate.").replace("{n}", &left.to_string());
            app.state.chat_notes.push((text, app.history.last_step()));
        }
    } else if leave || esc {
        app.state.printer_ui.fit_warning = None;
    }
}

// ---------------------------------------------------------------- Chip (D3)

/// Chip „Drucker“ in der Titelleiste (links neben „Slicen“): neutral mit Modellname, gelb
/// „Drucker wählen“, solange nicht bestätigt. Tooltip mit allen Werten, Klick öffnet die Auswahl.
pub fn chip(app: &mut App, ui: &mut Ui) {
    let confirmed = app.config.printer.confirmation.is_confirmed();
    let selected = app.state.selected_printer;
    let full = slice_config::printer_name(app);
    let short = short_name(&app.config, selected);
    let shown = if short.chars().count() > CHIP_CHARS {
        format!("{}…", short.chars().take(CHIP_CHARS - 1).collect::<String>().trim_end())
    } else {
        short.clone()
    };
    let label = if confirmed { shown } else { tr!("Choose Printer").to_owned() };
    // gelb mit dunkler Schrift (in beiden Modi lesbar), sonst wie ein gewöhnlicher Knopf
    let mut text = RichText::new(format!("{PRINTER} {label} {CARET_DOWN}")).size(12.5);
    if !confirmed {
        text = text.color(Color32::from_rgb(40, 30, 0));
    }
    let mut button = egui::Button::new(text).min_size(vec2(0.0, 24.0));
    if !confirmed {
        button = button.fill(Color32::from_rgb(245, 200, 66)).stroke(Stroke::NONE);
    }
    let resp = ui.add(button);
    let name = if confirmed {
        tr!("Printer: {printer}").replace("{printer}", &full)
    } else {
        format!("{} ({})", tr!("Choose Printer"), tr!("Printer: {printer}").replace("{printer}", &full))
    };
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &name));
    let cfg = app.project.slice_config.clone();
    let format = output_format(app);
    let format_known = printers::selected_format(&app.config, selected).is_some();
    let resp = resp.on_hover_ui(|ui| {
        let p = Printer { name: "".into(), resolution: cfg.platform_resolution, volume: cfg.platform_size, validated: false, format: None };
        ui.label(RichText::new(&full).strong());
        egui::Grid::new("orsa_printer_chip_tip").num_columns(2).show(ui, |ui| {
            ui.label(tr!("Build Volume"));
            ui.label(size_text(&p, true));
            ui.end_row();
            ui.label(tr!("Resolution"));
            ui.label(format!("{} × {} px", p.resolution.x, p.resolution.y));
            ui.end_row();
            ui.label(tr!("Pixel Size"));
            ui.label(pixel_text(p.pixel_um()));
            ui.end_row();
            ui.label(tr!("File Format"));
            if format_known {
                ui.label(format_label(format));
            } else {
                ui.label(RichText::new(tr!("please check")).color(crate::interface::theme::warn_text_for(ui.visuals())));
            }
            ui.end_row();
        });
        if !confirmed {
            ui.label(RichText::new(tr!("Not confirmed yet – click to choose.")).color(crate::interface::theme::warn_text_for(ui.visuals())));
        }
    });
    if resp.clicked() {
        open_chooser(app, false);
    }
}

/// Name mit Platte und Format, z. B. „Standard (218,9 × 122,9 mm, .goo)“ (Rückfrage vor dem
/// Slicen, Hinweis am Slicen-Knopf).
fn described_name(app: &App) -> String {
    let cfg = &app.project.slice_config;
    let current = Printer { name: "".into(), resolution: cfg.platform_resolution, volume: cfg.platform_size, validated: false, format: None };
    format!("{} ({}, {})", slice_config::printer_name(app), size_text(&current, false), format_label(output_format(app)))
}

/// Hinweis am Slicen-Knopf, solange der Drucker nicht bestätigt ist (D2).
pub fn slice_hint(app: &App) -> Option<String> {
    (!app.config.printer.confirmation.is_confirmed())
        .then(|| tr!("With default printer {printer} – is that right?").replace("{printer}", &described_name(app)))
}

/// Hinweis an einem Slice-Ergebnis, das nicht zur aktuellen Platte passt (D5).
pub fn stale_note(app: &App) -> Option<String> {
    let op = app.slice_operation.as_ref()?;
    let guard = op.result();
    let result = guard.as_ref()?;
    let (old, cur) = (&result.config, &app.project.slice_config);
    if old.platform_resolution == cur.platform_resolution && old.platform_size == cur.platform_size {
        return None;
    }
    let before = printers::selected_printer(&app.config, old);
    let name = match before {
        SelectedPrinter::Project => {
            let v = old.platform_size.map(|x| x.raw());
            format!("{} × {} mm", mm(v.x), mm(v.y))
        }
        other => short_name(&app.config, other),
    };
    Some(tr!("Sliced for {printer} – slice again").replace("{printer}", &name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn number_texts() {
        crate::i18n::set_language(crate::i18n::Language::German);
        assert_eq!(mm(211.68), "211,7");
        assert_eq!(mm(118.37), "118,4");
        assert_eq!(mm(220.0), "220");
        assert_eq!(pixel_text([14.0, 14.0]), "14 μm");
        assert_eq!(pixel_text([14.0, 19.0]), "14 × 19 μm");
    }

    #[test]
    fn find_printer_by_name() {
        let config = Config::default();
        let saturn = printers::find_preset("Elegoo", "Saturn 4 Ultra 16K").unwrap();
        let want = Some(SelectedPrinter::Preset(saturn.0, saturn.1));
        assert_eq!(find_by_name(&config, "Elegoo Saturn 4 Ultra 16K"), want);
        assert_eq!(find_by_name(&config, "saturn 4 ultra 16k"), want);
        let mut own = config.clone();
        own.printers.push(Printer::new("Mein Drucker", [100, 100], [10.0, 10.0, 10.0]));
        assert_eq!(find_by_name(&own, "mein drucker"), Some(SelectedPrinter::Custom(0)));
        assert_eq!(find_by_name(&config, ""), None);
        assert_eq!(find_by_name(&config, "Saturn"), find_by_name(&config, "Elegoo Saturn"), "Name „Saturn“ ist eindeutig");
    }

    /// Drucker ohne bekanntes Format: „Übernehmen“ fragt erst nach dem Format (Vorauswahl nach
    /// Hersteller), danach gilt das gewählte – auch als Schlüssel nach außen.
    #[test]
    fn unknown_format_is_asked_on_apply() {
        let mut config = Config::default();
        let sonic = printers::find_preset("Phrozen", "Sonic Mini 8K").unwrap();
        let entry = Entry::Preset(sonic.0, sonic.1);
        let mut chooser = Chooser::with_selection(Some(entry));
        let step = apply_step(&config, &chooser);
        assert_eq!(step, ApplyStep::AskFormat(entry, RasterFormat::Ctb(common::slice::format::CtbFormat::Encrypted)));
        // Nutzer wählt v4
        chooser.format_pick = Some((entry, RasterFormat::Ctb(common::slice::format::CtbFormat::Legacy)));
        assert_eq!(apply_step(&config, &chooser), ApplyStep::Ready);
        store_format(&mut config, entry, chooser.format_pick.unwrap().1);
        let sel = entry.selection();
        assert_eq!(printers::selected_format(&config, sel).map(printers::format_key), Some("ctb-legacy"));
        // Skizze zeigt das gewählte Format
        assert_eq!(chosen_printer(&config, &chooser).and_then(|p| p.format).map(format_label).as_deref(), Some(".ctb (v4)"));
        // beim nächsten Mal keine Rückfrage
        assert_eq!(apply_step(&config, &Chooser::with_selection(Some(entry))), ApplyStep::Ready);

        // Elegoo ohne Format: .goo vorgewählt; Saturn 4 Ultra 16K (bekannt): keine Rückfrage
        let mars = printers::find_preset("Elegoo", "Mars").unwrap();
        let e = Entry::Preset(mars.0, mars.1);
        assert_eq!(apply_step(&config, &Chooser::with_selection(Some(e))), ApplyStep::AskFormat(e, RasterFormat::Goo));
        let saturn = printers::find_preset("Elegoo", "Saturn 4 Ultra 16K").unwrap();
        assert_eq!(apply_step(&config, &Chooser::with_selection(Some(Entry::Preset(saturn.0, saturn.1)))), ApplyStep::Ready);
        assert_eq!(apply_step(&config, &Chooser::with_selection(None)), ApplyStep::Nothing);
    }

    /// Namen aller Knoten der Bedienungshilfen aus einer AccessKit-Aktualisierung.
    fn accesskit_labels(output: &egui::FullOutput) -> Vec<String> {
        accesskit_nodes(output).into_iter().map(|(l, _)| l).collect()
    }

    /// Name und Lage (in Punkten) aller benannten Knoten.
    fn accesskit_nodes(output: &egui::FullOutput) -> Vec<(String, Option<egui::accesskit::Rect>)> {
        let Some(update) = &output.platform_output.accesskit_update else { return Vec::new() };
        (update.nodes.iter())
            .filter_map(|(_, node)| node.label().or(node.value()).map(|l| (l.to_owned(), node.bounds())))
            .collect()
    }

    /// Blocker der UX-Abnahme: Der Dialog wuchs jeden Frame. Jetzt: feste Höhe (höchstens 80 %
    /// des Fensters), ganz im Fenster, nach vielen Frames unverändert; Suche, Liste und Knöpfe
    /// stehen im AccessKit-Baum.
    #[test]
    fn chooser_dialog_has_fixed_size_and_is_accessible() {
        let config = Config::default();
        for (w, h) in [(1920.0, 1112.0), (1280.0, 720.0), (900.0, 560.0)] {
            for kind in [ChooserKind::Window, ChooserKind::Welcome] {
                let ctx = Context::default();
                ctx.enable_accesskit();
                let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(w, h));
                let mut chooser = Chooser::with_selection(None);
                let mut rects = Vec::new();
                let mut labels = Vec::new();
                let mut format_nodes = Vec::new();
                for frame in 0..160 {
                    // Suchergebnisse wechseln (Breite darf nicht dem Inhalt folgen)
                    match frame {
                        30 => chooser.query = "16k".into(),
                        55 => chooser.query = "xyz123".into(),
                        80 => chooser.query = "mars".into(),
                        100 => chooser.query = "elegoo saturn 4 ultra 16k".into(),
                        // Drucker ohne bekanntes Format: langer Text in der Skizze
                        110 => chooser.query = "sonic mini 8k".into(),
                        _ => {}
                    }
                    let input = egui::RawInput {
                        screen_rect: Some(screen),
                        time: Some(frame as f64 / 60.0),
                        ..Default::default()
                    };
                    // zuletzt der Schritt „Dateiformat“ für Sonic Mini 8K (gleiche Größe)
                    if frame == 130 {
                        let entry = chooser.selected.expect("Sonic Mini 8K markiert");
                        assert_eq!(apply_step(&config, &chooser), ApplyStep::AskFormat(entry, RasterFormat::Ctb(common::slice::format::CtbFormat::Encrypted)));
                        chooser.format_pick = Some((entry, RasterFormat::Ctb(common::slice::format::CtbFormat::Encrypted)));
                    }
                    let output = ctx.run(input, |ctx| {
                        let (_, rect) = chooser_modal(ctx, &config, &mut chooser, kind);
                        rects.push(rect);
                    });
                    if frame == 129 {
                        labels = accesskit_labels(&output);
                    }
                    if frame == 159 {
                        format_nodes = accesskit_nodes(&output);
                    }
                }
                let last = *rects.last().unwrap();
                for r in &rects[3..] {
                    assert!((r.height() - last.height()).abs() < 0.5, "{kind:?} {w}×{h}: Höhe ändert sich ({} → {})", r.height(), last.height());
                    assert!((r.width() - last.width()).abs() < 0.5, "{kind:?} {w}×{h}: Breite ändert sich ({} → {})", r.width(), last.width());
                    assert!((r.center().x - screen.center().x).abs() < 1.0, "{kind:?} {w}×{h}: nicht mittig ({r:?})");
                }
                assert!(last.height() <= h * MAX_SCREEN_SHARE + 1.0, "{kind:?} {w}×{h}: {} zu hoch", last.height());
                assert!(screen.contains_rect(last), "{kind:?} {w}×{h}: {last:?} nicht im Fenster");
                let has = |names: &[&str]| labels.iter().any(|l| names.iter().any(|n| l.contains(n)));
                assert!(has(&["Search printer", "Drucker suchen"]), "{kind:?}: Suche fehlt in {labels:?}");
                assert!(has(&["Apply", "Übernehmen"]), "{kind:?}: Übernehmen fehlt");
                assert!(has(&["Sonic Mini 8K"]), "{kind:?}: Liste fehlt");
                match kind {
                    ChooserKind::Window => assert!(has(&["Cancel", "Abbrechen"])),
                    ChooserKind::Welcome => assert!(has(&["Later", "Später"]) && has(&["Back", "Zurück"])),
                }
                // Schritt „Dateiformat“: alle Formate sichtbar im Dialog (ohne Scrollen), Knopf
                // „Format übernehmen“ und „Zurück“
                let ppp = ctx.pixels_per_point() as f64;
                for f in RasterFormat::ALL {
                    let want = format!("({})", format_label(f));
                    let node = format_nodes.iter().find(|(l, _)| l.ends_with(&want));
                    let (_, bounds) = node.unwrap_or_else(|| panic!("{kind:?} {w}×{h}: Format {want} fehlt"));
                    let b = bounds.expect("Lage");
                    assert!(b.y1 / ppp <= last.bottom() as f64 + 0.5 && b.y0 / ppp >= last.top() as f64, "{kind:?} {w}×{h}: {want} nicht im Dialog");
                }
                let fhas = |names: &[&str]| format_nodes.iter().any(|(l, _)| names.iter().any(|n| l == n));
                assert!(fhas(&["Apply Format", "Format übernehmen"]), "{kind:?}: Format übernehmen fehlt");
                assert!(fhas(&["Back", "Zurück"]), "{kind:?}: Zurück fehlt");
            }
        }
    }

    /// P1: Neue Installation – keine eigenen Drucker, nichts vorgewählt, „Übernehmen“ gesperrt,
    /// bis ein Drucker markiert ist.
    #[test]
    fn fresh_install_has_nothing_preselected() {
        let config = Config::default();
        assert!(config.printers.is_empty());
        let slice = common::slice::SliceConfig::default();
        assert!(printers::is_default_platform(&slice));
        assert_eq!(printers::selected_printer(&config, &slice), SelectedPrinter::Project, "Standard ist keine Vorlage");
        assert!(entries(&config, "").iter().all(|e| matches!(e, Entry::Preset(..))));
        let mut chooser = Chooser::with_selection(None);
        assert_eq!(apply_step(&config, &chooser), ApplyStep::Nothing, "Übernehmen gesperrt");
        let saturn = printers::find_preset("Elegoo", "Saturn 4 Ultra 16K").unwrap();
        chooser.selected = Some(Entry::Preset(saturn.0, saturn.1));
        assert_eq!(apply_step(&config, &chooser), ApplyStep::Ready);
    }

    /// Fenster `kind` (1920 × 1112) `frames` lang zeichnen; `setup` vor dem ersten Frame. Liefert
    /// die benannten Knoten der Bedienungshilfen aus dem letzten Frame.
    fn render_nodes(kind: ChooserKind, chooser: &mut Chooser, frames: usize) -> Vec<(String, egui::accesskit::Rect)> {
        let config = Config::default();
        let ctx = Context::default();
        ctx.enable_accesskit();
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(1920.0, 1112.0));
        let mut nodes = Vec::new();
        for frame in 0..frames {
            let input = egui::RawInput { screen_rect: Some(screen), time: Some(frame as f64 / 60.0), ..Default::default() };
            let output = ctx.run(input, |ctx| {
                chooser_modal(ctx, &config, chooser, kind);
            });
            nodes = accesskit_nodes(&output);
        }
        nodes.into_iter().filter_map(|(l, b)| Some((l, b?))).collect()
    }

    /// Fläche der sichtbaren Liste nach ein paar Frames.
    fn render_list_rect(kind: ChooserKind) -> egui::Rect {
        let config = Config::default();
        let ctx = Context::default();
        let mut chooser = Chooser::with_selection(None);
        for frame in 0..5 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(1920.0, 1112.0))),
                time: Some(frame as f64 / 60.0),
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                chooser_modal(ctx, &config, &mut chooser, kind);
            });
        }
        ctx.data(|d| d.get_temp(list_rect_id())).expect("Liste gezeichnet")
    }

    fn node<'a>(nodes: &'a [(String, egui::accesskit::Rect)], names: &[&str]) -> &'a egui::accesskit::Rect {
        nodes.iter().find(|(l, _)| names.contains(&l.as_str())).map(|(_, b)| b)
            .unwrap_or_else(|| panic!("{names:?} fehlt in {:?}", nodes.iter().map(|n| &n.0).collect::<Vec<_>>()))
    }

    /// P5: Felder breit genug – Suche so breit wie die Liste und mindestens 24 pt hoch; im Formular
    /// „Eigener Drucker“ das Namensfeld über die Spalte, Zahlenfelder mindestens 70 pt breit.
    #[test]
    fn fields_are_wide_enough() {
        for kind in [ChooserKind::Window, ChooserKind::Welcome] {
            let mut chooser = Chooser::with_selection(None);
            let nodes = render_nodes(kind, &mut chooser, 10);
            let search = node(&nodes, &["Search printer", "Drucker suchen"]);
            assert!(search.width() >= LIST_WIDTH as f64 - 1.0, "{kind:?}: Suche {} breit", search.width());
            assert!(search.height() >= 24.0, "{kind:?}: Suche {} hoch", search.height());
            // P9: „Eigener Drucker …“ 32 pt hoch, mindestens 8 pt unter der Liste, über den
            // Dialogknöpfen (überdeckt keine Zeile)
            let custom = node(&nodes, &["Custom Printer …", "Eigener Drucker …"]);
            assert!(custom.height() >= popup::DIALOG_BUTTON_HEIGHT as f64 - 0.5, "{kind:?}: Eigener Drucker {} hoch", custom.height());
            let list = render_list_rect(kind);
            assert!(custom.y0 - list.bottom() as f64 >= LIST_GAP as f64 - 0.5, "{kind:?}: Abstand {}", custom.y0 - list.bottom() as f64);
            let apply = node(&nodes, &["Apply", "Übernehmen"]);
            assert!(custom.y1 <= apply.y0, "{kind:?}: Eigener Drucker überlappt die Knopfreihe");

            chooser.custom = Some(CustomForm::new("Test".into(), [15120, 6230], [211.68, 118.37, 220.0], RasterFormat::Goo));
            let nodes = render_nodes(kind, &mut chooser, 10);
            let name = node(&nodes, &["Printer name", "Druckername"]);
            assert!(name.width() >= 300.0, "{kind:?}: Namensfeld {} breit", name.width());
            assert!(name.height() >= 24.0);
            for names in [
                ["Resolution X (px)", "Auflösung X (px)"],
                ["Resolution Y (px)", "Auflösung Y (px)"],
                ["Build volume X (mm)", "Bauraum X (mm)"],
                ["Build volume Y (mm)", "Bauraum Y (mm)"],
                ["Build volume Z (mm)", "Bauraum Z (mm)"],
            ] {
                let field = node(&nodes, &names);
                assert!(field.width() >= 70.0, "{kind:?}: {} {} breit", names[0], field.width());
                assert!(field.height() >= 22.0, "{kind:?}: {} {} hoch", names[0], field.height());
                // ganz in der linken Spalte (nichts abgeschnitten)
                assert!(field.x1 <= name.x1 + 1.0, "{kind:?}: {} ragt über die Spalte", names[0]);
            }
            // Werte unverändert lesbar
            let form = chooser.custom.as_ref().unwrap();
            assert_eq!(form.resolution(), [15120, 6230]);
            assert_eq!(form.size(), [211.68, 118.37, 220.0]);
        }
    }

    /// P7: Dialogknöpfe mindestens 32 pt hoch – Auswahl, Begrüßung Seite 2, Schritt „Dateiformat“
    /// und die kleinen Rückfragen (gleicher Helfer).
    #[test]
    fn dialog_buttons_are_tall() {
        let tall = |nodes: &[(String, egui::accesskit::Rect)], names: &[&str]| {
            let b = node(nodes, names);
            assert!(b.height() >= popup::DIALOG_BUTTON_HEIGHT as f64 - 0.5, "{names:?}: {} hoch", b.height());
        };
        let mut chooser = Chooser::with_selection(None);
        let nodes = render_nodes(ChooserKind::Window, &mut chooser, 5);
        tall(&nodes, &["Cancel", "Abbrechen"]);
        tall(&nodes, &["Apply", "Übernehmen"]);
        let nodes = render_nodes(ChooserKind::Welcome, &mut chooser, 5);
        for names in [["Back", "Zurück"], ["Later", "Später"], ["Apply", "Übernehmen"]] {
            tall(&nodes, &names);
        }
        let sonic = printers::find_preset("Phrozen", "Sonic Mini 8K").unwrap();
        let entry = Entry::Preset(sonic.0, sonic.1);
        chooser.selected = Some(entry);
        chooser.format_pick = Some((entry, FALLBACK_FORMAT));
        let nodes = render_nodes(ChooserKind::Window, &mut chooser, 5);
        tall(&nodes, &["Apply Format", "Format übernehmen"]);
        tall(&nodes, &["Back", "Zurück"]);

        // kleine Rückfrage (Stimmt/Ändern, Ja/Drucker wählen)
        let ctx = Context::default();
        ctx.enable_accesskit();
        let mut nodes = Vec::new();
        for frame in 0..5 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(1920.0, 1112.0))),
                time: Some(frame as f64 / 60.0),
                ..Default::default()
            };
            let output = ctx.run(input, |ctx| {
                small_dialog(ctx, "orsa_test_small", "Titel", "Text", ("Ändern …", "Test: Ändern"), ("Stimmt", "Test: Stimmt"));
            });
            nodes = accesskit_nodes(&output);
        }
        let nodes: Vec<_> = nodes.into_iter().filter_map(|(l, b)| Some((l, b?))).collect();
        tall(&nodes, &["Stimmt"]);
        tall(&nodes, &["Ändern …"]);
    }

    /// P8: Verliert ein Zahlenfeld den Fokus, steht der Wert im Format der Oberflächensprache da
    /// („118.37“ → „118,37“); P6: Text senkrecht mittig im Feld.
    #[test]
    fn number_fields_reformat_on_blur_and_center_text() {
        crate::i18n::set_language(crate::i18n::Language::German);
        assert_eq!(normalized_number("118.37", 3).as_deref(), Some("118,37"));
        assert_eq!(normalized_number("211,68", 3).as_deref(), Some("211,68"));
        assert_eq!(normalized_number(" 15120 ", 0).as_deref(), Some("15120"));
        assert_eq!(normalized_number("abc", 3), None);

        let config = Config::default();
        let ctx = Context::default();
        ctx.enable_accesskit();
        let mut chooser = Chooser::with_selection(None);
        let mut form = CustomForm::new("Test".into(), [15120, 6230], [211.68, 118.37, 220.0], RasterFormat::Goo);
        form.size_text[1] = "118.37".into();
        chooser.custom = Some(form);
        let field = number_field_id("size", 1);
        let run = |frame: usize, chooser: &mut Chooser, events: Vec<egui::Event>| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, vec2(1920.0, 1112.0))),
                time: Some(frame as f64 / 60.0),
                events,
                ..Default::default()
            };
            ctx.run(input, |ctx| {
                chooser_modal(ctx, &config, chooser, ChooserKind::Window);
            })
        };
        for frame in 0..3 {
            run(frame, &mut chooser, Vec::new());
        }
        ctx.memory_mut(|m| m.request_focus(field));
        run(3, &mut chooser, Vec::new());
        assert!(ctx.memory(|m| m.has_focus(field)));
        assert_eq!(chooser.custom.as_ref().unwrap().size_text[1], "118.37", "während der Eingabe unverändert");
        // Feld verlassen – jeder Weg muss neu formatieren
        let key = |key, pressed| egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE };
        let click = |pos: egui::Pos2| {
            vec![
                vec![egui::Event::PointerMoved(pos), egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE }],
                vec![egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE }],
            ]
        };
        let center_of = |output: &egui::FullOutput, names: &[&str]| {
            let nodes = accesskit_nodes(output);
            let b = nodes.iter().find(|(l, _)| names.contains(&l.as_str())).and_then(|(_, b)| *b).expect("Feld");
            egui::pos2(((b.x0 + b.x1) / 2.0) as f32, ((b.y0 + b.y1) / 2.0) as f32)
        };
        let z_names = ["Build volume Z (mm)", "Bauraum Z (mm)"];
        let title_names = ["Choose Printer", "Drucker wählen"];
        let mut frame = 4;
        run(frame, &mut chooser, Vec::new());
        for way in ["click", "tab", "return", "elsewhere"] {
            chooser.custom.as_mut().unwrap().size_text[1] = "118.37".into();
            ctx.memory_mut(|m| m.request_focus(field));
            frame += 1;
            let output = run(frame, &mut chooser, Vec::new());
            assert!(ctx.memory(|m| m.has_focus(field)), "{way}: Feld Y hat den Fokus");
            let steps = match way {
                "click" => click(center_of(&output, &z_names)),
                "tab" => vec![vec![key(Key::Tab, true), key(Key::Tab, false)]],
                "return" => vec![vec![key(Key::Enter, true), key(Key::Enter, false)]],
                _ => click(center_of(&output, &title_names)),
            };
            for events in steps.into_iter().chain([Vec::new(), Vec::new()]) {
                frame += 1;
                run(frame, &mut chooser, events);
            }
            assert!(!ctx.memory(|m| m.has_focus(field)), "{way}: Feld Y hat den Fokus verloren");
            if way == "click" {
                assert!(ctx.memory(|m| m.has_focus(number_field_id("size", 2))), "Klick: Feld Z hat den Fokus");
            }
            assert_eq!(chooser.custom.as_ref().unwrap().size_text[1], "118,37", "{way}");
        }
        let output = run(frame + 1, &mut chooser, Vec::new());
        // senkrecht mittig: Textzeile „15120“ in der Mitte ihres Felds
        let Some(update) = &output.platform_output.accesskit_update else { panic!("kein AccessKit") };
        let field_rect = (update.nodes.iter())
            .find(|(_, n)| n.label() == Some("Auflösung X (px)"))
            .and_then(|(_, n)| n.bounds())
            .expect("Feld Auflösung X");
        let text_rect = (update.nodes.iter())
            .find(|(_, n)| n.role() == egui::accesskit::Role::TextRun && n.value() == Some("15120"))
            .and_then(|(_, n)| n.bounds())
            .expect("Textzeile 15120");
        let (f, t) = ((field_rect.y0 + field_rect.y1) / 2.0, (text_rect.y0 + text_rect.y1) / 2.0);
        assert!((f - t).abs() <= 2.0, "Text nicht mittig: Feld {f}, Text {t}");
        assert!(text_rect.x1 >= field_rect.x1 - 8.0, "Text nicht rechtsbündig");
    }

    /// P4: ohne Auswahl „Wähle links deinen Drucker.“, „Kein Drucker gefunden.“ nur ohne Treffer.
    #[test]
    fn empty_state_text() {
        let has = |nodes: &[(String, egui::accesskit::Rect)], names: &[&str]| nodes.iter().any(|(l, _)| names.contains(&l.as_str()));
        let choose = ["Choose your printer on the left.", "Wähle links deinen Drucker."];
        let none = ["No printer found.", "Kein Drucker gefunden."];
        let mut chooser = Chooser::with_selection(None);
        let nodes = render_nodes(ChooserKind::Window, &mut chooser, 5);
        assert!(has(&nodes, &choose) && !has(&nodes, &none));
        chooser.query = "xyz123".into();
        let nodes = render_nodes(ChooserKind::Window, &mut chooser, 5);
        assert!(has(&nodes, &none) && !has(&nodes, &choose));
    }

    #[test]
    fn list_order_own_then_validated() {
        let mut config = Config::default();
        config.printers.push(Printer::new("Mein Drucker", [100, 100], [10.0, 10.0, 10.0]));
        let all = entries(&config, "");
        assert_eq!(all.first(), Some(&Entry::Own(0)));
        let first_preset = all.iter().find(|e| matches!(e, Entry::Preset(..))).unwrap();
        let Entry::Preset(i, j) = *first_preset else { unreachable!() };
        assert!(DEFAULT_PRINTERS[i].1[j].validated);
        // „16k“: eigener Drucker passt nicht, Saturn 4 Ultra 16K zuerst
        let saturn = printers::find_preset("Elegoo", "Saturn 4 Ultra 16K").unwrap();
        assert_eq!(entries(&config, "16k").first(), Some(&Entry::Preset(saturn.0, saturn.1)));
    }
}
