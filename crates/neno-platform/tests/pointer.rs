//! Pointer input from winit becomes neno's pointer events: positions in
//! physical pixels, buttons, wheel and touchpad scrolling, with the
//! modifiers held and a time for double-clicks.

use std::time::Duration;

use neno_platform::{MouseButton, Pointer, PointerAction, PointerEvent, ScrollDelta};
use neno_vt::Mods;
use winit::dpi::PhysicalPosition;
use winit::event::{
    ButtonSource, ElementState, MouseButton as WinitButton, MouseScrollDelta, PointerKind,
    PointerSource, ScrollSource, TouchPhase, WindowEvent,
};

fn moved(x: f64, y: f64) -> WindowEvent {
    WindowEvent::PointerMoved {
        device_id: None,
        position: PhysicalPosition::new(x, y),
        primary: true,
        source: PointerSource::Mouse,
    }
}

fn button(state: ElementState, button: WinitButton, x: f64, y: f64) -> WindowEvent {
    WindowEvent::PointerButton {
        device_id: None,
        state,
        position: PhysicalPosition::new(x, y),
        primary: true,
        button: ButtonSource::Mouse(button),
        is_macos_activation_click: false,
    }
}

fn wheel(delta: MouseScrollDelta) -> WindowEvent {
    WindowEvent::MouseWheel {
        device_id: None,
        delta,
        phase: TouchPhase::Moved,
        source: ScrollSource::Wheel,
    }
}

fn at(x: f64, y: f64, action: PointerAction) -> PointerEvent {
    PointerEvent {
        x,
        y,
        action,
        mods: Mods::empty(),
        time: Duration::ZERO,
    }
}

fn translate(pointer: &mut Pointer, event: &WindowEvent) -> Option<PointerEvent> {
    pointer.event(event, Mods::empty(), Duration::ZERO)
}

#[test]
fn moves_and_buttons_carry_their_position() {
    let mut p = Pointer::new();
    assert_eq!(
        translate(&mut p, &moved(10.5, 20.0)),
        Some(at(10.5, 20.0, PointerAction::Moved))
    );
    assert_eq!(
        translate(
            &mut p,
            &button(ElementState::Pressed, WinitButton::Left, 11.0, 21.0)
        ),
        Some(at(11.0, 21.0, PointerAction::Pressed(MouseButton::Left)))
    );
    assert_eq!(
        translate(
            &mut p,
            &button(ElementState::Released, WinitButton::Left, 12.0, 22.0)
        ),
        Some(at(12.0, 22.0, PointerAction::Released(MouseButton::Left)))
    );
    for (winit, ours) in [
        (WinitButton::Middle, MouseButton::Middle),
        (WinitButton::Right, MouseButton::Right),
        (WinitButton::Back, MouseButton::Back),
        (WinitButton::Forward, MouseButton::Forward),
        (WinitButton::Button6, MouseButton::Other(6)),
    ] {
        assert_eq!(
            translate(&mut p, &button(ElementState::Pressed, winit, 1.0, 2.0)),
            Some(at(1.0, 2.0, PointerAction::Pressed(ours)))
        );
    }
}

#[test]
fn the_wheel_scrolls_where_the_pointer_is() {
    let mut p = Pointer::new();
    // Nowhere yet: no position to scroll at.
    assert_eq!(
        translate(&mut p, &wheel(MouseScrollDelta::LineDelta(0.0, 1.0))),
        None
    );
    translate(&mut p, &moved(30.0, 40.0));
    assert_eq!(
        translate(&mut p, &wheel(MouseScrollDelta::LineDelta(0.0, 1.0))),
        Some(at(
            30.0,
            40.0,
            PointerAction::Scrolled(ScrollDelta::Lines { x: 0.0, y: 1.0 })
        ))
    );
    // Touchpads scroll by pixels.
    assert_eq!(
        translate(
            &mut p,
            &wheel(MouseScrollDelta::PixelDelta(PhysicalPosition::new(
                -3.0, 7.5
            )))
        ),
        Some(at(
            30.0,
            40.0,
            PointerAction::Scrolled(ScrollDelta::Pixels { x: -3.0, y: 7.5 })
        ))
    );
}

#[test]
fn leaving_the_window_forgets_the_position() {
    let mut p = Pointer::new();
    translate(&mut p, &moved(5.0, 5.0));
    let left = WindowEvent::PointerLeft {
        device_id: None,
        position: Some(PhysicalPosition::new(-1.0, 5.0)),
        primary: true,
        kind: PointerKind::Mouse,
    };
    assert_eq!(
        translate(&mut p, &left),
        Some(at(-1.0, 5.0, PointerAction::Left))
    );
    assert_eq!(
        translate(&mut p, &wheel(MouseScrollDelta::LineDelta(0.0, -1.0))),
        None
    );
    // Entering is a move.
    let entered = WindowEvent::PointerEntered {
        device_id: None,
        position: PhysicalPosition::new(3.0, 4.0),
        primary: true,
        kind: PointerKind::Mouse,
    };
    assert_eq!(
        translate(&mut p, &entered),
        Some(at(3.0, 4.0, PointerAction::Moved))
    );
}

#[test]
fn only_the_primary_pointer_counts() {
    let mut p = Pointer::new();
    let second_finger = WindowEvent::PointerMoved {
        device_id: None,
        position: PhysicalPosition::new(1.0, 1.0),
        primary: false,
        source: PointerSource::Mouse,
    };
    assert_eq!(translate(&mut p, &second_finger), None);
    assert_eq!(translate(&mut p, &WindowEvent::Focused(true)), None);
}

#[test]
fn modifiers_and_time_are_attached() {
    let mut p = Pointer::new();
    let event = p
        .event(
            &button(ElementState::Pressed, WinitButton::Left, 1.0, 1.0),
            Mods::SHIFT,
            Duration::from_millis(1500),
        )
        .unwrap();
    assert_eq!(event.mods, Mods::SHIFT);
    assert_eq!(event.time, Duration::from_millis(1500));
}

#[test]
fn the_widget_kit_gets_its_kind_of_event() {
    use neno_render::ui::{PointerButton, PointerEvent as Ui};
    let time = Duration::from_millis(7);
    let event = |action| PointerEvent {
        x: 1.0,
        y: 2.0,
        action,
        mods: Mods::empty(),
        time,
    };
    assert_eq!(
        event(PointerAction::Moved).for_widgets(20.0),
        Some(Ui::Moved { x: 1.0, y: 2.0 })
    );
    assert_eq!(
        event(PointerAction::Pressed(MouseButton::Right)).for_widgets(20.0),
        Some(Ui::Pressed {
            x: 1.0,
            y: 2.0,
            button: PointerButton::Right,
            time
        })
    );
    assert_eq!(
        event(PointerAction::Released(MouseButton::Middle)).for_widgets(20.0),
        Some(Ui::Released {
            x: 1.0,
            y: 2.0,
            button: PointerButton::Middle
        })
    );
    assert_eq!(
        event(PointerAction::Pressed(MouseButton::Back)).for_widgets(20.0),
        None
    );
    assert_eq!(
        event(PointerAction::Scrolled(ScrollDelta::Pixels {
            x: 0.0,
            y: 40.0
        }))
        .for_widgets(20.0),
        Some(Ui::Scrolled {
            x: 1.0,
            y: 2.0,
            lines: 2.0
        })
    );
    assert_eq!(event(PointerAction::Left).for_widgets(20.0), Some(Ui::Left));
}
