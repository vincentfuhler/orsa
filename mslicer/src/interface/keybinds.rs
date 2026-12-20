use egui::{Context, Event, Key, KeyboardShortcut, ModifierNames, Modifiers, Ui};
use serde::{Deserialize, Serialize};

use crate::interface::components::grid;

macro_rules! keybinds {
    ($(($field:ident, $keybind:ident, $name:expr) => ($modif:expr, $key:expr)),*) => {
        #[derive(Clone, Serialize, Deserialize)]
        #[serde(default)]
        pub struct Keybinds {
            #[serde(skip)]
            editing: Option<Keybind>,

            $($field: KeyboardShortcut),*
        }

        #[derive(Clone, Copy, PartialEq, Eq)]
        pub enum Keybind {
            $($keybind),*
        }

        impl Keybinds {
            pub fn get(&self, key: Keybind) -> KeyboardShortcut {
                match key {
                    $(Keybind::$keybind => self.$field),*
                }
            }

            pub fn get_mut(&mut self, key: Keybind) -> &mut KeyboardShortcut {
                match key {
                    $(Keybind::$keybind => &mut self.$field),*
                }
            }
        }

        impl Keybind {
            pub const ALL: &[Keybind] = &[$(Keybind::$keybind),*];

            pub fn name(&self) -> &str {
                match self {
                    $(Self::$keybind => $name),*
                }
            }
        }

        impl Default for Keybinds {
            fn default() -> Self {
                Self {
                    editing: None,

                    $($field: KeyboardShortcut::new($modif, $key)),*
                }
            }
        }

    };
}

const COMMAND_SHIFT: Modifiers = Modifiers::COMMAND.plus(Modifiers::SHIFT);
const COMMAND_ALT: Modifiers = Modifiers::COMMAND.plus(Modifiers::ALT);

// ORSA: Buchstaben, Ziffern und Satzzeichen ohne ⌘/Strg gehören dem Chat (getippter Text landet
// im Eingabefeld, siehe `chat::redirect_typing`). Alles, was das Projekt ändert, braucht daher
// einen Modifier; Umbenennen liegt auf F2 (tippt nichts).
keybinds![
    (pointer, Pointer, tr!("Pointer")) => (Modifiers::COMMAND, Key::Num1),
    (support, Support, tr!("Support")) => (Modifiers::COMMAND, Key::Num2),
    (orient, Orient, tr!("Orient")) => (Modifiers::COMMAND, Key::Num3),
    (hole_tool, HoleTool, tr!("Place Hole")) => (Modifiers::COMMAND, Key::Num4),

    (delete, Delete, tr!("Delete")) => (Modifiers::COMMAND, Key::Backspace),
    (collect, Collect, tr!("Collect")) => (Modifiers::COMMAND, Key::G),
    (duplicate, Duplicate, tr!("Duplicate")) => (Modifiers::COMMAND, Key::D),
    (rename, Rename, tr!("Rename")) => (Modifiers::NONE, Key::F2),
    (hide, Hide, tr!("Hide")) => (COMMAND_SHIFT, Key::H),
    (select, Select, tr!("Select")) => (COMMAND_ALT, Key::A),
    (align, Align, tr!("Align")) => (COMMAND_SHIFT, Key::P),
    (split, Split, tr!("Split")) => (COMMAND_SHIFT, Key::F),

    (import_model, ImportModel, tr!("Import Model")) => (Modifiers::COMMAND, Key::I),
    (import_sliced, ImportSliced, tr!("Import Sliced")) => (COMMAND_SHIFT, Key::I),
    (load_teapot, LoadTeapot, tr!("Load Teapot")) => (Modifiers::COMMAND, Key::T),
    (save_project, SaveProject, tr!("Save Project")) => (Modifiers::COMMAND, Key::S),
    (save_as_project, SaveAsProject, tr!("Save As Project")) => (COMMAND_SHIFT, Key::S),
    (new_project, NewProject, tr!("New Project")) => (Modifiers::COMMAND, Key::N),
    (load_project, LoadProject, tr!("Load Project")) => (Modifiers::COMMAND, Key::O),
    (quit, Quit, tr!("Quit")) => (Modifiers::COMMAND, Key::Q),
    (slice, Slice, tr!("Slice")) => (Modifiers::COMMAND, Key::R),
    (undo, Undo, tr!("Undo")) => (Modifiers::COMMAND, Key::Z),
    (redo, Redo, tr!("Redo")) => (Modifiers::COMMAND, Key::Y),
    (layout, Layout, tr!("Layout")) => (Modifiers::COMMAND, Key::L),
    (select_all, SelectAll, tr!("Select All")) => (Modifiers::COMMAND, Key::A),
    (select_none, SelectNone, tr!("Select None")) => (COMMAND_SHIFT, Key::D)
];

