//! Clipboard and invisible-mode hotkeys registered on the main HWND.
use vnotch_core::platform::{is_os_reserved_hotkey, parse_hotkey_modifiers_utf8};
use vnotch_rust::sys::m04::win32_misc::{register_hotkey, unregister_hotkey};

const ID: i32 = 0x564f;
const INVISIBLE: Gesture = Gesture {
    id: 0x5650,
    modifiers: 7,
    key: 0x49,
};
const NO_REPEAT: u32 = 0x4000;
const INVALID: &str = "clipboard.invalidHotkey";
const CONFLICT: &str = "clipboard.hotkeyConflict";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipboard_shortcuts_match_wpf_key_names_and_reserved_combinations() {
        for (input, modifiers, key) in [
            (" Ctrl + Alt + v ", 3, 0x56),
            ("ALT+F24", 1, 0x87),
            ("Ctrl+shift+NumPad9", 6, 0x69),
            ("Ctrl+D0", 2, 0x30),
            ("Ctrl+1", 2, 3),
            ("Ctrl+OemSemicolon", 2, 0xba),
            ("Ctrl+PageUp", 2, 0x21),
            ("alt+Prior", 1, 0x21),
            ("Win+MediaPlayPause", 8, 0xb3),
        ] {
            assert_eq!(
                parse(input),
                Ok(Some(Gesture {
                    id: ID,
                    modifiers,
                    key
                })),
                "{input}"
            );
        }
        for value in [
            "Ctrl+Ctrl+V",
            "Shift+V",
            "Ctrl+F25",
            "Alt+F01",
            "Win+None",
            "Alt+4",
            "Ctrl+NumPad10",
            "Ctrl+英",
            "V",
        ] {
            assert_eq!(parse(value), Err(INVALID), "{value}");
        }
        assert_eq!(parse("  "), Ok(None));
        for value in [
            "Win+V",
            "Win+Shift+S",
            "Win+Tab",
            "Win+PrintScreen",
            "Win+Snapshot",
        ] {
            assert_eq!(parse(value), Err("clipboard.hotkeyOsReserved"));
        }
    }

    #[test]
    fn invisible_shortcut_is_distinct_from_clipboard_and_disabled_in_probes() {
        let mut registration = Registration::default();
        registration.configure_invisible(None);
        assert!(registration.active.is_none());
        let parameter = (0x49 << 16) | 7;
        assert!(INVISIBLE.matches(0x5650, parameter));
        assert!(!INVISIBLE.matches(0x564f, parameter));
        assert!(!INVISIBLE.matches(0x5650, parameter ^ 4));
        assert!(!INVISIBLE.matches(0x5650, parameter ^ (1 << 16)));
        assert!(!registration.matches(0x5650, parameter));
    }

    #[test]
    fn shortcut_events_match_only_the_current_binding_and_probes_never_register() {
        let mut registration = Registration::default();
        registration.configure(None, "Ctrl+Alt+V");
        assert!(registration.active.is_none());
        assert!(registration.error.is_none());
        registration.configure(None, "Win+V");
        assert_eq!(registration.error, Some("clipboard.hotkeyOsReserved"));
        registration.configure(None, "");
        assert!(registration.error.is_none());
        let gesture = parse("Ctrl+Alt+V").unwrap().unwrap();
        let event = (0x56 << 16) | 3;
        assert!(gesture.matches(0x564f, event));
        assert!(!gesture.matches(0x564e, event));
        assert!(!gesture.matches(0x564f, event ^ 1));
        assert!(!gesture.matches(0x564f, event ^ (1 << 16)));
        assert!(!registration.matches(0x564f, event));
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gesture {
    id: i32,
    modifiers: u32,
    key: u32,
}

impl Gesture {
    fn matches(self, id: usize, parameter: isize) -> bool {
        i32::try_from(id) == Ok(self.id)
            && u32::try_from(parameter) == Ok((self.key << 16) | self.modifiers)
    }
}

pub fn parse(text: &str) -> Result<Option<Gesture>, &'static str> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let parsed = parse_hotkey_modifiers_utf8(text);
    if !parsed.valid {
        return Err(INVALID);
    }
    let token = &text[parsed.key_start..parsed.key_start + parsed.key_len];
    let key = virtual_key(token).ok_or(INVALID)?;
    if is_os_reserved_hotkey(parsed.modifiers, key) {
        return Err("clipboard.hotkeyOsReserved");
    }
    Ok(Some(Gesture {
        id: ID,
        modifiers: parsed.modifiers,
        key,
    }))
}

#[derive(Default)]
pub struct Registration {
    active: Option<(i64, Gesture)>,
    pub error: Option<&'static str>,
}

impl Registration {
    pub fn configure(&mut self, hwnd: Option<i64>, text: &str) {
        let parsed = parse(text);
        self.error = parsed.as_ref().err().copied();
        self.bind(hwnd.zip(parsed.ok().flatten()), "Clipboard");
    }

    pub fn configure_invisible(&mut self, hwnd: Option<i64>) {
        self.bind(hwnd.map(|window| (window, INVISIBLE)), "Invisible mode");
    }

