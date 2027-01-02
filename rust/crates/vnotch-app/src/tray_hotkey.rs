use vnotch_core::platform::{is_os_reserved_hotkey, parse_hotkey_modifiers_utf8};
use vnotch_core::settings::NotchSettings;
use vnotch_rust::sys::m04::win32_misc::{register_hotkey, unregister_hotkey};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN, VK_BACK, VK_DELETE, VK_ESCAPE, VK_F4, VK_F12, VK_L,
    VK_LSHIFT, VK_LWIN, VK_MENU, VK_RMENU, VK_RWIN, VK_SHIFT, VK_SPACE, VK_TAB,
};

const ID: i32 = 0x564f;
const INVISIBLE: Gesture = Gesture {
    id: 0x5650,
    modifiers: 7,
    key: 0x49,
};
const NO_REPEAT: u32 = 0x4000;
const ALTERNATE_ID_OFFSET: i32 = 0x10;
const INVALID: &str = "clipboard.invalidHotkey";
const CONFLICT: &str = "clipboard.hotkeyConflict";
const DUPLICATE: &str = "settings.hotkey.duplicate";
const RESERVED: &str = "clipboard.hotkeyOsReserved";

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
    fn captured_shortcuts_round_trip_without_treating_digits_as_enum_values() {
        for (modifiers, key, text) in [
            (3, 0x4d, "Ctrl+Alt+M"),
            (6, 0x39, "Ctrl+Shift+D9"),
            (1, 0x69, "Alt+NumPad9"),
            (2, 0x87, "Ctrl+F24"),
            (10, 0x26, "Ctrl+Win+Up"),
            (3, 0xbb, "Ctrl+Alt+OemPlus"),
        ] {
            assert_eq!(captured_text(modifiers, key).as_deref(), Ok(text));
            let gesture = parse(text).unwrap().unwrap();
            assert_eq!((gesture.modifiers, gesture.key), (modifiers, key));
        }
        for (modifiers, key) in [(0, 0x4d), (4, 0x4d), (2, 0x11), (3, 0xff)] {
            assert_eq!(captured_text(modifiers, key), Err(INVALID));
        }
        for (modifiers, key) in [(8, 0x56), (1, 0x73), (6, 0x1b), (3, 0x2e), (2, 0x7b)] {
            assert_eq!(captured_text(modifiers, key), Err(RESERVED));
        }
    }

    #[test]
    fn recording_checks_other_actions_by_gesture_and_preserves_old_settings_on_failure() {
        let data = NotchSettings {
            clipboard_hotkey: " alt + CTRL + Prior ".into(),
            microphone_hotkey: "Ctrl+Alt+M".into(),
            ..NotchSettings::default()
        };
        let mut shortcuts = Shortcuts::default();
        shortcuts.configure(None, &data);
        for (modifiers, key) in [(3, 0x21), (7, 0x49), (1, 0x20)] {
            assert_eq!(
                shortcuts.record(None, (&data, Shortcut::Microphone), (modifiers, key)),
                Err(DUPLICATE)
            );
        }
        assert_eq!(
            shortcuts
                .record(None, (&data, Shortcut::Microphone), (3, 0x4d))
                .as_deref(),
            Ok("Ctrl+Alt+M")
        );
        assert!(shortcuts.action(0x5651, (0x4d << 16) | 3).is_none());
        let mut imported = data;
        imported.expand_hotkey = "Ctrl+Alt+PageUp".into();
        imported.collapse_hotkey = "Win+V".into();
        shortcuts.configure(None, &imported);
        assert_eq!(shortcuts.errors[Shortcut::Expand as usize], Some(DUPLICATE));
        assert_eq!(
            shortcuts.errors[Shortcut::Collapse as usize],
            Some(RESERVED)
        );
        assert_eq!(shortcuts.errors[Shortcut::Clipboard as usize], None);
    }

    #[test]
    fn a_failed_rebind_keeps_the_previous_gesture_and_rejects_stale_events() {
        let window = Some(0);
        let mut data = NotchSettings {
            microphone_hotkey: "Ctrl+Alt+Shift+F21".into(),
            ..NotchSettings::default()
        };
        let mut shortcuts = Shortcuts::default();
        shortcuts.configure(window, &data);
        let kind = Shortcut::Microphone;
        let first = (0x84 << 16) | 7;
        assert_eq!(shortcuts.action(0x5651, first), Some(kind));
        let mut other = Registration::default();
        other
            .bind(Some((
                0,
                Gesture {
                    id: 0x5670,
                    modifiers: 7,
                    key: 0x85,
                },
            )))
            .unwrap();
        assert_eq!(
            shortcuts.record(window, (&data, kind), (7, 0x85)),
            Err(CONFLICT)
        );
        assert_eq!(shortcuts.action(0x5651, first), Some(kind));
        drop(other);
        data.microphone_hotkey = shortcuts.record(window, (&data, kind), (7, 0x85)).unwrap();
        shortcuts.configure(window, &data);
        let second = (0x85 << 16) | 7;
        assert_eq!(shortcuts.action(0x5651, first), None);
        assert_eq!(shortcuts.action(0x5661, second), Some(kind));
        data.microphone_hotkey.clear();
        shortcuts.configure(window, &data);
        assert_eq!(shortcuts.action(0x5661, second), None);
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
        let mut shortcuts = Shortcuts::default();
        let mut data = NotchSettings {
            clipboard_hotkey: "Ctrl+Alt+V".into(),
            ..NotchSettings::default()
        };
        shortcuts.configure(None, &data);
        assert_eq!(shortcuts.errors, [None; 4]);
        data.clipboard_hotkey = "Win+V".into();
        shortcuts.configure(None, &data);
        assert_eq!(shortcuts.errors[0], Some(RESERVED));
        data.clipboard_hotkey.clear();
        shortcuts.configure(None, &data);
        assert_eq!(shortcuts.errors, [None; 4]);
        let gesture = parse("Ctrl+Alt+V").unwrap().unwrap();
        let event = (0x56 << 16) | 3;
        assert!(gesture.matches(0x564f, event));
        assert!(!gesture.matches(0x564e, event));
        assert!(!gesture.matches(0x564f, event ^ 1));
        assert!(!gesture.matches(0x564f, event ^ (1 << 16)));
        assert_eq!(shortcuts.action(0x564f, event), None);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Gesture {
    id: i32,
    modifiers: u32,
    key: u32,
}

impl Gesture {
    fn same_keys(self, other: Self) -> bool {
        (self.modifiers, self.key) == (other.modifiers, other.key)
    }

    fn matches(self, id: usize, parameter: isize) -> bool {
        i32::try_from(id) == Ok(self.id)
            && u32::try_from(parameter) == Ok((self.key << 16) | self.modifiers)
    }
}

fn parse(text: &str) -> Result<Option<Gesture>, &'static str> {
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
    let vk = u16::try_from(key).map_err(|_| INVALID)?;
    if is_modifier(vk) {
        return Err(INVALID);
    }
    if is_os_reserved_hotkey(parsed.modifiers, key) || system_shortcut(parsed.modifiers, vk) {
        return Err(RESERVED);
    }
    Ok(Some(Gesture {
        id: ID,
        modifiers: parsed.modifiers,
        key,
    }))
}

