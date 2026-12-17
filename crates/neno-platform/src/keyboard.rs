//! Keyboard input: winit key events translated into libghostty-vt key
//! events, ready for its key encoder.

use neno_vt::{Key, KeyAction, KeyEvent, Mods};
use winit::event::{ElementState, KeyEvent as WinitKeyEvent};
use winit::keyboard::{
    Key as Logical, KeyCode, KeyLocation, ModifiersState, NamedKey, PhysicalKey,
};

/// Turns winit key events into [`neno_vt::KeyEvent`]s, keeping the state
/// winit doesn't give: which side's modifier is held (winit's
/// `ModifiersChanged` never says on X11 or Wayland) and Caps Lock / Num
/// Lock (toggled by their keys; assumed off at startup).
#[derive(Clone, Debug, Default)]
pub struct Keyboard {
    state: ModifiersState,
    /// Modifier keys held down, by physical key.
    held: Held,
    caps_lock: bool,
    num_lock: bool,
}

#[derive(Clone, Copy, Debug, Default)]
struct Held {
    shift: [bool; 2],
    ctrl: [bool; 2],
    alt: [bool; 2],
    meta: [bool; 2],
}

impl Keyboard {
    /// A keyboard with no keys held.
    pub fn new() -> Keyboard {
        Keyboard::default()
    }

    /// Records winit's `WindowEvent::ModifiersChanged` state, which says
    /// which modifiers are active.
    pub fn modifiers_changed(&mut self, state: ModifiersState) {
        self.state = state;
    }

    /// Forgets the keys held down, which the window no longer sees once it
    /// lost focus.
    pub fn focus_lost(&mut self) {
        self.held = Held::default();
        self.state = ModifiersState::empty();
    }

    /// The modifiers active now.
    pub fn mods(&self) -> Mods {
        let mut mods = Mods::empty();
        let h = &self.held;
        let sided = [
            (
                self.state.shift_key(),
                h.shift,
                Mods::SHIFT,
                Mods::SHIFT_RIGHT,
            ),
            (
                self.state.control_key(),
                h.ctrl,
                Mods::CTRL,
                Mods::CTRL_RIGHT,
            ),
            (self.state.alt_key(), h.alt, Mods::ALT, Mods::ALT_RIGHT),
            (
                self.state.meta_key(),
                h.meta,
                Mods::SUPER,
                Mods::SUPER_RIGHT,
            ),
        ];
        for (active, [left, right], bit, right_bit) in sided {
            if active {
                mods |= bit;
                if right && !left {
                    mods |= right_bit;
                }
            }
        }
        if self.caps_lock {
            mods |= Mods::CAPS_LOCK;
        }
        if self.num_lock {
            mods |= Mods::NUM_LOCK;
        }
        mods
    }

    /// Translates a winit key event (from `WindowEvent::KeyboardInput`).
    pub fn key(&mut self, event: &WinitKeyEvent) -> KeyEvent {
        let pressed = event.state == ElementState::Pressed;
        let code = match event.physical_key {
            PhysicalKey::Code(code) => Some(code),
            PhysicalKey::Unidentified(_) => None,
        };
        if let Some(code) = code {
            self.track(code, pressed, event.repeat);
        }
        let action = match (pressed, event.repeat) {
            (false, _) => KeyAction::Release,
            (true, true) => KeyAction::Repeat,
            (true, false) => KeyAction::Press,
        };
        let key = code.map_or(Key::Unidentified, |code| key(code, event));
        let composing = matches!(event.logical_key, Logical::Dead(_));
        // Text the key typed, without control characters (the encoder
        // makes those from the key and modifiers). Releases type nothing.
        let text: String = match (&event.text, pressed && !composing) {
            (Some(text), true) if !text.chars().any(|c| c.is_control()) => text.to_string(),
            _ => String::new(),
        };
        let unshifted = match &event.key_without_modifiers {
            Logical::Character(s) => {
                let mut chars = s.chars();
                chars.next().filter(|_| chars.next().is_none())
            }
            _ => None,
        };
        let mods = self.mods();
        let mut consumed_mods = Mods::empty();
        if !text.is_empty() {
            // Shift (and Caps Lock) chose the character typed; so did Alt
            // when it changed the character (AltGr-like layouts).
            for bit in [Mods::SHIFT, Mods::CAPS_LOCK] {
                if mods.contains(bit) {
                    consumed_mods |= bit;
                }
            }
            let unmodified = match &event.key_without_modifiers {
                Logical::Character(s) => s.as_str(),
                _ => "",
            };
            if mods.contains(Mods::ALT) && !text.eq_ignore_ascii_case(unmodified) {
                consumed_mods |= Mods::ALT;
            }
        }
        KeyEvent {
            action,
            key,
            mods,
            consumed_mods,
            composing,
            text,
            unshifted,
        }
    }