/// ORSA: Taste, die ohne ⌘/Strg Text erzeugt (Leertaste, Satzzeichen, Ziffern, Buchstaben).
pub fn is_text_key(key: Key) -> bool {
    key == Key::Space || (Key::Colon..=Key::Z).contains(&key)
}

/// ORSA: ⌘ (macOS) bzw. Strg gedrückt – dann erzeugt eine Taste keinen Text.
pub fn has_command(modifiers: &Modifiers) -> bool {
    modifiers.command || modifiers.ctrl || modifiers.mac_cmd
}

/// ORSA: Text für fest genannte ⌘-Kürzel in Tooltips und Karten: „⌘R“ auf macOS, sonst „Ctrl+R“.
pub fn command_label(key: &str) -> String {
    if cfg!(target_os = "macos") { format!("⌘{key}") } else { format!("Ctrl+{key}") }
}

/// ORSA: Kürzel, das mit dem Tippen in den Chat kollidiert (Texttaste ohne ⌘/Strg).
pub fn types_text(shortcut: &KeyboardShortcut) -> bool {
    is_text_key(shortcut.logical_key) && !has_command(&shortcut.modifiers)
}

impl Keybinds {
    /// Löst das Kürzel aus, falls gedrückt (und kein Textfeld den Fokus hat). Modifier müssen
    /// genau passen: ⌘D (Duplizieren) reagiert nicht auf ⌘⇧D (Auswahl aufheben), ⌘S nicht auf
    /// ⌘⇧S.
    pub fn consume(&self, ctx: &Context, key: Keybind) -> bool {
        let shortcut = self.get(key);
        !ctx.wants_keyboard_input() && consume_exact(ctx, &shortcut)
    }

    /// Kürzel als Text für Menüs und Tooltips (z. B. „⌘D“).
    pub fn text(&self, ctx: &Context, key: Keybind) -> String {
        ctx.format_shortcut(&self.get(key))
    }

    /// Wird gerade ein Kürzel neu belegt (Einstellungen)?
    pub fn is_editing(&self) -> bool {
        self.editing.is_some()
    }

    /// ORSA: Belegungen, die mit dem Tippen in den Chat kollidieren (z. B. „D“ = Löschen aus
    /// älteren Versionen), auf die neuen Standards zurücksetzen. `true`, wenn sich etwas geändert
    /// hat.
    pub fn migrate_text_keys(&mut self) -> bool {
        let defaults = Self::default();
        let mut changed = false;
        for &key in Keybind::ALL {
            if types_text(&self.get(key)) {
                *self.get_mut(key) = defaults.get(key);
                changed = true;
            }
        }
        changed
    }

    pub fn update(&mut self, ctx: &Context) {
        let Some(editing) = self.editing else { return };

        ctx.input_mut(|i| {
            for (idx, event) in i.events.iter().enumerate() {
                if let Event::Key {
                    key,
                    modifiers,
                    pressed: true,
                    ..
                } = event
                {
                    // Esc bricht ab; Texttasten ohne ⌘/Strg sind dem Chat vorbehalten
                    if *key == Key::Escape {
                        self.editing = None;
                    } else if is_text_key(*key) && !has_command(modifiers) {
                        continue;
                    } else {
                        *self.get_mut(editing) = KeyboardShortcut::new(*modifiers, *key);
                        self.editing = None;
                    }
                    i.events.remove(idx);
                    break;
                }
            }
            // getippter Text gehört nicht in den Chat, solange belegt wird
            i.events.retain(|e| !matches!(e, Event::Text(_)));
        });
    }

