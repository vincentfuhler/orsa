//! mslicer-ai: Signalfarben (Ampel) – gemeinsam für die Statuszeichen im Chat und die
//! Ampelpunkte der Risiko-Zeilen in den Karten (`cards.rs`), damit „Rot“ überall gleich aussieht.

use egui::Color32;
use supportgen::risk::Level;

use crate::interface::theme::ACCENT;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Signal {
    Green,
    Yellow,
    Orange,
    Red,
    Blue,
    Neutral,
}

impl Signal {
    /// Ampelfarbe einer Risikostufe der Engine.
    pub(crate) fn of_level(level: Level) -> Self {
        match level {
            Level::Green => Signal::Green,
            Level::Yellow => Signal::Yellow,
            Level::Red => Signal::Red,
        }
    }
}

/// Signalfarben für Statuszeichen; als Grafik ≥ 3 : 1 gegen den Grund der Leiste und der Karten
/// in hell und dunkel (Grün/Rot wie Erfolgs-/Fehlerzeilen, Gelb wie Hinweise, Orange dazwischen).
/// Rot ist kräftig (kein Rosa) und auch als kleiner Punkt klar von Gelb zu unterscheiden.
pub(crate) fn signal_color(dark: bool, signal: Signal) -> Color32 {
    match (signal, dark) {
        (Signal::Green, true) => Color32::from_rgb(108, 186, 72),
        (Signal::Green, false) => Color32::from_rgb(46, 125, 50),
        (Signal::Yellow, true) => Color32::from_rgb(232, 200, 121),
        (Signal::Yellow, false) => Color32::from_rgb(166, 118, 0),
        (Signal::Orange, true) => Color32::from_rgb(240, 152, 72),
        (Signal::Orange, false) => Color32::from_rgb(196, 94, 0),
        // dunkel: kräftiges Rot statt Rosa, als Text noch ≥ 4,5 : 1 gegen den Kartengrund
        (Signal::Red, true) => Color32::from_rgb(255, 100, 80),
        (Signal::Red, false) => Color32::from_rgb(178, 34, 34),
        (Signal::Blue, true) => Color32::from_rgb(110, 168, 240),
        (Signal::Blue, false) => ACCENT,
        (Signal::Neutral, true) => Color32::from_rgb(170, 176, 188),
        (Signal::Neutral, false) => Color32::from_rgb(92, 100, 112),
    }
}

/// Farbton (0–360°) und Sättigung (HSV, 0–1) – nur für die Tests.
#[cfg(test)]
pub(crate) fn hue_sat(c: Color32) -> (f32, f32) {
    let [r, g, b] = [c.r(), c.g(), c.b()].map(|v| v as f32 / 255.0);
    let max = r.max(g).max(b);
    let d = max - r.min(g).min(b);
    let h = if d == 0.0 {
        0.0
    } else if max == r {
        60.0 * ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    (h, if max == 0.0 { 0.0 } else { d / max })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Rot ist kräftig (Sättigung ≥ 0,65, kein Rosa) und im Farbton klar von Gelb und Orange
    /// getrennt – hell und dunkel.
    #[test]
    fn red_is_strong_and_distinct() {
        for dark in [true, false] {
            let (red, sat) = hue_sat(signal_color(dark, Signal::Red));
            let (yellow, _) = hue_sat(signal_color(dark, Signal::Yellow));
            let (orange, _) = hue_sat(signal_color(dark, Signal::Orange));
            let dist = |a: f32, b: f32| (a - b).abs().min(360.0 - (a - b).abs());
            assert!(sat >= 0.65, "dark={dark}: Rot zu blass ({sat:.2})");
            assert!(dist(red, 0.0) <= 10.0, "dark={dark}: Rot hat Farbton {red:.0}°");
            assert!(dist(red, yellow) >= 30.0 && dist(red, orange) >= 15.0, "dark={dark}: {red:.0}° / {yellow:.0}° / {orange:.0}°");
        }
        assert_eq!(Signal::of_level(Level::Red), Signal::Red);
        assert_eq!(Signal::of_level(Level::Yellow), Signal::Yellow);
        assert_eq!(Signal::of_level(Level::Green), Signal::Green);
    }
}
