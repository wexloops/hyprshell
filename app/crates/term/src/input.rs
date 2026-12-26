//! Keyboard input handling for the terminal emulator.
//!
//! This module provides [`keystroke_to_bytes`], which converts GPUI keyboard
//! events into terminal escape sequences that can be written to the PTY.
//!
//! # Key Mappings
//!
//! ## Special Keys
//!
//! | Key | Sequence | Notes |
//! |-----|----------|-------|
//! | Enter | `\r` (0x0D) | Carriage return |
//! | Escape | `\x1b` (0x1B) | ESC |
//! | Backspace | `\x7f` (0x7F) | DEL |
//! | Tab | `\t` (0x09) | Horizontal tab |
//! | Shift+Tab | `\x1b[Z` | Backtab |
//! | Space | ` ` (0x20) | Space |
//! | Ctrl+Space | `\x00` | NUL |
//!
//! ## Arrow Keys
//!
//! Arrow key sequences depend on application cursor mode:
//!
//! | Key | Normal Mode | App Cursor Mode |
//! |-----|-------------|-----------------|
//! | Up | `\x1b[A` | `\x1bOA` |
//! | Down | `\x1b[B` | `\x1bOB` |
//! | Right | `\x1b[C` | `\x1bOC` |
//! | Left | `\x1b[D` | `\x1bOD` |
//!
//! ## Navigation Keys
//!
//! | Key | Sequence |
//! |-----|----------|
//! | Home | `\x1b[H` |
//! | End | `\x1b[F` |
//! | PageUp | `\x1b[5~` |
//! | PageDown | `\x1b[6~` |
//! | Insert | `\x1b[2~` |
//! | Delete | `\x1b[3~` |
//!
//! ## Function Keys
//!
//! | Key | Sequence |
//! |-----|----------|
//! | F1-F4 | `\x1bOP` - `\x1bOS` |
//! | F5-F12 | `\x1b[15~` - `\x1b[24~` |
//!
//! ## Control Combinations
//!
//! Ctrl+A through Ctrl+Z map to ASCII control characters 0x01-0x1A:
//!
//! | Combination | Byte |
//! |-------------|------|
//! | Ctrl+A | 0x01 |
//! | Ctrl+C | 0x03 (interrupt) |
//! | Ctrl+D | 0x04 (EOF) |
//! | Ctrl+Z | 0x1A (suspend) |
//!
//! ## Alt Combinations
//!
//! Alt+key sends ESC followed by the key: `\x1b` + key
//!
//! # Terminal Mode Effects
//!
//! The [`TermMode`] flags affect key sequences:
//!
//! - **APP_CURSOR**: Changes arrow key sequences from CSI to SS3 format
//!
//! # Example
//!
//! ```
//! use gpui::Keystroke;
//! use alacritty_terminal::term::TermMode;
//! use gpui_terminal::input::keystroke_to_bytes;
//!
//! // Enter key
//! let keystroke = Keystroke::parse("enter").unwrap();
//! assert_eq!(keystroke_to_bytes(&keystroke, TermMode::empty()), Some(b"\r".to_vec()));
//!
//! // Ctrl+C (interrupt)
//! let keystroke = Keystroke::parse("ctrl-c").unwrap();
//! assert_eq!(keystroke_to_bytes(&keystroke, TermMode::empty()), Some(vec![0x03]));
//! ```

use alacritty_terminal::term::TermMode;
use gpui::Keystroke;