pub fn is_modifier(key: u16) -> bool {
    matches!(key, VK_SHIFT..=VK_MENU | VK_LWIN | VK_RWIN | VK_LSHIFT..=VK_RMENU)
}

fn system_shortcut(modifiers: u32, key: u16) -> bool {
    match key {
        VK_F12 => true,
        VK_F4 => modifiers & !MOD_SHIFT == MOD_ALT,
        VK_ESCAPE => matches!(modifiers & !MOD_SHIFT, MOD_CONTROL | MOD_ALT),
        VK_TAB => modifiers & MOD_ALT != 0,
        VK_DELETE => modifiers == (MOD_CONTROL | MOD_ALT),
        VK_L => modifiers == MOD_WIN,
        _ => false,
    }
}

const NAMED_KEYS: &[&str] = &[
    "Back",
    "Tab",
    "Clear",
    "Enter",
    "Pause",
    "CapsLock",
    "Space",
    "PageUp",
    "PageDown",
    "End",
    "Home",
    "Left",
    "Up",
    "Right",
    "Down",
    "PrintScreen",
    "Insert",
    "Delete",
    "Help",
    "Apps",
    "Multiply",
    "Add",
    "Separator",
    "Subtract",
    "Decimal",
    "Divide",
    "NumLock",
    "Scroll",
    "BrowserBack",
    "BrowserForward",
    "BrowserRefresh",
    "BrowserStop",
    "BrowserSearch",
    "BrowserFavorites",
    "BrowserHome",
    "VolumeMute",
    "VolumeDown",
    "VolumeUp",
    "MediaNextTrack",
    "MediaPreviousTrack",
    "MediaStop",
    "MediaPlayPause",
    "LaunchMail",
    "SelectMedia",
    "LaunchApplication1",
    "LaunchApplication2",
    "OemSemicolon",
    "OemPlus",
    "OemComma",
    "OemMinus",
    "OemPeriod",
    "OemQuestion",
    "OemTilde",
    "OemOpenBrackets",
    "OemPipe",
    "OemCloseBrackets",
    "OemQuotes",
    "Oem8",
    "OemBackslash",
    "Escape",
];

