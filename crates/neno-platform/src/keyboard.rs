//! Keyboard input: winit key events translated into libghostty-vt key
//! events, ready for its key encoder.

use neno_vt::{Key, KeyAction, KeyEvent, Mods};
use winit::event::{ElementState, KeyEvent as WinitKeyEvent};
use winit::keyboard::{
    Key as Logical, KeyCode, KeyLocation, ModifiersState, NamedKey, PhysicalKey,
};

/// Turns winit key events into [`neno_vt::KeyEvent`]s, keeping the state
/// winit doesn't give:
///
/// - which side's modifier is held (winit's `ModifiersChanged` never says
///   on X11 or Wayland), and a modifier key's own modifier, which the
///   display server reports only after the key event (Kitty keyboard
///   protocol: pressed with its modifier, released without);
/// - Caps Lock and Num Lock, which winit doesn't report: toggled by their
///   keys, and corrected from what letters and numpad keys type;
/// - dead-key and compose sequences: the keys in them type nothing, and
///   the text they compose is sent as text, not as the last key.
#[derive(Clone, Debug, Default)]
pub struct Keyboard {
    state: ModifiersState,
    /// Modifier keys held down, by physical key.
    held: Held,
    caps_lock: bool,
    num_lock: bool,
    /// A dead-key or compose sequence is in progress.
    composing: bool,
    /// Keys whose press was part of a sequence: their releases aren't
    /// keys of their own.
    composed: Vec<KeyCode>,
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

    /// Forgets the keys held down and any sequence in progress, which the
    /// window no longer sees once it lost focus.
    pub fn focus_lost(&mut self) {
        self.held = Held::default();
        self.state = ModifiersState::empty();
        self.composing = false;
        self.composed.clear();
    }

    /// The modifiers active now.
    pub fn mods(&self) -> Mods {
        self.mods_for(None)
    }

