//! Keyboard input: libghostty-vt's key encoder turns key events into the
//! bytes a program expects, in the legacy encoding or the Kitty keyboard
//! protocol, following the modes the program set on the terminal.

use std::ops::{BitOr, BitOrAssign};
use std::ptr::NonNull;

use crate::alloc::rust_allocator;
use crate::ffi::{GHOSTTY_OUT_OF_SPACE, GhosttyString};
use crate::ffi_key as ffi;
use crate::{Error, Terminal, check};

/// Whether a key went down, repeated or came up.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum KeyAction {
    /// The key was released.
    Release,
    /// The key was pressed.
    Press,
    /// The key is held and auto-repeated.
    Repeat,
}

/// Modifier keys and lock states, with which side a modifier was pressed on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Mods(u16);

impl Mods {
    /// Shift.
    pub const SHIFT: Mods = Mods(1 << 0);
    /// Control.
    pub const CTRL: Mods = Mods(1 << 1);
    /// Alt.
    pub const ALT: Mods = Mods(1 << 2);
    /// Super (the logo key).
    pub const SUPER: Mods = Mods(1 << 3);
    /// Caps Lock is on.
    pub const CAPS_LOCK: Mods = Mods(1 << 4);
    /// Num Lock is on.
    pub const NUM_LOCK: Mods = Mods(1 << 5);
    /// Shift is the right-hand one (meaningful only with [`Mods::SHIFT`]).
    pub const SHIFT_RIGHT: Mods = Mods(1 << 6);
    /// Control is the right-hand one.
    pub const CTRL_RIGHT: Mods = Mods(1 << 7);
    /// Alt is the right-hand one.
    pub const ALT_RIGHT: Mods = Mods(1 << 8);
    /// Super is the right-hand one.
    pub const SUPER_RIGHT: Mods = Mods(1 << 9);

    /// No modifiers.
    pub const fn empty() -> Mods {
        Mods(0)
    }

    /// Whether every modifier in `other` is set.
    pub const fn contains(self, other: Mods) -> bool {
        self.0 & other.0 == other.0
    }

    /// Whether no modifier is set.
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// These modifiers with those in `other` removed.
    pub const fn without(self, other: Mods) -> Mods {
        Mods(self.0 & !other.0)
    }

    /// The raw `GhosttyMods` bits.
    pub const fn bits(self) -> u16 {
        self.0
    }
}

impl BitOr for Mods {
    type Output = Mods;
    fn bitor(self, rhs: Mods) -> Mods {
        Mods(self.0 | rhs.0)
    }
}

impl BitOrAssign for Mods {
    fn bitor_assign(&mut self, rhs: Mods) {
        self.0 |= rhs.0;
    }
}

/// One key event, as the platform layer reports it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeyEvent {
    /// Press, repeat or release.
    pub action: KeyAction,
    /// The physical key.
    pub key: Key,
    /// Modifiers held during the event.
    pub mods: Mods,
    /// Modifiers the keyboard layout used up to produce `text` (Shift for
    /// "A", for instance). They are not encoded again.
    pub consumed_mods: Mods,
    /// The key is part of a dead-key or compose sequence still in progress.
    pub composing: bool,
    /// The text the key types with the current layout, before any Ctrl or
    /// Alt transformation. Empty for keys that type nothing and for keys
    /// whose text would be a control character (Enter, Tab, Backspace,
    /// Escape): the encoder works those out from `key`.
    pub text: String,
    /// The character the key types with no modifiers held, if any.
    pub unshifted: Option<char>,
}

/// Encodes key events for one terminal.
pub struct KeyEncoder {
    raw: NonNull<ffi::GhosttyKeyEncoderImpl>,
    event: NonNull<ffi::GhosttyKeyEventImpl>,
}

// SAFETY: the handles have no thread affinity; `&mut self` on every call
// and `!Sync` keep them on one thread at a time.
unsafe impl Send for KeyEncoder {}