fn captured_text(modifiers: u32, key: u32) -> Result<String, &'static str> {
    if modifiers == 0 && (key == u32::from(VK_BACK) || key == u32::from(VK_DELETE)) {
        return Ok(String::new());
    }
    if modifiers & !(MOD_CONTROL | MOD_ALT | MOD_SHIFT | MOD_WIN) != 0 {
        return Err(INVALID);
    }
    let mut text = String::new();
    for (flag, name) in [
        (MOD_CONTROL, "Ctrl+"),
        (MOD_ALT, "Alt+"),
        (MOD_SHIFT, "Shift+"),
        (MOD_WIN, "Win+"),
    ] {
        if modifiers & flag != 0 {
            text.push_str(name);
        }
    }
    let token = match key {
        0x41..=0x5a => char::from_u32(key).ok_or(INVALID)?.to_string(),
        0x30..=0x39 => format!("D{}", key - 0x30),
        0x60..=0x69 => format!("NumPad{}", key - 0x60),
        0x70..=0x87 => format!("F{}", key - 0x6f),
        _ => NAMED_KEYS
            .iter()
            .copied()
            .find(|name| virtual_key(name) == Some(key))
            .ok_or(INVALID)?
            .to_owned(),
    };
    text.push_str(&token);
    parse(&text)?;
    Ok(text)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shortcut {
    Clipboard,
    Microphone,
    Collapse,
    Expand,
}

impl Shortcut {
    pub const ALL: [Self; 4] = [
        Self::Clipboard,
        Self::Microphone,
        Self::Collapse,
        Self::Expand,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Clipboard => "settings.clipboardHotkey",
            Self::Microphone => "settings.microphoneHotkey",
            Self::Collapse => "settings.collapseHotkey",
            Self::Expand => "settings.expandHotkey",
        }
    }

    pub fn value(self, data: &NotchSettings) -> &str {
        match self {
            Self::Clipboard => &data.clipboard_hotkey,
            Self::Microphone => &data.microphone_hotkey,
            Self::Collapse => &data.collapse_hotkey,
            Self::Expand => &data.expand_hotkey,
        }
    }

    pub fn set(self, data: &mut NotchSettings, value: String) {
        match self {
            Self::Clipboard => data.clipboard_hotkey = value,
            Self::Microphone => data.microphone_hotkey = value,
            Self::Collapse => data.collapse_hotkey = value,
            Self::Expand => data.expand_hotkey = value,
        }
    }

    fn binding(self, text: &str) -> Result<Option<Gesture>, &'static str> {
        let Some(mut gesture) = parse(text)? else {
            return Ok(None);
        };
        if gesture.same_keys(INVISIBLE)
            || (gesture.modifiers, gesture.key) == (MOD_ALT, u32::from(VK_SPACE))
        {
            return Err(DUPLICATE);
        }
        gesture.id = match self {
            Self::Clipboard => ID,
            Self::Microphone => 0x5651,
            Self::Collapse => 0x5652,
            Self::Expand => 0x5653,
        };
        Ok(Some(gesture))
    }
}

