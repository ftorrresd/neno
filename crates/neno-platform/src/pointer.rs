//! Pointer (mouse) events: winit's pointer events as the widget kit's
//! [`PointerEvent`]s, in physical pixels from the window's top-left
//! corner, with the modifiers held.
//!
//! The minimum ticket 24 (selection) needs; ticket 23 (mouse reporting)
//! builds on it.

use std::time::Instant;

use neno_render::ui::{PointerButton, PointerEvent};
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};

/// Pixels of a touchpad's smooth scrolling that make one line.
const PIXELS_PER_LINE: f64 = 20.0;

/// The pointer event a winit event is, if it is one. `origin` is when the
/// event loop started: press times count from it. `last` is where the
/// pointer last moved to: wheel events don't say.
pub(crate) fn translate(
    event: &WindowEvent,
    origin: Instant,
    last: (f64, f64),
) -> Option<PointerEvent> {
    Some(match event {
        WindowEvent::PointerMoved {
            position,
            primary: true,
            ..
        } => PointerEvent::Moved {
            x: position.x,
            y: position.y,
        },
        WindowEvent::PointerButton {
            state,
            position,
            primary: true,
            button,
            ..
        } => {
            let button = match button.clone().mouse_button()? {
                MouseButton::Left => PointerButton::Left,
                MouseButton::Middle => PointerButton::Middle,
                MouseButton::Right => PointerButton::Right,
                _ => return None,
            };
            match state {
                ElementState::Pressed => PointerEvent::Pressed {
                    x: position.x,
                    y: position.y,
                    button,
                    time: origin.elapsed(),
                },
                ElementState::Released => PointerEvent::Released {
                    x: position.x,
                    y: position.y,
                    button,
                },
            }
        }
        WindowEvent::PointerLeft { primary: true, .. } => PointerEvent::Left,
        WindowEvent::MouseWheel { delta, .. } => {
            let lines = match delta {
                MouseScrollDelta::LineDelta(_, y) => f64::from(*y),
                MouseScrollDelta::PixelDelta(position) => position.y / PIXELS_PER_LINE,
                _ => return None,
            };
            PointerEvent::Scrolled {
                x: last.0,
                y: last.1,
                lines,
            }
        }
        _ => return None,
    })
}