    fn shortcut_row(&mut self, ui: &mut Ui, name: &str, key: Keybind) {
        ui.label(name);
        ui.horizontal(|ui| {
            let shortcut = self.get(key);
            if self.editing == Some(key) {
                if ui
                    .button("…")
                    .highlight()
                    .on_hover_text(tr!("Press a shortcut with ⌘ or Ctrl (Esc cancels)"))
                    .clicked()
                {
                    self.editing = None;
                }
            } else {
                if ui
                    .button(shortcut.format(&ModifierNames::NAMES, cfg!(target_os = "macos")))
                    .clicked()
                {
                    self.editing = Some(key);
                }
            };

            ui.take_available_width();
        });
        ui.end_row();
    }

    fn shortcut_section(&mut self, ui: &mut Ui, name: &str, binds: &[Keybind]) {
        ui.collapsing(name, |ui| {
            grid(name).show(ui, |ui| {
                for bind in binds {
                    self.shortcut_row(ui, bind.name(), *bind);
                }
            });
        });
    }

    #[rustfmt::skip]
    pub fn ui(&mut self, ui: &mut Ui) {
        use Keybind::*;

        self.shortcut_section(ui, tr!("General"), &[ImportModel, ImportSliced,
            LoadTeapot, SaveProject, SaveAsProject, NewProject, LoadProject,
            Quit, Slice, Undo, Redo, Layout, SelectAll, SelectNone]);
        self.shortcut_section(ui, tr!("Tools"), &[Pointer, Support, Orient, HoleTool]);
        self.shortcut_section(ui, tr!("Selection"), &[Delete, Collect, Duplicate,
            Rename, Hide, Select, Align, Split]);
    }
}

/// Wie `InputState::consume_shortcut`, aber mit genau passenden Modifiern.
fn consume_exact(ctx: &Context, shortcut: &KeyboardShortcut) -> bool {
    ctx.input_mut(|i| {
        let mut found = false;
        i.events.retain(|event| {
            let hit = matches!(
                event,
                Event::Key { key, modifiers, pressed: true, .. }
                if *key == shortcut.logical_key && modifiers.matches_exact(shortcut.modifiers)
            );
            found |= hit;
            !hit
        });
        found
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Kein Standard-Kürzel kollidiert mit dem Tippen; keine zwei Aktionen teilen sich eines.
    #[test]
    fn defaults_need_modifier_and_are_unique() {
        let kb = Keybinds::default();
        for &a in Keybind::ALL {
            assert!(!types_text(&kb.get(a)), "{} tippt Text", a.name());
            for &b in Keybind::ALL {
                if a != b {
                    assert!(kb.get(a) != kb.get(b), "{} = {}", a.name(), b.name());
                }
            }
        }
        // destruktiv nur mit ⌘
        for key in [Keybind::Delete, Keybind::Duplicate, Keybind::Split] {
            assert!(has_command(&kb.get(key).modifiers));
        }
    }

    #[test]
    fn old_letter_binds_migrate_once() {
        let mut kb = Keybinds::default();
        *kb.get_mut(Keybind::Delete) = KeyboardShortcut::new(Modifiers::NONE, Key::D);
        *kb.get_mut(Keybind::Split) = KeyboardShortcut::new(Modifiers::SHIFT, Key::F);
        *kb.get_mut(Keybind::Pointer) = KeyboardShortcut::new(Modifiers::NONE, Key::Num1);
        // eigene Belegung mit ⌘ bleibt
        *kb.get_mut(Keybind::Hide) = KeyboardShortcut::new(Modifiers::COMMAND, Key::K);
        assert!(kb.migrate_text_keys());
        let def = Keybinds::default();
        assert!(kb.get(Keybind::Delete) == def.get(Keybind::Delete));
        assert!(kb.get(Keybind::Split) == def.get(Keybind::Split));
        assert!(kb.get(Keybind::Pointer) == def.get(Keybind::Pointer));
        assert!(kb.get(Keybind::Hide) == KeyboardShortcut::new(Modifiers::COMMAND, Key::K));
        assert!(!kb.migrate_text_keys());
    }
}
