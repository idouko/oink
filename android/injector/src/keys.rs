//! USB HID Usage Page 0x07 键盘码 → Linux evdev keycode，以及 ASCII 字符 → 按键。

/// 输入子系统 Linux keycode（<linux/input-event-codes.h>）。
pub const EV_SYN: u16 = 0x00;
pub const EV_KEY: u16 = 0x01;
pub const EV_REL: u16 = 0x02;
pub const EV_ABS: u16 = 0x03;
pub const REL_X: u16 = 0x00;
pub const REL_Y: u16 = 0x01;
pub const REL_HWHEEL: u16 = 0x06;
pub const REL_WHEEL: u16 = 0x08;
pub const SYN_REPORT: u16 = 0x00;

pub const ABS_X: u16 = 0x00;
pub const ABS_Y: u16 = 0x01;
pub const ABS_MT_SLOT: u16 = 0x2f;
pub const ABS_MT_TOUCH_MAJOR: u16 = 0x30;
pub const ABS_MT_POSITION_X: u16 = 0x35;
pub const ABS_MT_POSITION_Y: u16 = 0x36;
pub const ABS_MT_TRACKING_ID: u16 = 0x39;
pub const ABS_MT_PRESSURE: u16 = 0x3a;

pub const BTN_LEFT: u16 = 0x110;
pub const BTN_RIGHT: u16 = 0x111;
pub const BTN_MIDDLE: u16 = 0x112;
pub const BTN_SIDE: u16 = 0x113;
pub const BTN_EXTRA: u16 = 0x114;
pub const BTN_TOUCH: u16 = 0x14a;

pub const KEY_ESC: u16 = 1;
pub const KEY_LEFTSHIFT: u16 = 42;
pub const KEY_BACK: u16 = 158;
pub const KEY_HOME: u16 = 102;
pub const KEY_APP_SWITCH: u16 = 580;
pub const KEY_VOLUMEUP: u16 = 115;
pub const KEY_VOLUMEDOWN: u16 = 114;

/// 所有可能通过键盘设备发出的 evdev keycode（用于 UI_SET_KEYBIT）。
pub const SUPPORTED_KEYCODES: &[u16] = &[
    1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25,
    26, 27, 28, 29, 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 40, 41, 42, 43, 44, 45, 46, 47, 48,
    49, 50, 51, 52, 53, 54, 55, 56, 57, 58, 59, 60, 61, 62, 63, 64, 65, 66, 67, 68, 69, 70, 71,
    72, 73, 74, 75, 76, 77, 78, 79, 80, 81, 82, 83, 84, 85, 86, 87, 88, 89, 90, 91, 92, 93, 94,
    95, 96, 97, 98, 99, 100, 101, 102, 103, 104, 105, 106, 107, 108, 109, 110, 111, 112, 113,
    114, 115, 116, 117, 118, 119, 120, 121, 122, 123, 124, 125, 126, 127, 128, 129, 130, 131,
    132, 133, 134, 135, 136, 137, 138, 139, 183, 184, 185, 186, 187, 188, 189, 190, 191, 192,
    193, 194, 580,
];

