//! Mouse events become the reports a program asked for: nothing until it
//! turns mouse tracking on, then the tracking mode (X10, normal, button
//! events, any event) and format (X10, UTF-8, SGR, URxvt, SGR pixels) it
//! set decide the bytes. Expected bytes follow xterm's ctlseqs.

use neno_vt::{Mods, MouseAction, MouseButton, MouseEncoder, MouseEvent, MouseGeometry, Terminal};

/// 10 × 20 pixel cells with 4 pixels of padding, an 80 × 24 grid.
const GEOMETRY: MouseGeometry = MouseGeometry {
    width: 4 + 80 * 10 + 4,
    height: 4 + 24 * 20 + 4,
    cell_width: 10,
    cell_height: 20,
    padding_left: 4,
    padding_top: 4,
    padding_right: 4,
    padding_bottom: 4,
};

/// The middle of cell (`col`, `row`), counted from 0.
fn at(col: u32, row: u32) -> (f32, f32) {
    ((4 + col * 10 + 5) as f32, (4 + row * 20 + 10) as f32)
}

fn event(action: MouseAction, button: Option<MouseButton>, cell: (u32, u32)) -> MouseEvent {
    let (x, y) = at(cell.0, cell.1);
    MouseEvent {
        action,
        button,
        mods: Mods::empty(),
        x,
        y,
    }
}

fn press(button: MouseButton, cell: (u32, u32)) -> MouseEvent {
    event(MouseAction::Press, Some(button), cell)
}

fn release(button: MouseButton, cell: (u32, u32)) -> MouseEvent {
    event(MouseAction::Release, Some(button), cell)
}

fn motion(button: Option<MouseButton>, cell: (u32, u32)) -> MouseEvent {
    event(MouseAction::Motion, button, cell)
}

/// An encoder following a terminal that received `modes`.
struct Program {
    terminal: Terminal,
    encoder: MouseEncoder,
}

impl Program {
    fn new(modes: &[u8]) -> Program {
        let mut terminal = Terminal::new(80, 24).unwrap();
        terminal.write(modes);
        let mut encoder = MouseEncoder::new().unwrap();
        encoder.set_geometry(&GEOMETRY).unwrap();
        Program { terminal, encoder }
    }

    fn send(&mut self, event: &MouseEvent) -> Vec<u8> {
        self.encoder.sync(&self.terminal);
        let mut out = Vec::new();
        self.encoder.encode(event, &mut out).unwrap();
        out
    }
}

#[test]
fn nothing_is_reported_until_a_program_asks() {
    let mut p = Program::new(b"");
    assert!(!p.terminal.mouse_tracking());
    assert_eq!(p.send(&press(MouseButton::Left, (4, 2))), b"");
    assert_eq!(p.send(&release(MouseButton::Left, (4, 2))), b"");
}

#[test]
fn normal_tracking_in_the_x10_format() {
    let mut p = Program::new(b"\x1b[?1000h");
    assert!(p.terminal.mouse_tracking());
    // Button 0, column 1, row 1, each plus 32.
    assert_eq!(p.send(&press(MouseButton::Left, (0, 0))), b"\x1b[M !!");
    // A release is button 3 in this format.
    assert_eq!(p.send(&release(MouseButton::Left, (0, 0))), b"\x1b[M#!!");
    // Normal tracking doesn't report motion.
    assert_eq!(p.send(&motion(None, (3, 3))), b"");
}

#[test]
fn sgr_reports_presses_and_releases_with_the_cell() {
    let mut p = Program::new(b"\x1b[?1000h\x1b[?1006h");
    assert_eq!(p.send(&press(MouseButton::Left, (4, 2))), b"\x1b[<0;5;3M");
    assert_eq!(p.send(&release(MouseButton::Left, (4, 2))), b"\x1b[<0;5;3m");
    assert_eq!(p.send(&press(MouseButton::Middle, (0, 0))), b"\x1b[<1;1;1M");
    assert_eq!(
        p.send(&press(MouseButton::Right, (79, 23))),
        b"\x1b[<2;80;24M"
    );
}

#[test]
fn modifiers_are_reported() {
    let mut p = Program::new(b"\x1b[?1000h\x1b[?1006h");
    let mut e = press(MouseButton::Left, (0, 0));
    e.mods = Mods::CTRL;
    assert_eq!(p.send(&e), b"\x1b[<16;1;1M");
    e.mods = Mods::ALT;
    assert_eq!(p.send(&e), b"\x1b[<8;1;1M");
    e.mods = Mods::SHIFT;
    assert_eq!(p.send(&e), b"\x1b[<4;1;1M");
}

