//! ORSA: Belichtungskalibrierung, erster Baustein (Konzept Kalibrierung K2/K2a, E3): eigener
//! Testkörper ([`body`]) und seine Anordnungen auf der Platte ([`layout`]) – Zonenreihe für die
//! Firmware-Zonen (Weg 1), Referenzdruck mit einer Belichtung und Einzelkörper (Weg 2).

pub mod body;
pub mod layout;

pub use layout::{CalibrationOverlay, Layout, LayoutKind, ZoneGrid, insert};