impl KeyEncoder {
    /// Creates an encoder with the terminal defaults (legacy encoding,
    /// normal cursor and keypad keys).
    pub fn new() -> Result<KeyEncoder, Error> {
        let mut raw: ffi::GhosttyKeyEncoder = std::ptr::null_mut();
        // SAFETY: the allocator is static and `raw` is a valid out pointer.
        check(unsafe { ffi::ghostty_key_encoder_new(rust_allocator(), &mut raw) })?;
        let raw = NonNull::new(raw).ok_or(Error::OutOfMemory)?;
        let mut event: ffi::GhosttyKeyEvent = std::ptr::null_mut();
        // SAFETY: as above.
        let result = check(unsafe { ffi::ghostty_key_event_new(rust_allocator(), &mut event) });
        match result.and_then(|()| NonNull::new(event).ok_or(Error::OutOfMemory)) {
            Ok(event) => Ok(KeyEncoder { raw, event }),
            Err(error) => {
                // SAFETY: `raw` was created above and is freed once.
                unsafe { ffi::ghostty_key_encoder_free(raw.as_ptr()) };
                Err(error)
            }
        }
    }

    /// Copies the terminal's keyboard modes into the encoder: cursor and
    /// keypad application modes, the Alt prefix, modifyOtherKeys and the
    /// Kitty keyboard flags. Call it after feeding the terminal output and
    /// before encoding, since any output can change the modes.
    pub fn sync(&mut self, terminal: &Terminal) {
        // SAFETY: both handles are live. The only failure is a NULL handle.
        unsafe {
            ffi::ghostty_key_encoder_set_from_terminal(self.raw.as_ptr(), terminal.raw.as_ptr())
        };
    }

    /// Appends the bytes for `event` to `out`. Many events (releases in the
    /// legacy encoding, lone modifiers) produce no bytes.
    pub fn encode(&mut self, event: &KeyEvent, out: &mut Vec<u8>) -> Result<(), Error> {
        let raw_event = self.event.as_ptr();
        let action = match event.action {
            KeyAction::Release => ffi::GHOSTTY_KEY_ACTION_RELEASE,
            KeyAction::Press => ffi::GHOSTTY_KEY_ACTION_PRESS,
            KeyAction::Repeat => ffi::GHOSTTY_KEY_ACTION_REPEAT,
        };
        let text = GhosttyString {
            ptr: event.text.as_ptr(),
            len: event.text.len(),
        };
        // SAFETY: the event handle is live. The text is borrowed from
        // `event` only until it is cleared below, before this returns.
        unsafe {
            check(ffi::ghostty_key_event_set_action(raw_event, action))?;
            check(ffi::ghostty_key_event_set_key(raw_event, event.key as i32))?;
            check(ffi::ghostty_key_event_set_mods(
                raw_event,
                event.mods.bits(),
            ))?;
            check(ffi::ghostty_key_event_set_consumed_mods(
                raw_event,
                event.consumed_mods.bits(),
            ))?;
            check(ffi::ghostty_key_event_set_composing(
                raw_event,
                event.composing,
            ))?;
            check(ffi::ghostty_key_event_set_unshifted_codepoint(
                raw_event,
                event.unshifted.map_or(0, u32::from),
            ))?;
            check(ffi::ghostty_key_event_set_utf8(raw_event, text))?;
        }
        let result = self.encode_current(out);
        let empty = GhosttyString {
            ptr: std::ptr::null(),
            len: 0,
        };
        // SAFETY: clears the borrowed text; a zero length is never read.
        unsafe { ffi::ghostty_key_event_set_utf8(raw_event, empty) };
        result
    }

    fn encode_current(&mut self, out: &mut Vec<u8>) -> Result<(), Error> {
        let mut buf = [0u8; 128];
        let mut written = 0usize;
        // SAFETY: `buf` is writable for its length.
        let result = unsafe {
            ffi::ghostty_key_encoder_encode(
                self.raw.as_ptr(),
                self.event.as_ptr(),
                buf.as_mut_ptr(),
                buf.len(),
                &mut written,
            )
        };
        if result == GHOSTTY_OUT_OF_SPACE {
            let mut big = vec![0u8; written];
            // SAFETY: `big` has the size the encoder asked for.
            check(unsafe {
                ffi::ghostty_key_encoder_encode(
                    self.raw.as_ptr(),
                    self.event.as_ptr(),
                    big.as_mut_ptr(),
                    big.len(),
                    &mut written,
                )
            })?;
            out.extend_from_slice(&big[..written]);
            return Ok(());
        }
        check(result)?;
        out.extend_from_slice(&buf[..written]);
        Ok(())
    }
}