#[test]
fn the_wheel_is_buttons_four_to_seven() {
    let mut p = Program::new(b"\x1b[?1000h\x1b[?1006h");
    assert_eq!(p.send(&press(MouseButton::Four, (1, 1))), b"\x1b[<64;2;2M");
    assert_eq!(p.send(&press(MouseButton::Five, (1, 1))), b"\x1b[<65;2;2M");
    assert_eq!(p.send(&press(MouseButton::Six, (1, 1))), b"\x1b[<66;2;2M");
    assert_eq!(p.send(&press(MouseButton::Seven, (1, 1))), b"\x1b[<67;2;2M");
}

#[test]
fn button_event_tracking_reports_drags_once_per_cell() {
    let mut p = Program::new(b"\x1b[?1002h\x1b[?1006h");
    // No button held: no motion report.
    assert_eq!(p.send(&motion(None, (2, 2))), b"");
    assert_eq!(p.send(&press(MouseButton::Left, (2, 2))), b"\x1b[<0;3;3M");
    p.encoder.set_any_button_pressed(true).unwrap();
    // Motion is button + 32.
    assert_eq!(
        p.send(&motion(Some(MouseButton::Left), (3, 2))),
        b"\x1b[<32;4;3M"
    );
    // Still in the same cell: nothing new.
    let mut same = motion(Some(MouseButton::Left), (3, 2));
    same.x += 2.0;
    assert_eq!(p.send(&same), b"");
    p.encoder.set_any_button_pressed(false).unwrap();
    assert_eq!(p.send(&release(MouseButton::Left, (3, 2))), b"\x1b[<0;4;3m");
}

#[test]
fn any_event_tracking_reports_motion_without_buttons() {
    let mut p = Program::new(b"\x1b[?1003h\x1b[?1006h");
    // No button: 3 + 32.
    assert_eq!(p.send(&motion(None, (5, 6))), b"\x1b[<35;6;7M");
}

#[test]
fn x10_mode_reports_presses_only() {
    let mut p = Program::new(b"\x1b[?9h");
    assert_eq!(p.send(&press(MouseButton::Left, (0, 0))), b"\x1b[M !!");
    assert_eq!(p.send(&release(MouseButton::Left, (0, 0))), b"");
}

#[test]
fn utf8_urxvt_and_sgr_pixel_formats() {
    // UTF-8: like X10, with coordinates past 95 as UTF-8 characters.
    let mut p = Program::new(b"\x1b[?1000h\x1b[?1005h");
    let mut out = b"\x1b[M ".to_vec();
    out.extend("\u{94}".as_bytes()); // column 116 + 32
    out.push(b'!');
    let (x, y) = at(115, 0);
    let far = MouseEvent {
        action: MouseAction::Press,
        button: Some(MouseButton::Left),
        mods: Mods::empty(),
        x,
        y,
    };
    p.encoder
        .set_geometry(&MouseGeometry {
            width: 4 + 200 * 10 + 4,
            ..GEOMETRY
        })
        .unwrap();
    p.terminal.resize(200, 24).unwrap();
    assert_eq!(p.send(&far), out);

    let mut p = Program::new(b"\x1b[?1000h\x1b[?1015h");
    assert_eq!(p.send(&press(MouseButton::Left, (4, 2))), b"\x1b[32;5;3M");

    // SGR pixels: positions in pixels, from the frame's top-left corner.
    let mut p = Program::new(b"\x1b[?1000h\x1b[?1016h");
    let e = MouseEvent {
        action: MouseAction::Press,
        button: Some(MouseButton::Left),
        mods: Mods::empty(),
        x: 49.0,
        y: 54.0,
    };
    let sent = String::from_utf8(p.send(&e)).unwrap();
    assert!(
        sent.starts_with("\x1b[<0;") && sent.ends_with('M'),
        "{sent:?}"
    );
}

#[test]
fn a_program_turning_tracking_off_stops_the_reports() {
    let mut p = Program::new(b"\x1b[?1000h\x1b[?1006h");
    assert_eq!(p.send(&press(MouseButton::Left, (0, 0))), b"\x1b[<0;1;1M");
    p.terminal.write(b"\x1b[?1000l");
    assert!(!p.terminal.mouse_tracking());
    assert_eq!(p.send(&release(MouseButton::Left, (0, 0))), b"");
}

#[test]
fn shift_capture_follows_xtshiftescape() {
    let mut t = Terminal::new(80, 24).unwrap();
    assert_eq!(t.mouse_shift_capture(), None);
    t.write(b"\x1b[>1s");
    assert_eq!(t.mouse_shift_capture(), Some(true));
    t.write(b"\x1b[>0s");
    assert_eq!(t.mouse_shift_capture(), Some(false));
}
