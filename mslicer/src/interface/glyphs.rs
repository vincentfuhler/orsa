//! ORSA: Schriften der Oberfläche und Zeichen, die sie nicht hat.
//!
//! ORSA lädt die egui-Standardschriften und die Phosphor-Symbole ([`font_definitions`]). Zeichen
//! außerhalb davon erscheinen als □ – eigene Texte (`tr!` samt Übersetzungen) dürfen keine
//! enthalten (Test `every_ui_text_has_glyphs`). Texte von außen (Engine, Claude) laufen durch
//! [`shown`]: bekannte Zeichen wie „→“ werden durch das passende Phosphor-Symbol ersetzt.

use std::borrow::Cow;

use egui::FontDefinitions;

/// Pfeil „→“ in einer Form, die die Schrift kann (Phosphor).
pub const ARROW_RIGHT: &str = egui_phosphor::regular::ARROW_RIGHT;

/// Umschalttaste „⇧“ und Wahltaste „⌥“ als Phosphor-Symbol (die Standardschrift hat nur „⌘“).
pub const SHIFT: &str = egui_phosphor::regular::ARROW_FAT_UP;
pub const OPTION: &str = egui_phosphor::regular::OPTION;

/// Rückschritt-Taste „⌫“ als Phosphor-Symbol (fehlt in der Standardschrift).
pub const BACKSPACE: &str = egui_phosphor::regular::BACKSPACE;

/// Setzt Symbole in einen übersetzten Text ein: `{arrow}` → Pfeil, `{shift}` → ⇧, `{option}` → ⌥,
/// `{backspace}` → ⌫ (als Phosphor-Symbol; so bleiben Schlüssel und Übersetzung im Katalog
/// darstellbar).
pub fn symbols(text: &str) -> String {
    text.replace("{arrow}", ARROW_RIGHT).replace("{shift}", SHIFT).replace("{option}", OPTION).replace("{backspace}", BACKSPACE)
}

/// Schriften von ORSA: egui-Standard (Ubuntu, Emoji) plus Phosphor-Symbole.
pub fn font_definitions() -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);
    fonts
}

/// Ersatz aus Phosphor für ein Zeichen, das die Standardschrift nicht hat (Pfeile, Haken).
pub fn substitute(c: char) -> Option<char> {
    use egui_phosphor::regular as ph;
    let s = match c {
        '→' | '⟶' | '➔' | '➜' | '➝' => ph::ARROW_RIGHT,
        '←' | '⟵' => ph::ARROW_LEFT,
        '↑' => ph::ARROW_UP,
        '↓' => ph::ARROW_DOWN,
        '↔' | '⟷' => ph::ARROWS_LEFT_RIGHT,
        '⇧' => ph::ARROW_FAT_UP,
        '⌥' => ph::OPTION,
        '⇒' | '⟹' => ph::ARROW_FAT_RIGHT,
        '↻' | '⟳' => ph::ARROW_CLOCKWISE,
        '↺' | '⟲' => ph::ARROW_COUNTER_CLOCKWISE,
        '✓' | '✔' => ph::CHECK,
        '✗' | '✘' => ph::X,
        _ => return None,
    };
    s.chars().next()
}