impl Drop for KeyEncoder {
    fn drop(&mut self) {
        // SAFETY: each handle is live and freed exactly once.
        unsafe {
            ffi::ghostty_key_event_free(self.event.as_ptr());
            ffi::ghostty_key_encoder_free(self.raw.as_ptr());
        }
    }
}

/// A physical key, named after the W3C `KeyboardEvent.code` value it
/// stands for (`GhosttyKey`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(i32)]
#[non_exhaustive]
pub enum Key {
    /// `GHOSTTY_KEY_UNIDENTIFIED`
    Unidentified = 0,
    /// `GHOSTTY_KEY_BACKQUOTE`
    Backquote = 1,
    /// `GHOSTTY_KEY_BACKSLASH`
    Backslash = 2,
    /// `GHOSTTY_KEY_BRACKET_LEFT`
    BracketLeft = 3,
    /// `GHOSTTY_KEY_BRACKET_RIGHT`
    BracketRight = 4,
    /// `GHOSTTY_KEY_COMMA`
    Comma = 5,
    /// `GHOSTTY_KEY_DIGIT_0`
    Digit0 = 6,
    /// `GHOSTTY_KEY_DIGIT_1`
    Digit1 = 7,
    /// `GHOSTTY_KEY_DIGIT_2`
    Digit2 = 8,
    /// `GHOSTTY_KEY_DIGIT_3`
    Digit3 = 9,
    /// `GHOSTTY_KEY_DIGIT_4`
    Digit4 = 10,
    /// `GHOSTTY_KEY_DIGIT_5`
    Digit5 = 11,
    /// `GHOSTTY_KEY_DIGIT_6`
    Digit6 = 12,
    /// `GHOSTTY_KEY_DIGIT_7`
    Digit7 = 13,
    /// `GHOSTTY_KEY_DIGIT_8`
    Digit8 = 14,
    /// `GHOSTTY_KEY_DIGIT_9`
    Digit9 = 15,
    /// `GHOSTTY_KEY_EQUAL`
    Equal = 16,
    /// `GHOSTTY_KEY_INTL_BACKSLASH`
    IntlBackslash = 17,
    /// `GHOSTTY_KEY_INTL_RO`
    IntlRo = 18,
    /// `GHOSTTY_KEY_INTL_YEN`
    IntlYen = 19,
    /// `GHOSTTY_KEY_A`
    A = 20,
    /// `GHOSTTY_KEY_B`
    B = 21,
    /// `GHOSTTY_KEY_C`
    C = 22,
    /// `GHOSTTY_KEY_D`
    D = 23,
    /// `GHOSTTY_KEY_E`
    E = 24,
    /// `GHOSTTY_KEY_F`
    F = 25,
    /// `GHOSTTY_KEY_G`
    G = 26,
    /// `GHOSTTY_KEY_H`
    H = 27,
    /// `GHOSTTY_KEY_I`
    I = 28,
    /// `GHOSTTY_KEY_J`
    J = 29,
    /// `GHOSTTY_KEY_K`
    K = 30,
    /// `GHOSTTY_KEY_L`
    L = 31,
    /// `GHOSTTY_KEY_M`
    M = 32,
    /// `GHOSTTY_KEY_N`
    N = 33,
    /// `GHOSTTY_KEY_O`
    O = 34,
    /// `GHOSTTY_KEY_P`
    P = 35,
    /// `GHOSTTY_KEY_Q`
    Q = 36,
    /// `GHOSTTY_KEY_R`
    R = 37,
    /// `GHOSTTY_KEY_S`
    S = 38,
    /// `GHOSTTY_KEY_T`
    T = 39,
    /// `GHOSTTY_KEY_U`
    U = 40,
    /// `GHOSTTY_KEY_V`
    V = 41,
    /// `GHOSTTY_KEY_W`
    W = 42,
    /// `GHOSTTY_KEY_X`
    X = 43,
    /// `GHOSTTY_KEY_Y`
    Y = 44,
    /// `GHOSTTY_KEY_Z`
    Z = 45,
    /// `GHOSTTY_KEY_MINUS`
    Minus = 46,
    /// `GHOSTTY_KEY_PERIOD`
    Period = 47,
    /// `GHOSTTY_KEY_QUOTE`
    Quote = 48,
    /// `GHOSTTY_KEY_SEMICOLON`
    Semicolon = 49,
    /// `GHOSTTY_KEY_SLASH`
    Slash = 50,
    /// `GHOSTTY_KEY_ALT_LEFT`
    AltLeft = 51,
    /// `GHOSTTY_KEY_ALT_RIGHT`
    AltRight = 52,
    /// `GHOSTTY_KEY_BACKSPACE`
    Backspace = 53,
    /// `GHOSTTY_KEY_CAPS_LOCK`
    CapsLock = 54,
    /// `GHOSTTY_KEY_CONTEXT_MENU`
    ContextMenu = 55,
    /// `GHOSTTY_KEY_CONTROL_LEFT`
    ControlLeft = 56,
    /// `GHOSTTY_KEY_CONTROL_RIGHT`
    ControlRight = 57,
    /// `GHOSTTY_KEY_ENTER`
    Enter = 58,
    /// `GHOSTTY_KEY_META_LEFT`
    MetaLeft = 59,
    /// `GHOSTTY_KEY_META_RIGHT`
    MetaRight = 60,
    /// `GHOSTTY_KEY_SHIFT_LEFT`
    ShiftLeft = 61,
    /// `GHOSTTY_KEY_SHIFT_RIGHT`
    ShiftRight = 62,
    /// `GHOSTTY_KEY_SPACE`
    Space = 63,
    /// `GHOSTTY_KEY_TAB`
    Tab = 64,
    /// `GHOSTTY_KEY_CONVERT`
    Convert = 65,
    /// `GHOSTTY_KEY_KANA_MODE`
    KanaMode = 66,
    /// `GHOSTTY_KEY_NON_CONVERT`
    NonConvert = 67,
    /// `GHOSTTY_KEY_DELETE`
    Delete = 68,
    /// `GHOSTTY_KEY_END`
    End = 69,
    /// `GHOSTTY_KEY_HELP`
    Help = 70,
    /// `GHOSTTY_KEY_HOME`
    Home = 71,
    /// `GHOSTTY_KEY_INSERT`
    Insert = 72,
    /// `GHOSTTY_KEY_PAGE_DOWN`
    PageDown = 73,
    /// `GHOSTTY_KEY_PAGE_UP`
    PageUp = 74,
    /// `GHOSTTY_KEY_ARROW_DOWN`
    ArrowDown = 75,
    /// `GHOSTTY_KEY_ARROW_LEFT`
    ArrowLeft = 76,
    /// `GHOSTTY_KEY_ARROW_RIGHT`
    ArrowRight = 77,
    /// `GHOSTTY_KEY_ARROW_UP`
    ArrowUp = 78,
    /// `GHOSTTY_KEY_NUM_LOCK`
    NumLock = 79,
    /// `GHOSTTY_KEY_NUMPAD_0`
    Numpad0 = 80,
    /// `GHOSTTY_KEY_NUMPAD_1`
    Numpad1 = 81,
    /// `GHOSTTY_KEY_NUMPAD_2`
    Numpad2 = 82,
    /// `GHOSTTY_KEY_NUMPAD_3`
    Numpad3 = 83,
    /// `GHOSTTY_KEY_NUMPAD_4`
    Numpad4 = 84,
    /// `GHOSTTY_KEY_NUMPAD_5`
    Numpad5 = 85,
    /// `GHOSTTY_KEY_NUMPAD_6`
    Numpad6 = 86,
    /// `GHOSTTY_KEY_NUMPAD_7`
    Numpad7 = 87,
    /// `GHOSTTY_KEY_NUMPAD_8`
    Numpad8 = 88,
    /// `GHOSTTY_KEY_NUMPAD_9`
    Numpad9 = 89,
    /// `GHOSTTY_KEY_NUMPAD_ADD`
    NumpadAdd = 90,
    /// `GHOSTTY_KEY_NUMPAD_BACKSPACE`
    NumpadBackspace = 91,
    /// `GHOSTTY_KEY_NUMPAD_CLEAR`
    NumpadClear = 92,
    /// `GHOSTTY_KEY_NUMPAD_CLEAR_ENTRY`
    NumpadClearEntry = 93,
    /// `GHOSTTY_KEY_NUMPAD_COMMA`
    NumpadComma = 94,
    /// `GHOSTTY_KEY_NUMPAD_DECIMAL`
    NumpadDecimal = 95,
    /// `GHOSTTY_KEY_NUMPAD_DIVIDE`
    NumpadDivide = 96,
    /// `GHOSTTY_KEY_NUMPAD_ENTER`
    NumpadEnter = 97,
    /// `GHOSTTY_KEY_NUMPAD_EQUAL`
    NumpadEqual = 98,
    /// `GHOSTTY_KEY_NUMPAD_MEMORY_ADD`
    NumpadMemoryAdd = 99,
    /// `GHOSTTY_KEY_NUMPAD_MEMORY_CLEAR`
    NumpadMemoryClear = 100,
    /// `GHOSTTY_KEY_NUMPAD_MEMORY_RECALL`
    NumpadMemoryRecall = 101,
    /// `GHOSTTY_KEY_NUMPAD_MEMORY_STORE`
    NumpadMemoryStore = 102,
    /// `GHOSTTY_KEY_NUMPAD_MEMORY_SUBTRACT`
    NumpadMemorySubtract = 103,
    /// `GHOSTTY_KEY_NUMPAD_MULTIPLY`
    NumpadMultiply = 104,
    /// `GHOSTTY_KEY_NUMPAD_PAREN_LEFT`
    NumpadParenLeft = 105,
    /// `GHOSTTY_KEY_NUMPAD_PAREN_RIGHT`
    NumpadParenRight = 106,
    /// `GHOSTTY_KEY_NUMPAD_SUBTRACT`
    NumpadSubtract = 107,
    /// `GHOSTTY_KEY_NUMPAD_SEPARATOR`
    NumpadSeparator = 108,
    /// `GHOSTTY_KEY_NUMPAD_UP`
    NumpadUp = 109,
    /// `GHOSTTY_KEY_NUMPAD_DOWN`
    NumpadDown = 110,
    /// `GHOSTTY_KEY_NUMPAD_RIGHT`
    NumpadRight = 111,
    /// `GHOSTTY_KEY_NUMPAD_LEFT`
    NumpadLeft = 112,
    /// `GHOSTTY_KEY_NUMPAD_BEGIN`
    NumpadBegin = 113,
    /// `GHOSTTY_KEY_NUMPAD_HOME`
    NumpadHome = 114,
    /// `GHOSTTY_KEY_NUMPAD_END`
    NumpadEnd = 115,
    /// `GHOSTTY_KEY_NUMPAD_INSERT`
    NumpadInsert = 116,
    /// `GHOSTTY_KEY_NUMPAD_DELETE`
    NumpadDelete = 117,
    /// `GHOSTTY_KEY_NUMPAD_PAGE_UP`
    NumpadPageUp = 118,
    /// `GHOSTTY_KEY_NUMPAD_PAGE_DOWN`
    NumpadPageDown = 119,
    /// `GHOSTTY_KEY_ESCAPE`
    Escape = 120,
    /// `GHOSTTY_KEY_F1`
    F1 = 121,
    /// `GHOSTTY_KEY_F2`
    F2 = 122,
    /// `GHOSTTY_KEY_F3`
    F3 = 123,
    /// `GHOSTTY_KEY_F4`
    F4 = 124,
    /// `GHOSTTY_KEY_F5`
    F5 = 125,
    /// `GHOSTTY_KEY_F6`
    F6 = 126,
    /// `GHOSTTY_KEY_F7`
    F7 = 127,
    /// `GHOSTTY_KEY_F8`
    F8 = 128,
    /// `GHOSTTY_KEY_F9`
    F9 = 129,
    /// `GHOSTTY_KEY_F10`
    F10 = 130,
    /// `GHOSTTY_KEY_F11`
    F11 = 131,
    /// `GHOSTTY_KEY_F12`
    F12 = 132,
    /// `GHOSTTY_KEY_F13`
    F13 = 133,
    /// `GHOSTTY_KEY_F14`
    F14 = 134,
    /// `GHOSTTY_KEY_F15`
    F15 = 135,
    /// `GHOSTTY_KEY_F16`
    F16 = 136,
    /// `GHOSTTY_KEY_F17`
    F17 = 137,
    /// `GHOSTTY_KEY_F18`
    F18 = 138,
    /// `GHOSTTY_KEY_F19`
    F19 = 139,
    /// `GHOSTTY_KEY_F20`
    F20 = 140,
    /// `GHOSTTY_KEY_F21`
    F21 = 141,
    /// `GHOSTTY_KEY_F22`
    F22 = 142,
    /// `GHOSTTY_KEY_F23`
    F23 = 143,
    /// `GHOSTTY_KEY_F24`
    F24 = 144,
    /// `GHOSTTY_KEY_F25`
    F25 = 145,
    /// `GHOSTTY_KEY_FN`
    Fn = 146,
    /// `GHOSTTY_KEY_FN_LOCK`
    FnLock = 147,
    /// `GHOSTTY_KEY_PRINT_SCREEN`
    PrintScreen = 148,
    /// `GHOSTTY_KEY_SCROLL_LOCK`
    ScrollLock = 149,
    /// `GHOSTTY_KEY_PAUSE`
    Pause = 150,
    /// `GHOSTTY_KEY_BROWSER_BACK`
    BrowserBack = 151,
    /// `GHOSTTY_KEY_BROWSER_FAVORITES`
    BrowserFavorites = 152,
    /// `GHOSTTY_KEY_BROWSER_FORWARD`
    BrowserForward = 153,
    /// `GHOSTTY_KEY_BROWSER_HOME`
    BrowserHome = 154,
    /// `GHOSTTY_KEY_BROWSER_REFRESH`
    BrowserRefresh = 155,
    /// `GHOSTTY_KEY_BROWSER_SEARCH`
    BrowserSearch = 156,
    /// `GHOSTTY_KEY_BROWSER_STOP`
    BrowserStop = 157,
    /// `GHOSTTY_KEY_EJECT`
    Eject = 158,
    /// `GHOSTTY_KEY_LAUNCH_APP_1`
    LaunchApp1 = 159,
    /// `GHOSTTY_KEY_LAUNCH_APP_2`
    LaunchApp2 = 160,
    /// `GHOSTTY_KEY_LAUNCH_MAIL`
    LaunchMail = 161,
    /// `GHOSTTY_KEY_MEDIA_PLAY_PAUSE`
    MediaPlayPause = 162,
    /// `GHOSTTY_KEY_MEDIA_SELECT`
    MediaSelect = 163,
    /// `GHOSTTY_KEY_MEDIA_STOP`
    MediaStop = 164,
    /// `GHOSTTY_KEY_MEDIA_TRACK_NEXT`
    MediaTrackNext = 165,
    /// `GHOSTTY_KEY_MEDIA_TRACK_PREVIOUS`
    MediaTrackPrevious = 166,
    /// `GHOSTTY_KEY_POWER`
    Power = 167,
    /// `GHOSTTY_KEY_SLEEP`
    Sleep = 168,
    /// `GHOSTTY_KEY_AUDIO_VOLUME_DOWN`
    AudioVolumeDown = 169,
    /// `GHOSTTY_KEY_AUDIO_VOLUME_MUTE`
    AudioVolumeMute = 170,
    /// `GHOSTTY_KEY_AUDIO_VOLUME_UP`
    AudioVolumeUp = 171,
    /// `GHOSTTY_KEY_WAKE_UP`
    WakeUp = 172,
    /// `GHOSTTY_KEY_COPY`
    Copy = 173,
    /// `GHOSTTY_KEY_CUT`
    Cut = 174,
    /// `GHOSTTY_KEY_PASTE`
    Paste = 175,
}