    fn track(&mut self, code: KeyCode, pressed: bool, repeat: bool) {
        let h = &mut self.held;
        let slot = match code {
            KeyCode::ShiftLeft => &mut h.shift[0],
            KeyCode::ShiftRight => &mut h.shift[1],
            KeyCode::ControlLeft => &mut h.ctrl[0],
            KeyCode::ControlRight => &mut h.ctrl[1],
            KeyCode::AltLeft => &mut h.alt[0],
            KeyCode::AltRight => &mut h.alt[1],
            KeyCode::MetaLeft => &mut h.meta[0],
            KeyCode::MetaRight => &mut h.meta[1],
            KeyCode::CapsLock => {
                if pressed && !repeat {
                    self.caps_lock = !self.caps_lock;
                }
                return;
            }
            KeyCode::NumLock => {
                if pressed && !repeat {
                    self.num_lock = !self.num_lock;
                }
                return;
            }
            _ => return,
        };
        *slot = pressed;
    }
}

/// The libghostty-vt key for a physical key. Numpad keys acting as
/// navigation keys (Num Lock off) become the numpad navigation keys, as in
/// Ghostty.
fn key(code: KeyCode, event: &WinitKeyEvent) -> Key {
    if event.location == KeyLocation::Numpad
        && let Logical::Named(named) = event.logical_key
    {
        let nav = match named {
            NamedKey::ArrowUp => Some(Key::NumpadUp),
            NamedKey::ArrowDown => Some(Key::NumpadDown),
            NamedKey::ArrowLeft => Some(Key::NumpadLeft),
            NamedKey::ArrowRight => Some(Key::NumpadRight),
            NamedKey::Home => Some(Key::NumpadHome),
            NamedKey::End => Some(Key::NumpadEnd),
            NamedKey::PageUp => Some(Key::NumpadPageUp),
            NamedKey::PageDown => Some(Key::NumpadPageDown),
            NamedKey::Insert => Some(Key::NumpadInsert),
            NamedKey::Delete => Some(Key::NumpadDelete),
            NamedKey::Clear => Some(Key::NumpadBegin),
            _ => None,
        };
        if let Some(nav) = nav {
            return nav;
        }
    }
    physical(code)
}