pub type Errors = [Option<&'static str>; Shortcut::ALL.len()];

#[derive(Default)]
pub struct Shortcuts {
    bindings: [Registration; Shortcut::ALL.len()],
    pub errors: Errors,
}

impl Shortcuts {
    pub fn configure(&mut self, hwnd: Option<i64>, data: &NotchSettings) {
        let mut desired = Shortcut::ALL.map(|kind| kind.binding(kind.value(data)));
        for index in 0..desired.len() {
            if let Ok(Some(candidate)) = desired[index]
                && desired[..index]
                    .iter()
                    .any(|other| matches!(other, Ok(Some(bound)) if bound.same_keys(candidate)))
            {
                desired[index] = Err(DUPLICATE);
            }
            let slot = &mut self.bindings[index];
            if !slot.current(hwnd.zip(desired[index].ok().flatten())) {
                slot.release();
            }
        }
        for (index, next) in desired.into_iter().enumerate() {
            self.errors[index] = next
                .and_then(|gesture| self.bindings[index].bind(hwnd.zip(gesture)))
                .err();
        }
    }

    pub fn record(
        &mut self,
        hwnd: Option<i64>,
        (data, kind): (&NotchSettings, Shortcut),
        (modifiers, key): (u32, u32),
    ) -> Result<String, &'static str> {
        let text = captured_text(modifiers, key)?;
        let gesture = kind.binding(&text)?;
        if let Some(candidate) = gesture && Shortcut::ALL.into_iter().any(|other| {
            kind != other
                && matches!(parse(other.value(data)), Ok(Some(bound)) if bound.same_keys(candidate))
        }) {
            return Err(DUPLICATE);
        }
        self.bindings[kind as usize].bind(hwnd.zip(gesture))?;
        self.errors[kind as usize] = None;
        Ok(text)
    }

    pub fn action(&self, id: usize, parameter: isize) -> Option<Shortcut> {
        Shortcut::ALL
            .into_iter()
            .find(|&kind| self.bindings[kind as usize].matches(id, parameter))
    }
}

#[derive(Default)]
pub struct Registration {
    active: Option<(i64, Gesture)>,
}

impl Registration {
    pub fn configure_invisible(&mut self, hwnd: Option<i64>) {
        let _ = self.bind(hwnd.map(|window| (window, INVISIBLE)));
    }

    fn current(&self, next: Option<(i64, Gesture)>) -> bool {
        match (self.active, next) {
            (Some((hwnd, active)), Some((window, gesture))) => {
                hwnd == window && active.same_keys(gesture)
            }
            (None, None) => true,
            _ => false,
        }
    }

    fn bind(&mut self, mut next: Option<(i64, Gesture)>) -> Result<(), &'static str> {
        if self.current(next) {
            return Ok(());
        }
        if let Some((window, gesture)) = &mut next {
            if self.active.is_some_and(|(_, old)| old.id == gesture.id) {
                gesture.id += ALTERNATE_ID_OFFSET;
            }
            register_hotkey(
                *window,
                gesture.id,
                gesture.modifiers | NO_REPEAT,
                gesture.key,
            )
            .map_err(|(error, code)| {
                crate::media::report(format_args!("Shortcut {}: {error} ({code})", gesture.id));
                CONFLICT
            })?;
        }
        self.release();
        self.active = next;
        Ok(())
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
