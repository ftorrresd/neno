//! Pieces several widgets draw: text fields, buttons and small icons.

use neno_vt::Rgb;
use unicode_segmentation::UnicodeSegmentation;

use crate::frame::{Frame, Rect, mix, unpack};

use super::colours::WidgetColours;
use super::metrics::line as hairline;
use super::paint::{self, Corners, TextStyle, UiPainter};
use super::text_field::TextField;

/// The bullet a password field shows for each character.
const BULLET: char = '•';

/// Draws a text field in `rect`: its text (bullets for a password), the
/// IME preedit underlined at the caret, the caret when focused, or the
/// placeholder when empty.
pub(crate) fn text_field(
    painter: &mut UiPainter,
    frame: &mut Frame,
    rect: Rect,
    field: &TextField,
    focused: bool,
    c: &WidgetColours,
    clip: Rect,
) {
    let radius = painter.px(4.0);
    paint::round_rect(frame, rect, radius, Corners::All, c.field, clip);
    if focused {
        paint::round_rect_outline(frame, rect, radius, painter.px(2.0).max(1), c.focus, clip);
    } else {
        paint::round_rect_outline(
            frame,
            rect,
            radius,
            hairline(painter.scale()),
            c.field_border,
            clip,
        );
    }
    let pad = painter.px(8.0);
    let inner = Rect::new(
        rect.x + pad,
        rect.y,
        rect.width.saturating_sub(2 * pad),
        rect.height,
    );
    let inner_clip = clip.intersect(inner);

    // What is shown: the text (or bullets) with the preedit spliced in at
    // the caret.
    let (shown, caret_in_shown) = if field.is_secret() {
        let before = field.text()[..field.caret()].graphemes(true).count();
        let total = field.text().graphemes(true).count();
        let bullets: String = std::iter::repeat_n(BULLET, total).collect();
        (bullets, before * BULLET.len_utf8())
    } else {
        let (before, after) = field.text().split_at(field.caret());
        (format!("{before}{}{after}", field.preedit()), before.len())
    };
    let top = rect.y as i32 + (rect.height as i32 - painter.line_height() as i32) / 2;

    if shown.is_empty() {
        if !field.placeholder().is_empty() {
            painter.text(
                frame,
                inner.x as i32,
                top,
                field.placeholder(),
                TextStyle::plain(c.field_dim),
                inner.width,
                inner_clip,
            );
        }
        if focused {
            caret(painter, frame, inner.x as i32, rect, c, inner_clip);
        }
        return;
    }

    // Scroll so the caret stays in view.
    let preedit_end = caret_in_shown + field.preedit().len();
    let caret_at = match field.preedit_cursor() {
        Some((_, end)) if !field.preedit().is_empty() => {
            caret_in_shown + end.min(field.preedit().len())
        }
        _ => preedit_end,
    };
    let caret_x = painter.text_width(&shown[..caret_at], false) as i32;
    let room = inner.width as i32 - painter.px(2.0) as i32;
    let scroll = (caret_x - room).max(0);
    let x = inner.x as i32 - scroll;
    let style = TextStyle::plain(c.field_text);
    // Draw without an ellipsis: the clip cuts the overflow.
    painter.text(frame, x, top, &shown, style, u32::MAX / 2, inner_clip);
    if !field.preedit().is_empty() {
        let from = painter.text_width(&shown[..caret_in_shown], false) as i32;
        let to = painter.text_width(&shown[..preedit_end], false) as i32;
        let underline_y = top + painter.line_height() as i32 - painter.px(1.0) as i32;
        paint::fill(
            frame,
            Rect::new(
                (x + from).max(0) as u32,
                underline_y.max(0) as u32,
                (to - from).max(0) as u32,
                hairline(painter.scale()),
            ),
            c.field_text,
            inner_clip,
        );
    }
    if focused {
        caret(painter, frame, x + caret_x, rect, c, inner_clip);
    }
}

fn caret(
    painter: &UiPainter,
    frame: &mut Frame,
    x: i32,
    rect: Rect,
    c: &WidgetColours,
    clip: Rect,
) {
    let h = painter.line_height() + painter.px(2.0);
    let top = rect.y + rect.height.saturating_sub(h) / 2;
    let w = painter.px(1.5).max(1);
    paint::fill(
        frame,
        Rect::new(x.max(0) as u32, top, w, h),
        c.field_text,
        clip,
    );
}

/// How a button is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ButtonLook {
    pub emphasised: bool,
    pub enabled: bool,
    pub hovered: bool,
    pub pressed: bool,
    pub focused: bool,
}

/// The width of a button labelled `label`.
pub(crate) fn button_width(painter: &mut UiPainter, label: &str) -> u32 {
    let text = painter.text_width(label, false);
    (text + 2 * painter.px(14.0)).max(painter.px(76.0))
}