/// Text von außen (Engine, Claude) zum Anzeigen: Zeichen mit Ersatz ([`substitute`]) ersetzt,
/// sonst unverändert.
pub fn shown(text: &str) -> Cow<'_, str> {
    if !text.chars().any(|c| substitute(c).is_some()) {
        return text.into();
    }
    text.chars().map(|c| substitute(c).unwrap_or(c)).collect::<String>().into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Context, FontId};

    /// Kontext mit den Schriften von ORSA (geladen nach dem ersten Frame).
    fn fonts_ctx() -> Context {
        let ctx = Context::default();
        ctx.set_fonts(font_definitions());
        let _ = ctx.run(egui::RawInput::default(), |_| {});
        ctx
    }

    /// Zeichen aus `texts`, die die Schrift `font` nicht kann (Text, Zeichen).
    fn missing<'a>(ctx: &Context, font: &FontId, texts: impl IntoIterator<Item = (String, String)>) -> Vec<String> {
        let mut out = Vec::new();
        ctx.fonts_mut(|f| {
            for (source, text) in texts {
                for c in text.chars().filter(|c| !c.is_whitespace() && !c.is_control()) {
                    if !f.has_glyph(font, c) {
                        out.push(format!("{source}: {c:?} (U+{:04X}) in {text:?}", c as u32));
                    }
                }
            }
        });
        out.sort();
        out.dedup();
        out
    }

    /// Risikokarten mit Beispieldaten: Becher aufrecht (Saugnapf), kopfüber (Harzfalle), flache
    /// Platte (flache Unterseite, Abzugsfläche) – mit Stützen wie in ORSA.
    fn sample_risk_maps() -> Vec<supportgen::RiskMap> {
        let cup = testmodels::cup();
        let plate = meshkit::primitives::cuboid(meshkit::V3::zeros(), meshkit::V3::new(60.0, 45.0, 3.0));
        [(cup.clone(), [0.0; 3]), (cup, [180.0, 0.0, 0.0]), (plate, [0.0; 3])]
            .into_iter()
            .map(|(m, rot)| {
                let (set, report) = supportgen::generate(&m, rot, &Default::default(), &Default::default());
                supportgen::risks_full(&m, &set, &report, &Default::default())
            })
            .collect()
    }

    /// U1: Jeder Text, den ORSA zeigt, hat in den geladenen Schriften (egui-Standard + Phosphor)
    /// eine Glyphe – kein □. Geprüft: alle `tr!`-Texte und die deutschen Kataloge (Schlüssel und
    /// Übersetzung), die Vorher/Nachher-Texte der Löcher (ORSA und Engine, wie angezeigt) und die
    /// Texte der Risikokarte (`summary_levels_de`, Tag, Stufen) mit Beispieldaten.
    #[test]
    fn every_ui_text_has_glyphs() {
        let ctx = fonts_ctx();
        let mut texts: Vec<(String, String)> = Vec::new();
        for (file, key) in crate::i18n::tr_literals() {
            let file = file.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
            texts.push((format!("tr! {file}"), symbols(&key)));
        }
        for (k, v) in crate::i18n::german_catalog() {
            texts.push(("de*.toml".into(), symbols(k)));
            texts.push(("de*.toml".into(), symbols(v)));
        }
        // Löcher: Vorher/Nachher und Rückmeldung (ORSA setzt sie aus den Feldern zusammen)
        for e in crate::interface::holes::sample_effects() {
            let [(a, _), (b, _)] = crate::interface::holes::effect_parts(&e);
            texts.push(("holes::effects".into(), format!("{a} {ARROW_RIGHT} {b}")));
            texts.push(("holes::effects".into(), crate::interface::holes::fixed_text(&e)));
            texts.push(("holes::effects (Engine)".into(), shown(&e.preview_text).into_owned()));
            texts.push(("holes::effects (Engine)".into(), shown(&e.result_text).into_owned()));
        }
        // Risikokarte: Zeilen, Tag, Stufen
        let maps = sample_risk_maps();
        assert!(maps.iter().map(|m| m.zones.len()).sum::<usize>() >= 3, "Beispieldaten ohne Risiken");
        for map in &maps {
            texts.push(("supportgen::risk tag".into(), shown(&map.tag()).into_owned()));
            texts.push(("supportgen::risk tag_in(En)".into(), shown(&map.tag_in(meshkit::Lang::En)).into_owned()));
            for (_, [a, b]) in map.summary_levels(usize::MAX, meshkit::Lang::En) {
                texts.push(("supportgen::risk summary_levels(En)".into(), shown(&a).into_owned()));
                texts.push(("supportgen::risk summary_levels(En)".into(), shown(&b).into_owned()));
            }
            for (_, [a, b]) in map.summary_levels_de(usize::MAX) {
                texts.push(("supportgen::risk summary_de".into(), shown(&a).into_owned()));
                texts.push(("supportgen::risk summary_de".into(), shown(&b).into_owned()));
            }
            for z in &map.zones {
                let [a, b] = z.plain_de();
                texts.push(("supportgen::risk plain_de".into(), shown(a).into_owned()));
                texts.push(("supportgen::risk plain_de".into(), shown(b).into_owned()));
            }
        }
        for level in [supportgen::Level::Green, supportgen::Level::Yellow, supportgen::Level::Red] {
            texts.push(("supportgen::risk Level".into(), level.label_de().to_owned()));
        }
        for c in [supportgen::risk::FLAT_UNDERSIDE_DE, supportgen::risk::SUCTION_CUP_DE, supportgen::risk::SUCTION_CUP_CLOSING_DE, supportgen::risk::CLOSED_VOID_DE] {
            texts.push(("supportgen::risk".into(), c.to_owned()));
        }
        let bad = missing(&ctx, &FontId::proportional(13.0), texts);
        assert!(bad.is_empty(), "{} Zeichen ohne Glyphe:\n{}", bad.len(), bad.join("\n"));
    }

    /// Ersatzzeichen gibt es in der Schrift; der Pfeil der Engine wird ersetzt, anderes bleibt.
    #[test]
    fn substitutes_are_in_the_font() {
        let ctx = fonts_ctx();
        let font = FontId::proportional(13.0);
        let all = "→⟶➔➜➝←⟵↑↓↔⟷⇧⌥⇒⟹↻⟳↺⟲✓✔✗✘";
        ctx.fonts_mut(|f| {
            for c in all.chars() {
                let s = substitute(c).expect("Ersatz");
                assert!(f.has_glyph(&font, s), "{c}");
            }
        });
        assert_eq!(shown("Saugnapf 313 mm² → keine"), format!("Saugnapf 313 mm² {ARROW_RIGHT} keine"));
        assert!(matches!(shown("Harzfalle – kippen"), Cow::Borrowed(_)));
        assert_eq!(symbols("Vorher {arrow} nachher"), format!("Vorher {ARROW_RIGHT} nachher"));
    }
}
