//! Pointer input: winit's mouse, touchpad, touch and pen events
//! translated into [`PointerEvent`]s in physical pixels.

use std::time::Duration;

use neno_vt::Mods;
use winit::event::WindowEvent;
use winit::event::{ButtonSource, ElementState, MouseButton as WinitButton, MouseScrollDelta};

/// A pointer event, in physical pixels from the window's top-left corner.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PointerEvent {
    /// Position.
    pub x: f64,
    /// Position.
    pub y: f64,
    /// What happened.
    pub action: PointerAction,
    /// The keyboard modifiers held.
    pub mods: Mods,
    /// When, since the window opened (compare it between events, for
    /// double-clicks).
    pub time: Duration,
}

/// What the pointer did.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum PointerAction {
    /// It moved (or entered the window).
    Moved,
    /// A button went down.
    Pressed(MouseButton),
    /// A button came up.
    Released(MouseButton),
    /// A wheel or touchpad scrolled.
    Scrolled(ScrollDelta),
    /// It left the window (a drag can still go on outside).
    Left,
}

/// A pointer button.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MouseButton {
    /// The primary button (also a touch or a pen tip).
    Left,
    /// The wheel button.
    Middle,
    /// The secondary button.
    Right,
    /// The first side button.
    Back,
    /// The second side button.
    Forward,
    /// Buttons 6 and up.
    Other(u8),
}

/// How far a wheel or touchpad scrolled. Positive `y` scrolls up (towards
/// the top of the content), positive `x` left, as winit reports it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ScrollDelta {
    /// Wheel notches (lines).
    Lines {
        /// Sideways.
        x: f64,
        /// Up and down.
        y: f64,
    },
    /// Pixels (touchpads).
    Pixels {
        /// Sideways.
        x: f64,
        /// Up and down.
        y: f64,
    },
}

impl PointerEvent {
    /// This event as the widget kit takes it (`neno_render::ui`, for
    /// `WindowUi::pointer`), with touchpad pixels turned into lines of
    /// `line_height` pixels. `None` for what the widgets don't use (extra
    /// buttons, sideways scrolling).
    pub fn for_widgets(&self, line_height: f64) -> Option<neno_render::ui::PointerEvent> {
        use neno_render::ui::{PointerButton, PointerEvent as Ui};
        let (x, y) = (self.x, self.y);
        let button = |button| match button {
            MouseButton::Left => Some(PointerButton::Left),
            MouseButton::Middle => Some(PointerButton::Middle),
            MouseButton::Right => Some(PointerButton::Right),
            _ => None,
        };
        Some(match self.action {
            PointerAction::Moved => Ui::Moved { x, y },
            PointerAction::Pressed(b) => Ui::Pressed {
                x,
                y,
                button: button(b)?,
                time: self.time,
            },
            PointerAction::Released(b) => Ui::Released {
                x,
                y,
                button: button(b)?,
            },
            PointerAction::Scrolled(delta) => {
                let lines = match delta {
                    ScrollDelta::Lines { y, .. } => y,
                    ScrollDelta::Pixels { y, .. } => y / line_height.max(1.0),
                };
                if lines == 0.0 {
                    return None;
                }
                Ui::Scrolled { x, y, lines }
            }
            PointerAction::Left => Ui::Left,
        })
    }
}

/// Turns winit's pointer events into [`PointerEvent`]s, keeping where the
/// pointer is (winit's wheel events don't say). Only the primary pointer
/// counts: the mouse, or the first finger.
#[derive(Clone, Debug, Default)]
pub struct Pointer {
    position: Option<(f64, f64)>,
}

impl Pointer {
    /// A pointer outside the window.
    pub fn new() -> Pointer {
        Pointer::default()
    }

    /// Where the pointer is, if it is over the window.
    pub fn position(&self) -> Option<(f64, f64)> {
        self.position
    }

    /// Translates a winit window event; `None` for events that aren't
    /// about the primary pointer, and for scrolling before the pointer
    /// was seen over the window.
    pub fn event(
        &mut self,
        event: &WindowEvent,
        mods: Mods,
        time: Duration,
    ) -> Option<PointerEvent> {
        let (x, y, action) = match event {
            WindowEvent::PointerMoved {
                position,
                primary: true,
                ..
            }
            | WindowEvent::PointerEntered {
                position,
                primary: true,
                ..
            } => (position.x, position.y, PointerAction::Moved),
            WindowEvent::PointerButton {
                state,
                position,
                primary: true,
                button,
                ..
            } => {
                let button = mouse_button(button)?;
                let action = match state {
                    ElementState::Pressed => PointerAction::Pressed(button),
                    ElementState::Released => PointerAction::Released(button),
                };
                (position.x, position.y, action)
            }
            WindowEvent::MouseWheel { delta, .. } => {
                let (x, y) = self.position?;
                let delta = match *delta {
                    MouseScrollDelta::LineDelta(x, y) => ScrollDelta::Lines {
                        x: f64::from(x),
                        y: f64::from(y),
                    },
                    MouseScrollDelta::PixelDelta(p) => ScrollDelta::Pixels { x: p.x, y: p.y },
                    _ => return None,
                };
                (x, y, PointerAction::Scrolled(delta))
            }
            WindowEvent::PointerLeft {
                position,
                primary: true,
                ..
            } => {
                let last = self.position.take();
                let (x, y) = position
                    .map(|p| (p.x, p.y))
                    .or(last)
                    .unwrap_or((-1.0, -1.0));
                return Some(PointerEvent {
                    x,
                    y,
                    action: PointerAction::Left,
                    mods,
                    time,
                });
            }
            _ => return None,
        };
        self.position = Some((x, y));
        Some(PointerEvent {
            x,
            y,
            action,
            mods,
            time,
        })
    }
}

fn mouse_button(button: &ButtonSource) -> Option<MouseButton> {
    Some(match button.clone().mouse_button()? {
        WinitButton::Left => MouseButton::Left,
        WinitButton::Middle => MouseButton::Middle,
        WinitButton::Right => MouseButton::Right,
        WinitButton::Back => MouseButton::Back,
        WinitButton::Forward => MouseButton::Forward,
        other => MouseButton::Other(other as u8 + 1),
    })
}