/// Draws a push button.
pub(crate) fn button(
    painter: &mut UiPainter,
    frame: &mut Frame,
    rect: Rect,
    label: &str,
    look: ButtonLook,
    c: &WidgetColours,
    clip: Rect,
) {
    let radius = painter.px(5.0);
    let (bg, fg) = if look.emphasised && look.enabled {
        // The default button: the dialog's colours swapped.
        let bg = if look.pressed {
            mix(c.dialog_text, c.dialog, 70)
        } else if look.hovered {
            mix(c.dialog_text, c.dialog, 40)
        } else {
            c.dialog_text
        };
        (bg, c.dialog)
    } else {
        let bg = if !look.enabled {
            c.button
        } else if look.pressed {
            c.button_pressed
        } else if look.hovered {
            c.button_hover
        } else {
            c.button
        };
        (
            bg,
            if look.enabled {
                c.dialog_text
            } else {
                c.dialog_dim
            },
        )
    };
    paint::round_rect(frame, rect, radius, Corners::All, bg, clip);
    if look.focused {
        // Outside the button, with a gap, so it shows on any button colour.
        let ring = painter.px(2.0).max(1);
        let gap = painter.px(3.0);
        let around = Rect::new(
            rect.x.saturating_sub(gap),
            rect.y.saturating_sub(gap),
            rect.width + 2 * gap,
            rect.height + 2 * gap,
        );
        paint::round_rect_outline(frame, around, radius + gap, ring, c.focus, clip);
    }
    let width = painter.text_width(label, false).min(rect.width);
    let text_rect = Rect::new(
        rect.x + (rect.width - width) / 2,
        rect.y,
        width,
        rect.height,
    );
    painter.text_in(frame, text_rect, label, TextStyle::plain(fg), clip);
}

/// An × of `size` pixels centred in `rect`.
pub(crate) fn cross(
    painter: &UiPainter,
    frame: &mut Frame,
    rect: Rect,
    size: f64,
    color: Rgb,
    clip: Rect,
) {
    let (cx, cy) = centre(rect);
    let h = painter.px(size) as f32 / 2.0;
    let t = (1.25 * painter.scale()) as f32;
    paint::line(frame, (cx - h, cy - h), (cx + h, cy + h), t, color, clip);
    paint::line(frame, (cx - h, cy + h), (cx + h, cy - h), t, color, clip);
}

/// A + of `size` pixels centred in `rect`.
pub(crate) fn plus(
    painter: &UiPainter,
    frame: &mut Frame,
    rect: Rect,
    size: f64,
    color: Rgb,
    clip: Rect,
) {
    let (cx, cy) = centre(rect);
    let h = painter.px(size) as f32 / 2.0;
    let t = (1.25 * painter.scale()) as f32;
    paint::line(frame, (cx - h, cy), (cx + h, cy), t, color, clip);
    paint::line(frame, (cx, cy - h), (cx, cy + h), t, color, clip);
}

/// Which way a chevron points.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Direction {
    Left,
    Right,
    Down,
}

/// A chevron (‹ › ⌄) of `size` pixels centred in `rect`.
pub(crate) fn chevron(
    painter: &UiPainter,
    frame: &mut Frame,
    rect: Rect,
    size: f64,
    direction: Direction,
    color: Rgb,
    clip: Rect,
) {
    let (cx, cy) = centre(rect);
    let h = painter.px(size) as f32 / 2.0;
    let q = h / 2.0;
    let t = (1.25 * painter.scale()) as f32;
    let (a, b, d) = match direction {
        Direction::Left => ((cx + q, cy - h), (cx - q, cy), (cx + q, cy + h)),
        Direction::Right => ((cx - q, cy - h), (cx + q, cy), (cx - q, cy + h)),
        Direction::Down => ((cx - h, cy - q), (cx, cy + q), (cx + h, cy - q)),
    };
    paint::line(frame, a, b, t, color, clip);
    paint::line(frame, b, d, t, color, clip);
}

/// The Alert marker: a dot in the Theme's yellow. Where the yellow is too
/// close to what is under it (below 3:1, WCAG's minimum for markers), the
/// dot gets a ring in whichever of the terminal's colours stands out.
pub(crate) fn alert_dot(
    painter: &UiPainter,
    frame: &mut Frame,
    cx: f32,
    cy: f32,
    c: &WidgetColours,
    clip: Rect,
) {
    let r = (3.5 * painter.scale()) as f32;
    let (px, py) = (cx.max(0.0) as u32, cy.max(0.0) as u32);
    if px < frame.width() && py < frame.height() {
        let under = theme_rgb(unpack(frame.pixel(px, py)));
        let alert = theme_rgb(c.alert);
        if alert.contrast_ratio(under) < 3.0 {
            let (dark, light) = (theme_rgb(c.active_tab), theme_rgb(c.active_tab_text));
            let ring = if dark.contrast_ratio(under) >= light.contrast_ratio(under) {
                c.active_tab
            } else {
                c.active_tab_text
            };
            let t = (1.25 * painter.scale()) as f32;
            paint::circle(frame, cx, cy, r + t, ring, clip);
        }
    }
    paint::circle(frame, cx, cy, r, c.alert, clip);
}

fn theme_rgb(c: Rgb) -> neno_theme::Rgb {
    neno_theme::Rgb::new(c.r, c.g, c.b)
}

pub(crate) fn centre(rect: Rect) -> (f32, f32) {
    (
        rect.x as f32 + rect.width as f32 / 2.0,
        rect.y as f32 + rect.height as f32 / 2.0,
    )
}