/// USB HID keyboard page (0x07) usage id → evdev keycode。
pub fn hid_to_evdev(usage: u16) -> Option<u16> {
    // a..z：HID 0x04..0x1D
    const LETTERS: [u16; 26] = [
        30, 48, 46, 32, 18, 33, 34, 35, 23, 36, 37, 38, 50, 49, 24, 25, 16, 19, 31, 20, 22, 47,
        17, 45, 21, 44,
    ];
    if (0x04..=0x1D).contains(&usage) {
        return Some(LETTERS[(usage - 0x04) as usize]);
    }
    // 1..9, 0：HID 0x1E..0x27
    if (0x1E..=0x27).contains(&usage) {
        return Some(if usage == 0x27 { 11 } else { 2 + (usage - 0x1E) });
    }
    Some(match usage {
        0x28 => 28,  // Enter
        0x29 => 1,   // Esc
        0x2A => 14,  // Backspace
        0x2B => 15,  // Tab
        0x2C => 57,  // Space
        0x2D => 12,  // -
        0x2E => 13,  // =
        0x2F => 26,  // [
        0x30 => 27,  // ]
        0x31 => 43,  // backslash
        0x33 => 39,  // ;
        0x34 => 40,  // '
        0x35 => 41,  // `
        0x36 => 51,  // ,
        0x37 => 52,  // .
        0x38 => 53,  // /
        0x39 => 58,  // Caps Lock
        0x3A => 59,  // F1
        0x3B => 60,  // F2
        0x3C => 61,  // F3
        0x3D => 62,  // F4
        0x3E => 63,  // F5
        0x3F => 64,  // F6
        0x40 => 65,  // F7
        0x41 => 66,  // F8
        0x42 => 67,  // F9
        0x43 => 68,  // F10
        0x44 => 87,  // F11
        0x45 => 88,  // F12
        0x46 => 99,  // Print Screen
        0x47 => 70,  // Scroll Lock
        0x48 => 119, // Pause
        0x49 => 110, // Insert
        0x4A => 102, // Home
        0x4B => 104, // Page Up
        0x4C => 111, // Delete
        0x4D => 107, // End
        0x4E => 109, // Page Down
        0x4F => 106, // Right
        0x50 => 105, // Left
        0x51 => 108, // Down
        0x52 => 103, // Up
        0x53 => 69,  // Num Lock
        0x54 => 98,  // KP /
        0x55 => 55,  // KP *
        0x56 => 74,  // KP -
        0x57 => 78,  // KP +
        0x58 => 96,  // KP Enter
        0x59 => 79,  // KP 1
        0x5A => 80,  // KP 2
        0x5B => 81,  // KP 3
        0x5C => 75,  // KP 4
        0x5D => 76,  // KP 5
        0x5E => 77,  // KP 6
        0x5F => 71,  // KP 7
        0x60 => 72,  // KP 8
        0x61 => 73,  // KP 9
        0x62 => 82,  // KP 0
        0x63 => 83,  // KP .
        0x64 => 86,  // 102nd / ISO backslash
        0x65 => 127, // Compose
        0x66 => 116, // Power
        0x67 => 117, // KP =
        0x68 => 183, // F13
        0x69 => 184, // F14
        0x6A => 185, // F15
        0x6B => 186, // F16
        0x6C => 187, // F17
        0x6D => 188, // F18
        0x6E => 189, // F19
        0x6F => 190, // F20
        0x70 => 191, // F21
        0x71 => 192, // F22
        0x72 => 193, // F23
        0x73 => 194, // F24
        0x75 => 138, // Help
        0x76 => 139, // Menu
        0x78 => 128, // Stop
        0x79 => 129, // Again
        0x7A => 131, // Undo
        0x7B => 137, // Cut
        0x7C => 133, // Copy
        0x7D => 135, // Paste
        0x7E => 136, // Find
        0x7F => 113, // Mute
        0x80 => 115, // Volume Up
        0x81 => 114, // Volume Down
        0x85 => 121, // KP ,
        0xE0 => 29,  // Left Ctrl
        0xE1 => 42,  // Left Shift
        0xE2 => 56,  // Left Alt
        0xE3 => 125, // Left Meta
        0xE4 => 97,  // Right Ctrl
        0xE5 => 54,  // Right Shift
        0xE6 => 100, // Right Alt
        0xE7 => 126, // Right Meta
        _ => return None,
    })
}

/// ASCII 字符 → (evdev keycode, 是否需要 Shift)。仅支持 US 键盘布局。
pub fn char_to_key(c: char) -> Option<(u16, bool)> {
    let lower = c.to_ascii_lowercase();
    if lower.is_ascii_lowercase() {
        let hid = 0x04 + (lower as u8 - b'a') as u16;
        return hid_to_evdev(hid).map(|code| (code, c.is_ascii_uppercase()));
    }
    let (hid, shift) = match c {
        '1' => (0x1E, false),
        '2' => (0x1F, false),
        '3' => (0x20, false),
        '4' => (0x21, false),
        '5' => (0x22, false),
        '6' => (0x23, false),
        '7' => (0x24, false),
        '8' => (0x25, false),
        '9' => (0x26, false),
        '0' => (0x27, false),
        '!' => (0x1E, true),
        '@' => (0x1F, true),
        '#' => (0x20, true),
        '$' => (0x21, true),
        '%' => (0x22, true),
        '^' => (0x23, true),
        '&' => (0x24, true),
        '*' => (0x25, true),
        '(' => (0x26, true),
        ')' => (0x27, true),
        ' ' => (0x2C, false),
        '-' => (0x2D, false),
        '_' => (0x2D, true),
        '=' => (0x2E, false),
        '+' => (0x2E, true),
        '[' => (0x2F, false),
        '{' => (0x2F, true),
        ']' => (0x30, false),
        '}' => (0x30, true),
        '\\' => (0x31, false),
        '|' => (0x31, true),
        ';' => (0x33, false),
        ':' => (0x33, true),
        '\'' => (0x34, false),
        '"' => (0x34, true),
        '`' => (0x35, false),
        '~' => (0x35, true),
        ',' => (0x36, false),
        '<' => (0x36, true),
        '.' => (0x37, false),
        '>' => (0x37, true),
        '/' => (0x38, false),
        '?' => (0x38, true),
        '\n' => (0x28, false),
        '\t' => (0x2B, false),
        _ => return None,
    };
    hid_to_evdev(hid).map(|code| (code, shift))
}

/// 系统动作名 → evdev keycode。
pub fn action_key(name: &str) -> Option<u16> {
    Some(match name {
        "back" => KEY_BACK,
        "home" => KEY_HOME,
        "recents" => KEY_APP_SWITCH,
        "volume_up" => KEY_VOLUMEUP,
        "volume_down" => KEY_VOLUMEDOWN,
        _ => return None,
    })
}