    fn bind(&mut self, next: Option<(i64, Gesture)>, name: &str) {
        if next == self.active {
            return;
        }
        self.release();
        if let Some((window, gesture)) = next {
            match register_hotkey(
                window,
                gesture.id,
                gesture.modifiers | NO_REPEAT,
                gesture.key,
            ) {
                Ok(()) => self.active = next,
                Err((error, code)) => {
                    self.error = (gesture.id == ID).then_some(CONFLICT);
                    crate::media::report(format_args!("{name} shortcut: {error} ({code})"));
                }
            }
        }
    }

    pub fn matches(&self, id: usize, parameter: isize) -> bool {
        self.active
            .is_some_and(|(_, gesture)| gesture.matches(id, parameter))
    }

    fn release(&mut self) {
        if let Some((window, gesture)) = self.active.take()
            && !unregister_hotkey(window, gesture.id)
        {
            crate::media::report(format_args!("Releasing shortcut {} failed", gesture.id));
        }
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        self.release();
    }
}

// Named aliases and single numeric enum tokens follow the installed WindowsBase
// Key enum. In particular, digits on the top row use D0..D9, not enum ordinals.
#[allow(
    clippy::too_many_lines,
    reason = "WPF key aliases share one virtual-key table"
)]
fn virtual_key(name: &str) -> Option<u32> {
    let normalized = name.to_ascii_lowercase();
    match normalized.as_bytes() {
        [letter @ b'a'..=b'z'] => return Some(u32::from(letter.to_ascii_uppercase())),
        [b'd', digit @ b'0'..=b'9'] => return Some(u32::from(*digit)),
        [b'n', b'u', b'm', b'p', b'a', b'd', digit @ b'0'..=b'9'] => {
            return Some(0x60 + u32::from(digit - b'0'));
        }
        [b'f', b'1'..=b'9', ..] => {
            let index = normalized[1..].parse::<u32>().ok()?;
            return (index <= 24).then(|| 0x6f + index);
        }
        _ => {}
    }
    Some(match normalized.as_str() {
        "cancel" | "1" => 3,
        "back" | "2" => 8,
        "tab" | "3" => 9,
        "clear" | "5" => 12,
        "return" | "enter" | "6" => 13,
        "pause" | "7" => 19,
        "capital" | "capslock" | "8" => 20,
        "kanamode" | "hangulmode" | "9" => 21,
        "junjamode" => 23,
        "finalmode" => 24,
        "hanjamode" | "kanjimode" => 25,
        "escape" => 27,
        "imeconvert" => 28,
        "imenonconvert" => 29,
        "imeaccept" => 30,
        "imemodechange" => 31,
        "space" => 32,
        "prior" | "pageup" => 33,
        "next" | "pagedown" => 34,
        "end" => 35,
        "home" => 36,
        "left" => 37,
        "up" => 38,
        "right" => 39,
        "down" => 40,
        "select" => 41,
        "print" => 42,
        "execute" => 43,
        "snapshot" | "printscreen" => 44,
        "insert" => 45,
        "delete" => 46,
        "help" => 47,
        "lwin" => 91,
        "rwin" => 92,
        "apps" => 93,
        "sleep" => 95,
        "multiply" => 106,
        "add" => 107,
        "separator" => 108,
        "subtract" => 109,
        "decimal" => 110,
        "divide" => 111,
        "numlock" => 144,
        "scroll" => 145,
        "leftshift" => 160,
        "rightshift" => 161,
        "leftctrl" => 162,
        "rightctrl" => 163,
        "leftalt" => 164,
        "rightalt" => 165,
        "browserback" => 166,
        "browserforward" => 167,
        "browserrefresh" => 168,
        "browserstop" => 169,
        "browsersearch" => 170,
        "browserfavorites" => 171,
        "browserhome" => 172,
        "volumemute" => 173,
        "volumedown" => 174,
        "volumeup" => 175,
        "medianexttrack" => 176,
        "mediaprevioustrack" => 177,
        "mediastop" => 178,
        "mediaplaypause" => 179,
        "launchmail" => 180,
        "selectmedia" => 181,
        "launchapplication1" => 182,
        "launchapplication2" => 183,
        "oem1" | "oemsemicolon" => 186,
        "oemplus" => 187,
        "oemcomma" => 188,
        "oemminus" => 189,
        "oemperiod" => 190,
        "oem2" | "oemquestion" => 191,
        "oem3" | "oemtilde" => 192,
        "abntc1" => 193,
        "abntc2" => 194,
        "oem4" | "oemopenbrackets" => 219,
        "oem5" | "oempipe" => 220,
        "oem6" | "oemclosebrackets" => 221,
        "oem7" | "oemquotes" => 222,
        "oem8" => 223,
        "oem102" | "oembackslash" => 226,
        "imeprocessed" => 229,
        "oemattn" | "dbealphanumeric" => 240,
        "oemfinish" | "dbekatakana" => 241,
        "oemcopy" | "dbehiragana" => 242,
        "oemauto" | "dbesbcschar" => 243,
        "oemenlw" | "dbedbcschar" => 244,
        "oembacktab" | "dberoman" => 245,
        "attn" | "dbenoroman" => 246,
        "crsel" | "dbeenterwordregistermode" => 247,
        "exsel" | "dbeenterimeconfiguremode" => 248,
        "eraseeof" | "dbeflushstring" => 249,
        "play" | "dbecodeinput" => 250,
        "zoom" | "dbenocodeinput" => 251,
        "noname" | "dbedeterminestring" => 252,
        "pa1" | "dbeenterdialogconversionmode" => 253,
        "oemclear" => 254,
        _ => return None,
    })
}