/// Convert a GPUI keystroke to the bytes a terminal application expects.
///
/// Follows xterm: named keys carry their modifiers as `CSI 1;m X` / `CSI n;m ~`, where
/// `m = 1 + shift + 2*alt + 4*ctrl`; Alt prefixes ESC; Ctrl maps letters to C0 codes.
/// Returns `None` for keystrokes that produce no input (bare modifiers and the like).
pub fn keystroke_to_bytes(keystroke: &Keystroke, mode: TermMode) -> Option<Vec<u8>> {
    let m = &keystroke.modifiers;
    let key = keystroke.key.as_str();
    let mods = 1 + m.shift as u8 + 2 * m.alt as u8 + 4 * m.control as u8;
    let app_cursor = mode.contains(TermMode::APP_CURSOR);
    let esc_if_alt = |mut bytes: Vec<u8>| {
        if m.alt {
            bytes.insert(0, 0x1b);
        }
        bytes
    };

    // Arrows, Home, End: a final letter, SS3 in application cursor mode, CSI 1;m with modifiers.
    let letter = match key {
        "up" => Some('A'),
        "down" => Some('B'),
        "right" => Some('C'),
        "left" => Some('D'),
        "home" => Some('H'),
        "end" => Some('F'),
        _ => None,
    };
    if let Some(c) = letter {
        return Some(if mods > 1 {
            format!("\x1b[1;{mods}{c}").into_bytes()
        } else if app_cursor {
            format!("\x1bO{c}").into_bytes()
        } else {
            format!("\x1b[{c}").into_bytes()
        });
    }

    // Keys sent as CSI n ~.
    let tilde = match key {
        "insert" => Some(2),
        "delete" => Some(3),
        "pageup" => Some(5),
        "pagedown" => Some(6),
        "f5" => Some(15),
        "f6" => Some(17),
        "f7" => Some(18),
        "f8" => Some(19),
        "f9" => Some(20),
        "f10" => Some(21),
        "f11" => Some(23),
        "f12" => Some(24),
        _ => None,
    };
    if let Some(n) = tilde {
        return Some(if mods > 1 { format!("\x1b[{n};{mods}~").into_bytes() } else { format!("\x1b[{n}~").into_bytes() });
    }

    // F1 to F4.
    let pf = match key {
        "f1" => Some('P'),
        "f2" => Some('Q'),
        "f3" => Some('R'),
        "f4" => Some('S'),
        _ => None,
    };
    if let Some(c) = pf {
        return Some(if mods > 1 { format!("\x1b[1;{mods}{c}").into_bytes() } else { format!("\x1bO{c}").into_bytes() });
    }

    match key {
        "enter" => {
            // Shift+Enter and Alt+Enter: a newline inside the line being edited (ESC CR), the
            // form Claude Code and most editors read. Ctrl+Enter: line feed.
            return Some(if m.shift || m.alt {
                b"\x1b\r".to_vec()
            } else if m.control {
                b"\n".to_vec()
            } else {
                b"\r".to_vec()
            });
        }
        "escape" => return Some(esc_if_alt(b"\x1b".to_vec())),
        // Ctrl+Backspace deletes a word (Ctrl+W), Alt+Backspace sends ESC DEL.
        "backspace" => return Some(esc_if_alt(if m.control { b"\x17".to_vec() } else { b"\x7f".to_vec() })),
        "tab" => return Some(if m.shift { b"\x1b[Z".to_vec() } else { esc_if_alt(b"\t".to_vec()) }),
        "space" => return Some(esc_if_alt(if m.control { vec![0] } else { b" ".to_vec() })),
        _ => {}
    }

    // AltGr arrives as Ctrl+Alt with a typed character: it is text.
    if m.control && m.alt {
        if let Some(text) = keystroke.key_char.as_ref().filter(|t| !t.is_empty() && !t.chars().any(char::is_control)) {
            return Some(text.as_bytes().to_vec());
        }
    }

    if m.control {
        let mut chars = key.chars();
        if let (Some(ch), None) = (chars.next(), chars.next()) {
            let code = match ch {
                'a'..='z' => Some(ch as u8 - b'a' + 1),
                'A'..='Z' => Some(ch as u8 - b'A' + 1),
                '@' | '2' => Some(0x00),
                '[' | '3' => Some(0x1b),
                '\\' | '4' => Some(0x1c),
                ']' | '5' => Some(0x1d),
                '^' | '6' => Some(0x1e),
                '_' | '/' | '7' | '-' => Some(0x1f),
                '?' | '8' => Some(0x7f),
                _ => None,
            };
            if let Some(code) = code {
                return Some(esc_if_alt(vec![code]));
            }
        }
        return None;
    }

    if m.alt {
        // Alt+key: ESC then the character as typed (Alt+Shift+f gives ESC F).
        let typed = keystroke.key_char.as_deref().filter(|t| !t.is_empty());
        let text = match typed {
            Some(t) => t.to_string(),
            None if key.chars().count() == 1 => {
                if m.shift { key.to_uppercase() } else { key.to_string() }
            }
            None => return None,
        };
        let mut bytes = vec![0x1b];
        bytes.extend_from_slice(text.as_bytes());
        return Some(bytes);
    }

    // Plain text: what the keyboard layout produced.
    if let Some(text) = keystroke.key_char.as_ref().filter(|t| !t.is_empty()) {
        return Some(text.as_bytes().to_vec());
    }
    if key.chars().count() == 1 {
        return Some(if m.shift { key.to_uppercase().into_bytes() } else { key.as_bytes().to_vec() });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_enter_key() {
        let keystroke = Keystroke::parse("enter").unwrap();
        let bytes = keystroke_to_bytes(&keystroke, TermMode::empty());
        assert_eq!(bytes, Some(b"\r".to_vec()));
    }

    #[test]
    fn test_escape_key() {
        let keystroke = Keystroke::parse("escape").unwrap();
        let bytes = keystroke_to_bytes(&keystroke, TermMode::empty());
        assert_eq!(bytes, Some(b"\x1b".to_vec()));
    }

    #[test]
    fn test_backspace_key() {
        let keystroke = Keystroke::parse("backspace").unwrap();
        let bytes = keystroke_to_bytes(&keystroke, TermMode::empty());
        assert_eq!(bytes, Some(b"\x7f".to_vec()));
    }

    #[test]
    fn test_tab_key() {
        let keystroke = Keystroke::parse("tab").unwrap();
        let bytes = keystroke_to_bytes(&keystroke, TermMode::empty());
        assert_eq!(bytes, Some(b"\t".to_vec()));
    }

    #[test]
    fn test_shift_tab() {
        let keystroke = Keystroke::parse("shift-tab").unwrap();
        let bytes = keystroke_to_bytes(&keystroke, TermMode::empty());
        assert_eq!(bytes, Some(b"\x1b[Z".to_vec()));
    }

    #[test]
    fn test_arrow_keys_normal_mode() {
        let mode = TermMode::empty();

        let up = Keystroke::parse("up").unwrap();
        assert_eq!(keystroke_to_bytes(&up, mode), Some(b"\x1b[A".to_vec()));

        let down = Keystroke::parse("down").unwrap();
        assert_eq!(keystroke_to_bytes(&down, mode), Some(b"\x1b[B".to_vec()));

        let right = Keystroke::parse("right").unwrap();
        assert_eq!(keystroke_to_bytes(&right, mode), Some(b"\x1b[C".to_vec()));

        let left = Keystroke::parse("left").unwrap();
        assert_eq!(keystroke_to_bytes(&left, mode), Some(b"\x1b[D".to_vec()));
    }

    #[test]
    fn test_arrow_keys_app_cursor_mode() {
        let mode = TermMode::APP_CURSOR;

        let up = Keystroke::parse("up").unwrap();
        assert_eq!(keystroke_to_bytes(&up, mode), Some(b"\x1bOA".to_vec()));

        let down = Keystroke::parse("down").unwrap();
        assert_eq!(keystroke_to_bytes(&down, mode), Some(b"\x1bOB".to_vec()));

        let right = Keystroke::parse("right").unwrap();
        assert_eq!(keystroke_to_bytes(&right, mode), Some(b"\x1bOC".to_vec()));

        let left = Keystroke::parse("left").unwrap();
        assert_eq!(keystroke_to_bytes(&left, mode), Some(b"\x1bOD".to_vec()));
    }

    #[test]
    fn test_navigation_keys() {
        let mode = TermMode::empty();

        let home = Keystroke::parse("home").unwrap();
        assert_eq!(keystroke_to_bytes(&home, mode), Some(b"\x1b[H".to_vec()));

        let end = Keystroke::parse("end").unwrap();
        assert_eq!(keystroke_to_bytes(&end, mode), Some(b"\x1b[F".to_vec()));

        let pageup = Keystroke::parse("pageup").unwrap();
        assert_eq!(keystroke_to_bytes(&pageup, mode), Some(b"\x1b[5~".to_vec()));

        let pagedown = Keystroke::parse("pagedown").unwrap();
        assert_eq!(
            keystroke_to_bytes(&pagedown, mode),
            Some(b"\x1b[6~".to_vec())
        );

        let insert = Keystroke::parse("insert").unwrap();
        assert_eq!(keystroke_to_bytes(&insert, mode), Some(b"\x1b[2~".to_vec()));

        let delete = Keystroke::parse("delete").unwrap();
        assert_eq!(keystroke_to_bytes(&delete, mode), Some(b"\x1b[3~".to_vec()));
    }

    #[test]
    fn test_function_keys() {
        let mode = TermMode::empty();

        let f1 = Keystroke::parse("f1").unwrap();
        assert_eq!(keystroke_to_bytes(&f1, mode), Some(b"\x1bOP".to_vec()));

        let f2 = Keystroke::parse("f2").unwrap();
        assert_eq!(keystroke_to_bytes(&f2, mode), Some(b"\x1bOQ".to_vec()));

        let f5 = Keystroke::parse("f5").unwrap();
        assert_eq!(keystroke_to_bytes(&f5, mode), Some(b"\x1b[15~".to_vec()));

        let f12 = Keystroke::parse("f12").unwrap();
        assert_eq!(keystroke_to_bytes(&f12, mode), Some(b"\x1b[24~".to_vec()));
    }

    #[test]
    fn test_ctrl_combinations() {
        let mode = TermMode::empty();

        // Ctrl+A = 0x01
        let ctrl_a = Keystroke::parse("ctrl-a").unwrap();
        assert_eq!(keystroke_to_bytes(&ctrl_a, mode), Some(vec![0x01]));

        // Ctrl+C = 0x03
        let ctrl_c = Keystroke::parse("ctrl-c").unwrap();
        assert_eq!(keystroke_to_bytes(&ctrl_c, mode), Some(vec![0x03]));

        // Ctrl+Z = 0x1a
        let ctrl_z = Keystroke::parse("ctrl-z").unwrap();
        assert_eq!(keystroke_to_bytes(&ctrl_z, mode), Some(vec![0x1a]));

        // Ctrl+Space = 0x00
        let ctrl_space = Keystroke::parse("ctrl-space").unwrap();
        assert_eq!(keystroke_to_bytes(&ctrl_space, mode), Some(vec![0x00]));
    }

    #[test]
    fn test_alt_combinations() {
        let mode = TermMode::empty();

        // Alt+a sends ESC followed by 'a'
        let alt_a = Keystroke::parse("alt-a").unwrap();
        assert_eq!(keystroke_to_bytes(&alt_a, mode), Some(b"\x1ba".to_vec()));

        // Alt+x sends ESC followed by 'x'
        let alt_x = Keystroke::parse("alt-x").unwrap();
        assert_eq!(keystroke_to_bytes(&alt_x, mode), Some(b"\x1bx".to_vec()));
    }

    #[test]
    fn test_regular_characters() {
        let mode = TermMode::empty();

        let a = Keystroke::parse("a").unwrap();
        assert_eq!(keystroke_to_bytes(&a, mode), Some(b"a".to_vec()));

        let z = Keystroke::parse("z").unwrap();
        assert_eq!(keystroke_to_bytes(&z, mode), Some(b"z".to_vec()));

        let zero = Keystroke::parse("0").unwrap();
        assert_eq!(keystroke_to_bytes(&zero, mode), Some(b"0".to_vec()));
    }

    #[test]
    fn test_space_key() {
        let mode = TermMode::empty();

        let space = Keystroke::parse("space").unwrap();
        assert_eq!(keystroke_to_bytes(&space, mode), Some(b" ".to_vec()));
    }

    #[test]
    fn test_modified_arrows() {
        let mode = TermMode::empty();
        let k = |s: &str| keystroke_to_bytes(&Keystroke::parse(s).unwrap(), mode).unwrap();
        assert_eq!(k("ctrl-left"), b"\x1b[1;5D".to_vec());
        assert_eq!(k("ctrl-right"), b"\x1b[1;5C".to_vec());
        assert_eq!(k("shift-up"), b"\x1b[1;2A".to_vec());
        assert_eq!(k("ctrl-shift-end"), b"\x1b[1;6F".to_vec());
        assert_eq!(k("ctrl-delete"), b"\x1b[3;5~".to_vec());
        assert_eq!(k("shift-f5"), b"\x1b[15;2~".to_vec());
        assert_eq!(k("ctrl-f1"), b"\x1b[1;5P".to_vec());
        // Modifiers win over application cursor mode.
        let app = keystroke_to_bytes(&Keystroke::parse("ctrl-left").unwrap(), TermMode::APP_CURSOR).unwrap();
        assert_eq!(app, b"\x1b[1;5D".to_vec());
        let home = keystroke_to_bytes(&Keystroke::parse("home").unwrap(), TermMode::APP_CURSOR).unwrap();
        assert_eq!(home, b"\x1bOH".to_vec());
    }

    #[test]
    fn test_enter_and_backspace_variants() {
        let mode = TermMode::empty();
        let k = |s: &str| keystroke_to_bytes(&Keystroke::parse(s).unwrap(), mode).unwrap();
        assert_eq!(k("shift-enter"), b"\x1b\r".to_vec());
        assert_eq!(k("alt-enter"), b"\x1b\r".to_vec());
        assert_eq!(k("ctrl-enter"), b"\n".to_vec());
        assert_eq!(k("ctrl-backspace"), b"\x17".to_vec());
        assert_eq!(k("alt-backspace"), b"\x1b\x7f".to_vec());
    }

    #[test]
    fn test_ctrl_punctuation_and_alt_ctrl() {
        let mode = TermMode::empty();
        let k = |s: &str| keystroke_to_bytes(&Keystroke::parse(s).unwrap(), mode);
        assert_eq!(k("ctrl-["), Some(vec![0x1b]));
        assert_eq!(k("ctrl-/"), Some(vec![0x1f]));
        assert_eq!(k("ctrl-alt-c"), Some(vec![0x1b, 0x03]));
        // No printable output for an unmapped Ctrl chord.
        assert_eq!(k("ctrl-."), None);
    }

    #[test]
    fn test_altgr_is_text() {
        let mut ks = Keystroke::parse("ctrl-alt-q").unwrap();
        ks.key_char = Some("@".into());
        assert_eq!(keystroke_to_bytes(&ks, TermMode::empty()), Some(b"@".to_vec()));
    }
}