/// The libghostty-vt key for a W3C key code (both follow the W3C UI
/// Events `code` names).
fn physical(code: KeyCode) -> Key {
    match code {
        KeyCode::Backquote => Key::Backquote,
        KeyCode::Backslash => Key::Backslash,
        KeyCode::BracketLeft => Key::BracketLeft,
        KeyCode::BracketRight => Key::BracketRight,
        KeyCode::Comma => Key::Comma,
        KeyCode::Digit0 => Key::Digit0,
        KeyCode::Digit1 => Key::Digit1,
        KeyCode::Digit2 => Key::Digit2,
        KeyCode::Digit3 => Key::Digit3,
        KeyCode::Digit4 => Key::Digit4,
        KeyCode::Digit5 => Key::Digit5,
        KeyCode::Digit6 => Key::Digit6,
        KeyCode::Digit7 => Key::Digit7,
        KeyCode::Digit8 => Key::Digit8,
        KeyCode::Digit9 => Key::Digit9,
        KeyCode::Equal => Key::Equal,
        KeyCode::IntlBackslash => Key::IntlBackslash,
        KeyCode::IntlRo => Key::IntlRo,
        KeyCode::IntlYen => Key::IntlYen,
        KeyCode::KeyA => Key::A,
        KeyCode::KeyB => Key::B,
        KeyCode::KeyC => Key::C,
        KeyCode::KeyD => Key::D,
        KeyCode::KeyE => Key::E,
        KeyCode::KeyF => Key::F,
        KeyCode::KeyG => Key::G,
        KeyCode::KeyH => Key::H,
        KeyCode::KeyI => Key::I,
        KeyCode::KeyJ => Key::J,
        KeyCode::KeyK => Key::K,
        KeyCode::KeyL => Key::L,
        KeyCode::KeyM => Key::M,
        KeyCode::KeyN => Key::N,
        KeyCode::KeyO => Key::O,
        KeyCode::KeyP => Key::P,
        KeyCode::KeyQ => Key::Q,
        KeyCode::KeyR => Key::R,
        KeyCode::KeyS => Key::S,
        KeyCode::KeyT => Key::T,
        KeyCode::KeyU => Key::U,
        KeyCode::KeyV => Key::V,
        KeyCode::KeyW => Key::W,
        KeyCode::KeyX => Key::X,
        KeyCode::KeyY => Key::Y,
        KeyCode::KeyZ => Key::Z,
        KeyCode::Minus => Key::Minus,
        KeyCode::Period => Key::Period,
        KeyCode::Quote => Key::Quote,
        KeyCode::Semicolon => Key::Semicolon,
        KeyCode::Slash => Key::Slash,
        KeyCode::AltLeft => Key::AltLeft,
        KeyCode::AltRight => Key::AltRight,
        KeyCode::Backspace => Key::Backspace,
        KeyCode::CapsLock => Key::CapsLock,
        KeyCode::ContextMenu => Key::ContextMenu,
        KeyCode::ControlLeft => Key::ControlLeft,
        KeyCode::ControlRight => Key::ControlRight,
        KeyCode::Enter => Key::Enter,
        KeyCode::MetaLeft => Key::MetaLeft,
        KeyCode::MetaRight => Key::MetaRight,
        KeyCode::ShiftLeft => Key::ShiftLeft,
        KeyCode::ShiftRight => Key::ShiftRight,
        KeyCode::Space => Key::Space,
        KeyCode::Tab => Key::Tab,
        KeyCode::Convert => Key::Convert,
        KeyCode::KanaMode => Key::KanaMode,
        KeyCode::NonConvert => Key::NonConvert,
        KeyCode::Delete => Key::Delete,
        KeyCode::End => Key::End,
        KeyCode::Help => Key::Help,
        KeyCode::Home => Key::Home,
        KeyCode::Insert => Key::Insert,
        KeyCode::PageDown => Key::PageDown,
        KeyCode::PageUp => Key::PageUp,
        KeyCode::ArrowDown => Key::ArrowDown,
        KeyCode::ArrowLeft => Key::ArrowLeft,
        KeyCode::ArrowRight => Key::ArrowRight,
        KeyCode::ArrowUp => Key::ArrowUp,
        KeyCode::NumLock => Key::NumLock,
        KeyCode::Numpad0 => Key::Numpad0,
        KeyCode::Numpad1 => Key::Numpad1,
        KeyCode::Numpad2 => Key::Numpad2,
        KeyCode::Numpad3 => Key::Numpad3,
        KeyCode::Numpad4 => Key::Numpad4,
        KeyCode::Numpad5 => Key::Numpad5,
        KeyCode::Numpad6 => Key::Numpad6,
        KeyCode::Numpad7 => Key::Numpad7,
        KeyCode::Numpad8 => Key::Numpad8,
        KeyCode::Numpad9 => Key::Numpad9,
        KeyCode::NumpadAdd => Key::NumpadAdd,
        KeyCode::NumpadBackspace => Key::NumpadBackspace,
        KeyCode::NumpadClear => Key::NumpadClear,
        KeyCode::NumpadClearEntry => Key::NumpadClearEntry,
        KeyCode::NumpadComma => Key::NumpadComma,
        KeyCode::NumpadDecimal => Key::NumpadDecimal,
        KeyCode::NumpadDivide => Key::NumpadDivide,
        KeyCode::NumpadEnter => Key::NumpadEnter,
        KeyCode::NumpadEqual => Key::NumpadEqual,
        KeyCode::NumpadMemoryAdd => Key::NumpadMemoryAdd,
        KeyCode::NumpadMemoryClear => Key::NumpadMemoryClear,
        KeyCode::NumpadMemoryRecall => Key::NumpadMemoryRecall,
        KeyCode::NumpadMemoryStore => Key::NumpadMemoryStore,
        KeyCode::NumpadMemorySubtract => Key::NumpadMemorySubtract,
        KeyCode::NumpadMultiply => Key::NumpadMultiply,
        KeyCode::NumpadParenLeft => Key::NumpadParenLeft,
        KeyCode::NumpadParenRight => Key::NumpadParenRight,
        KeyCode::NumpadSubtract => Key::NumpadSubtract,
        KeyCode::Escape => Key::Escape,
        KeyCode::Fn => Key::Fn,
        KeyCode::FnLock => Key::FnLock,
        KeyCode::PrintScreen => Key::PrintScreen,
        KeyCode::ScrollLock => Key::ScrollLock,
        KeyCode::Pause => Key::Pause,
        KeyCode::BrowserBack => Key::BrowserBack,
        KeyCode::BrowserFavorites => Key::BrowserFavorites,
        KeyCode::BrowserForward => Key::BrowserForward,
        KeyCode::BrowserHome => Key::BrowserHome,
        KeyCode::BrowserRefresh => Key::BrowserRefresh,
        KeyCode::BrowserSearch => Key::BrowserSearch,
        KeyCode::BrowserStop => Key::BrowserStop,
        KeyCode::Eject => Key::Eject,
        KeyCode::LaunchApp1 => Key::LaunchApp1,
        KeyCode::LaunchApp2 => Key::LaunchApp2,
        KeyCode::LaunchMail => Key::LaunchMail,
        KeyCode::MediaPlayPause => Key::MediaPlayPause,
        KeyCode::MediaSelect => Key::MediaSelect,
        KeyCode::MediaStop => Key::MediaStop,
        KeyCode::MediaTrackNext => Key::MediaTrackNext,
        KeyCode::MediaTrackPrevious => Key::MediaTrackPrevious,
        KeyCode::Power => Key::Power,
        KeyCode::Sleep => Key::Sleep,
        KeyCode::AudioVolumeDown => Key::AudioVolumeDown,
        KeyCode::AudioVolumeMute => Key::AudioVolumeMute,
        KeyCode::AudioVolumeUp => Key::AudioVolumeUp,
        KeyCode::WakeUp => Key::WakeUp,
        KeyCode::Copy => Key::Copy,
        KeyCode::Cut => Key::Cut,
        KeyCode::Paste => Key::Paste,
        KeyCode::F1 => Key::F1,
        KeyCode::F2 => Key::F2,
        KeyCode::F3 => Key::F3,
        KeyCode::F4 => Key::F4,
        KeyCode::F5 => Key::F5,
        KeyCode::F6 => Key::F6,
        KeyCode::F7 => Key::F7,
        KeyCode::F8 => Key::F8,
        KeyCode::F9 => Key::F9,
        KeyCode::F10 => Key::F10,
        KeyCode::F11 => Key::F11,
        KeyCode::F12 => Key::F12,
        KeyCode::F13 => Key::F13,
        KeyCode::F14 => Key::F14,
        KeyCode::F15 => Key::F15,
        KeyCode::F16 => Key::F16,
        KeyCode::F17 => Key::F17,
        KeyCode::F18 => Key::F18,
        KeyCode::F19 => Key::F19,
        KeyCode::F20 => Key::F20,
        KeyCode::F21 => Key::F21,
        KeyCode::F22 => Key::F22,
        KeyCode::F23 => Key::F23,
        KeyCode::F24 => Key::F24,
        KeyCode::F25 => Key::F25,
        _ => Key::Unidentified,
    }
}