    /// The modifiers for an event of a modifier key: its own modifier is
    /// on while it is pressed and off when it is released, whatever the
    /// display server said before the key.
    fn mods_for(&self, key: Option<(Modifier, bool)>) -> Mods {
        let mut mods = Mods::empty();
        let h = &self.held;
        let sided = [
            (ModKind::Shift, self.state.shift_key(), h.shift),
            (ModKind::Ctrl, self.state.control_key(), h.ctrl),
            (ModKind::Alt, self.state.alt_key(), h.alt),
            (ModKind::Super, self.state.meta_key(), h.meta),
        ];
        for (kind, active, [left, right]) in sided {
            let (bit, right_bit) = kind.bits();
            match key {
                Some((m, pressed)) if m.kind == kind => {
                    if pressed {
                        mods |= bit;
                        if m.right {
                            mods |= right_bit;
                        }
                    }
                }
                _ if active => {
                    mods |= bit;
                    if right && !left {
                        mods |= right_bit;
                    }
                }
                _ => {}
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
        let modifier = Modifier::of(event);
        self.track(event, modifier, pressed);
        if pressed {
            self.learn_locks(event);
        }
        let action = match (pressed, event.repeat) {
            (false, _) => KeyAction::Release,
            (true, true) => KeyAction::Repeat,
            (true, false) => KeyAction::Press,
        };
        let mut key = match (code, &event.logical_key) {
            // The compose key is no key of its own for programs.
            (_, Logical::Named(NamedKey::Compose)) | (None, _) => Key::Unidentified,
            (Some(code), _) => key(code, event),
        };
        // Text the key typed, without control characters (the encoder
        // makes those from the key and modifiers). Releases type nothing.
        let typed = match &event.text {
            Some(text) if pressed && !text.chars().any(|c| c.is_control()) => text.as_str(),
            _ => "",
        };
        let mut unshifted = match &event.key_without_modifiers {
            Logical::Character(s) => {
                let mut chars = s.chars();
                chars.next().filter(|_| chars.next().is_none())
            }
            _ => None,
        };
        let mut text = typed.to_owned();
        let in_sequence = pressed && in_sequence(event);
        let composing = if in_sequence {
            // A dead key, the compose key, or a key inside a sequence (or
            // one that cancelled it): it types nothing by itself.
            self.composing = true;
            text.clear();
            true
        } else if !pressed {
            // The release of a key that was part of a sequence.
            let found = code.and_then(|code| self.composed.iter().position(|c| *c == code));
            found.map(|i| self.composed.swap_remove(i)).is_some()
        } else {
            let base = match &event.key_without_modifiers {
                Logical::Character(s) => s.to_lowercase(),
                _ => String::new(),
            };
            // The text a sequence composed (not just the key's own
            // character, as after a sequence that was cancelled): send it
            // as text, not as the key that ended the sequence.
            if std::mem::take(&mut self.composing)
                && !text.is_empty()
                && text.to_lowercase() != base
            {
                key = Key::Unidentified;
                unshifted = None;
                self.remember_composed(code);
            }
            false
        };
        if in_sequence {
            self.remember_composed(code);
        }
        let mods = self.mods_for(modifier.map(|m| (m, pressed)));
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

    fn remember_composed(&mut self, code: Option<KeyCode>) {
        if let Some(code) = code
            && !self.composed.contains(&code)
        {
            self.composed.push(code);
        }
    }

    /// Follows modifier keys held and the lock keys, by what the keys
    /// are on the layout (a Caps Lock key mapped to Control is a Control
    /// key).
    fn track(&mut self, event: &WinitKeyEvent, modifier: Option<Modifier>, pressed: bool) {
        let toggle = pressed && !event.repeat;
        match &event.logical_key {
            Logical::Named(NamedKey::CapsLock) if toggle => self.caps_lock = !self.caps_lock,
            Logical::Named(NamedKey::NumLock) if toggle => self.num_lock = !self.num_lock,
            _ => {}
        }
        let Some(modifier) = modifier else {
            return;
        };
        let h = &mut self.held;
        let sides = match modifier.kind {
            ModKind::Shift => &mut h.shift,
            ModKind::Ctrl => &mut h.ctrl,
            ModKind::Alt => &mut h.alt,
            ModKind::Super => &mut h.meta,
        };
        sides[usize::from(modifier.right)] = pressed;
    }

    /// Corrects Caps Lock and Num Lock, unknown when the window opened,
    /// from what a key typed: a letter's case against Shift, and whether
    /// a numpad digit key typed its digit.
    fn learn_locks(&mut self, event: &WinitKeyEvent) {
        let shift = self.state.shift_key();
        let base = match &event.key_without_modifiers {
            Logical::Character(s) => single_char(s),
            _ => None,
        };
        let typed = event.text.as_deref().and_then(single_char);
        if let (Some(base), Some(typed)) = (base, typed)
            && base.is_lowercase()
            && typed.to_lowercase().eq(base.to_lowercase())
        {
            self.caps_lock = typed.is_uppercase() != shift;
        }
        let digit_key = matches!(
            event.physical_key,
            PhysicalKey::Code(
                KeyCode::Numpad0
                    | KeyCode::Numpad1
                    | KeyCode::Numpad2
                    | KeyCode::Numpad3
                    | KeyCode::Numpad4
                    | KeyCode::Numpad5
                    | KeyCode::Numpad6
                    | KeyCode::Numpad7
                    | KeyCode::Numpad8
                    | KeyCode::Numpad9
                    | KeyCode::NumpadDecimal
            )
        );
        if digit_key && !shift {
            match &event.logical_key {
                Logical::Character(_) => self.num_lock = true,
                Logical::Named(_) => self.num_lock = false,
                _ => {}
            }
        }
    }
}

/// A modifier key's kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ModKind {
    Shift,
    Ctrl,
    Alt,
    Super,
}

/// A modifier key, and which side it is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Modifier {
    kind: ModKind,
    right: bool,
}

impl Modifier {
    /// The modifier a key event is for: by its meaning on the layout and
    /// the side winit reports.
    fn of(event: &WinitKeyEvent) -> Option<Modifier> {
        let kind = match event.logical_key {
            Logical::Named(NamedKey::Shift) => ModKind::Shift,
            Logical::Named(NamedKey::Control) => ModKind::Ctrl,
            Logical::Named(NamedKey::Alt) => ModKind::Alt,
            #[allow(deprecated)]
            Logical::Named(NamedKey::Meta | NamedKey::Super | NamedKey::Hyper) => ModKind::Super,
            _ => return None,
        };
        Some(Modifier {
            kind,
            right: event.location == KeyLocation::Right,
        })
    }
}

impl ModKind {
    /// The modifier's bit, and its right-hand bit.
    fn bits(self) -> (Mods, Mods) {
        match self {
            ModKind::Shift => (Mods::SHIFT, Mods::SHIFT_RIGHT),
            ModKind::Ctrl => (Mods::CTRL, Mods::CTRL_RIGHT),
            ModKind::Alt => (Mods::ALT, Mods::ALT_RIGHT),
            ModKind::Super => (Mods::SUPER, Mods::SUPER_RIGHT),
        }
    }
}

fn single_char(s: &str) -> Option<char> {
    let mut chars = s.chars();
    chars.next().filter(|_| chars.next().is_none())
}

/// Whether a pressed key is part of a dead-key or compose sequence rather
/// than a key of its own: a dead key, the compose key, or what winit's
/// xkbcommon compose gives for a key inside a sequence or one that
/// cancelled it (no text and no logical key, though the key has a
/// character on the layout).
fn in_sequence(event: &WinitKeyEvent) -> bool {
    match &event.logical_key {
        Logical::Dead(_) | Logical::Named(NamedKey::Compose) => true,
        Logical::Unidentified(_) => {
            event.text.is_none() && matches!(event.key_without_modifiers, Logical::Character(_))
        }
        _ => false,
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
