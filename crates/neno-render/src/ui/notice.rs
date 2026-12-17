//! Banners (full-width bars under the title bar: Connection state, the
//! read-only Control bar, a broken `[keys]` table) and toasts (short
//! notices in the bottom-right corner, with optional progress for a
//! Transfer).

use std::time::Duration;

use neno_vt::Rgb;

use crate::frame::{Frame, Rect, mix};

use super::colours::WidgetColours;
use super::metrics::{line, px};
use super::paint::{self, Corners, TextStyle, UiPainter};
use super::parts::{centre, cross};

/// A banner's look.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BannerKind {
    /// Neutral information, in dialog colours.
    Info,
    /// Something needs attention (reconnecting, needs authentication,
    /// failed), in the Theme's Alert colour.
    Warning,
    /// The Control bar: another Client holds Control, in the Theme's blue.
    Control,
}

/// A button on a banner or toast.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NoticeAction {
    /// Handed back when clicked.
    pub id: &'static str,
    /// The label.
    pub label: String,
}

impl NoticeAction {
    /// A button.
    pub fn new(id: &'static str, label: impl Into<String>) -> NoticeAction {
        NoticeAction {
            id,
            label: label.into(),
        }
    }
}

/// A full-width bar between the title bar and the terminal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Banner {
    /// The Client's identifier, handed back in clicks.
    pub id: u64,
    /// Its look.
    pub kind: BannerKind,
    /// One line of text (ellipsised when too long).
    pub text: String,
    /// Buttons at the right end ("Take back", "Retry").
    pub actions: Vec<NoticeAction>,
    /// Whether it has a close box.
    pub dismissible: bool,
}

impl Banner {
    /// A banner with text and no buttons.
    pub fn new(id: u64, kind: BannerKind, text: impl Into<String>) -> Banner {
        Banner {
            id,
            kind,
            text: text.into(),
            actions: Vec::new(),
            dismissible: false,
        }
    }

    /// The same banner with another button.
    pub fn with_action(mut self, id: &'static str, label: impl Into<String>) -> Banner {
        self.actions.push(NoticeAction::new(id, label));
        self
    }

    /// The same banner with a close box.
    pub fn dismissible(mut self) -> Banner {
        self.dismissible = true;
        self
    }
}

/// A short notice in the window's bottom-right corner.
#[derive(Clone, Debug, PartialEq)]
pub struct Toast {
    /// The Client's identifier; showing a toast with the same id replaces
    /// it in place (a Transfer's progress).
    pub id: u64,
    /// One line of text.
    pub text: String,
    /// Progress from 0 to 1, drawn as a bar (a Transfer).
    pub progress: Option<f32>,
    /// One button ("Cancel", "Show").
    pub action: Option<NoticeAction>,
    /// When it goes away by itself, on the same clock as
    /// [`Toasts::expire`]; `None` stays until dismissed.
    pub expires: Option<Duration>,
}

impl Toast {
    /// A toast that stays until dismissed.
    pub fn new(id: u64, text: impl Into<String>) -> Toast {
        Toast {
            id,
            text: text.into(),
            progress: None,
            action: None,
            expires: None,
        }
    }

    /// The same toast with a progress bar.
    pub fn with_progress(mut self, progress: f32) -> Toast {
        self.progress = Some(progress.clamp(0.0, 1.0));
        self
    }

    /// The same toast with a button.
    pub fn with_action(mut self, id: &'static str, label: impl Into<String>) -> Toast {
        self.action = Some(NoticeAction::new(id, label));
        self
    }

    /// The same toast, going away at `deadline`.
    pub fn expires_at(mut self, deadline: Duration) -> Toast {
        self.expires = Some(deadline);
        self
    }
}

/// The toasts in a window, oldest first.
#[derive(Clone, Debug, Default)]
pub struct Toasts {
    list: Vec<Toast>,
}

impl Toasts {
    /// How many toasts are drawn at once (the newest).
    pub const VISIBLE: usize = 3;

    /// No toasts.
    pub fn new() -> Toasts {
        Toasts::default()
    }

    /// Shows a toast, or updates the one with the same id in place.
    pub fn show(&mut self, toast: Toast) {
        match self.list.iter_mut().find(|t| t.id == toast.id) {
            Some(existing) => *existing = toast,
            None => self.list.push(toast),
        }
    }

    /// Removes a toast. `false` if there was none with this id.
    pub fn dismiss(&mut self, id: u64) -> bool {
        let before = self.list.len();
        self.list.retain(|t| t.id != id);
        self.list.len() != before
    }

    /// Removes toasts whose deadline is at or before `now`. `true` if any
    /// went (redraw).
    pub fn expire(&mut self, now: Duration) -> bool {
        let before = self.list.len();
        self.list.retain(|t| t.expires.is_none_or(|e| e > now));
        self.list.len() != before
    }

    /// The earliest deadline, for the Client's wake-up timer.
    pub fn next_deadline(&self) -> Option<Duration> {
        self.list.iter().filter_map(|t| t.expires).min()
    }

    /// Every toast, oldest first.
    pub fn iter(&self) -> impl Iterator<Item = &Toast> {
        self.list.iter()
    }

    /// The toasts drawn: the newest [`Toasts::VISIBLE`], oldest first.
    pub fn visible(&self) -> impl Iterator<Item = &Toast> {
        self.list[self.list.len().saturating_sub(Toasts::VISIBLE)..].iter()
    }

    /// How many toasts there are.
    pub fn len(&self) -> usize {
        self.list.len()
    }

    /// Whether there are none.
    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }
}

/// The height of a banner in logical pixels.
pub(crate) const BANNER_HEIGHT: f64 = 32.0;

/// What is at a point of a banner or toast.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoticeHit {
    /// A button, by its id.
    Action(&'static str),
    /// The close box.
    Dismiss,
    /// Elsewhere on it.
    Inside,
}

/// Where a banner's or toast's parts are, in physical pixels.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NoticeLayout {
    /// The banner's or toast's id.
    pub id: u64,
    rect: Rect,
    text: Rect,
    actions: Vec<(&'static str, Rect)>,
    dismiss: Option<Rect>,
    progress: Option<Rect>,
}

impl NoticeLayout {
    /// Its box.
    pub fn rect(&self) -> Rect {
        self.rect
    }

    /// What is at `(x, y)`, or `None` outside.
    pub fn hit(&self, x: f64, y: f64) -> Option<NoticeHit> {
        if !self.rect.contains(x, y) {
            return None;
        }
        if let Some((id, _)) = self.actions.iter().find(|(_, r)| r.contains(x, y)) {
            return Some(NoticeHit::Action(id));
        }
        if self.dismiss.is_some_and(|r| r.contains(x, y)) {
            return Some(NoticeHit::Dismiss);
        }
        Some(NoticeHit::Inside)
    }
}

/// A small text button's width.
fn small_button_width(painter: &mut UiPainter, label: &str) -> u32 {
    painter.text_width(label, false) + 2 * painter.px(10.0)
}

impl Banner {
    /// The height of a banner at `scale`.
    pub fn height(scale: f64) -> u32 {
        px(BANNER_HEIGHT, scale)
    }

    /// Lays the banner out across `rect` (full width,
    /// [`Banner::height`] tall).
    pub fn layout(&self, painter: &mut UiPainter, rect: Rect) -> NoticeLayout {
        let scale = painter.scale();
        let p = |lp: f64| px(lp, scale);
        let mut right = rect.x + rect.width - p(8.0);
        let dismiss = self.dismissible.then(|| {
            let size = p(24.0);
            right -= size;
            let r = Rect::new(right, rect.y + (rect.height - size) / 2, size, size);
            right -= p(4.0);
            r
        });
        let button_h = p(24.0);
        let mut actions = Vec::new();
        for action in self.actions.iter().rev() {
            let w = small_button_width(painter, &action.label);
            right = right.saturating_sub(w);
            actions.push((
                action.id,
                Rect::new(right, rect.y + (rect.height - button_h) / 2, w, button_h),
            ));
            right = right.saturating_sub(p(6.0));
        }
        actions.reverse();
        let left = rect.x + p(12.0);
        let text = Rect::new(
            left,
            rect.y,
            right.saturating_sub(left + p(6.0)),
            rect.height,
        );
        NoticeLayout {
            id: self.id,
            rect,
            text,
            actions,
            dismiss,
            progress: None,
        }
    }

    /// Draws the banner; `hovered` is the part under the pointer.
    pub fn draw(
        &self,
        painter: &mut UiPainter,
        frame: &mut Frame,
        layout: &NoticeLayout,
        hovered: Option<NoticeHit>,
        c: &WidgetColours,
    ) {
        let clip = layout
            .rect
            .intersect(Rect::new(0, 0, frame.width(), frame.height()));
        let (bg, fg) = match self.kind {
            BannerKind::Info => (c.dialog, c.dialog_text),
            BannerKind::Warning => (c.alert, c.alert_text),
            BannerKind::Control => (c.control_bar, c.control_bar_text),
        };
        paint::fill(frame, layout.rect, bg, clip);
        let t = line(painter.scale());
        let edge = Rect::new(
            layout.rect.x,
            layout.rect.y + layout.rect.height - t,
            layout.rect.width,
            t,
        );
        paint::fill(frame, edge, mix(bg, fg, 50), clip);
        painter.text_in(frame, layout.text, &self.text, TextStyle::plain(fg), clip);
        draw_actions(
            painter,
            frame,
            &layout.actions,
            &self.actions,
            hovered,
            bg,
            fg,
            clip,
        );
        if let Some(rect) = layout.dismiss {
            if hovered == Some(NoticeHit::Dismiss) {
                let (cx, cy) = centre(rect);
                paint::circle(
                    frame,
                    cx,
                    cy,
                    rect.width as f32 / 2.0,
                    mix(bg, fg, 40),
                    clip,
                );
            }
            cross(painter, frame, rect, 8.0, fg, clip);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_actions(
    painter: &mut UiPainter,
    frame: &mut Frame,
    rects: &[(&'static str, Rect)],
    actions: &[NoticeAction],
    hovered: Option<NoticeHit>,
    bg: Rgb,
    fg: Rgb,
    clip: Rect,
) {
    for ((id, rect), action) in rects.iter().zip(actions) {
        let amount = if hovered == Some(NoticeHit::Action(id)) {
            70
        } else {
            40
        };
        paint::round_rect(
            frame,
            *rect,
            painter.px(5.0),
            Corners::All,
            mix(bg, fg, amount),
            clip,
        );
        let w = painter.text_width(&action.label, false).min(rect.width);
        let r = Rect::new(rect.x + (rect.width - w) / 2, rect.y, w, rect.height);
        painter.text_in(frame, r, &action.label, TextStyle::plain(fg), clip);
    }
}

impl Toasts {
    /// Lays the visible toasts out in the bottom-right corner of `area`,
    /// newest at the bottom.
    pub fn layout(&self, painter: &mut UiPainter, area: Rect) -> Vec<NoticeLayout> {
        let scale = painter.scale();
        let p = |lp: f64| px(lp, scale);
        let margin = p(12.0);
        let width = p(340.0).min(area.width.saturating_sub(2 * margin));
        let x = area.x + area.width.saturating_sub(width + margin);
        let mut bottom = (area.y + area.height).saturating_sub(margin);
        let mut layouts = Vec::new();
        let visible: Vec<&Toast> = self.visible().collect();
        for toast in visible.into_iter().rev() {
            let base = p(40.0);
            let height = if toast.progress.is_some() {
                base + p(10.0)
            } else {
                base
            };
            let y = bottom.saturating_sub(height);
            if y < area.y {
                break;
            }
            let rect = Rect::new(x, y, width, height);
            let size = p(24.0);
            let dismiss = Rect::new(x + width - p(8.0) - size, y + (base - size) / 2, size, size);
            let mut right = dismiss.x.saturating_sub(p(4.0));
            let mut actions = Vec::new();
            if let Some(action) = &toast.action {
                let w = small_button_width(painter, &action.label);
                right = right.saturating_sub(w);
                let h = p(26.0);
                actions.push((action.id, Rect::new(right, y + (base - h) / 2, w, h)));
                right = right.saturating_sub(p(6.0));
            }
            let left = x + p(12.0);
            let text = Rect::new(left, y, right.saturating_sub(left), base);
            let progress = toast.progress.map(|_| {
                Rect::new(
                    left,
                    y + base - p(4.0),
                    width.saturating_sub(2 * p(12.0)),
                    p(4.0),
                )
            });
            layouts.push(NoticeLayout {
                id: toast.id,
                rect,
                text,
                actions,
                dismiss: Some(dismiss),
                progress,
            });
            bottom = y.saturating_sub(p(8.0));
        }
        layouts.reverse();
        layouts
    }

    /// Draws the toasts laid out by [`Toasts::layout`]; `hovered` is the
    /// toast and part under the pointer.
    pub fn draw(
        &self,
        painter: &mut UiPainter,
        frame: &mut Frame,
        layouts: &[NoticeLayout],
        hovered: Option<(u64, NoticeHit)>,
        c: &WidgetColours,
    ) {
        let whole = Rect::new(0, 0, frame.width(), frame.height());
        for layout in layouts {
            let Some(toast) = self.list.iter().find(|t| t.id == layout.id) else {
                continue;
            };
            let clip = layout.rect.intersect(whole);
            let radius = painter.px(8.0);
            paint::round_rect(frame, layout.rect, radius, Corners::All, c.dialog, clip);
            paint::round_rect_outline(
                frame,
                layout.rect,
                radius,
                line(painter.scale()),
                c.dialog_border,
                clip,
            );
            painter.text_in(
                frame,
                layout.text,
                &toast.text,
                TextStyle::plain(c.dialog_text),
                clip,
            );
            let hover = hovered.filter(|(id, _)| *id == toast.id).map(|(_, h)| h);
            let actions: Vec<NoticeAction> = toast.action.iter().cloned().collect();
            draw_actions(
                painter,
                frame,
                &layout.actions,
                &actions,
                hover,
                c.dialog,
                c.dialog_text,
                clip,
            );
            if let Some(rect) = layout.dismiss {
                if hover == Some(NoticeHit::Dismiss) {
                    let (cx, cy) = centre(rect);
                    paint::circle(frame, cx, cy, rect.width as f32 / 2.0, c.button_hover, clip);
                }
                cross(painter, frame, rect, 8.0, c.dialog_text, clip);
            }
            if let (Some(rect), Some(progress)) = (layout.progress, toast.progress) {
                let r = rect.height / 2;
                paint::round_rect(frame, rect, r, Corners::All, c.button, clip);
                let done = (rect.width as f32 * progress).round() as u32;
                if done > 0 {
                    let bar = Rect::new(rect.x, rect.y, done.max(rect.height), rect.height);
                    paint::round_rect(frame, bar, r, Corners::All, c.dialog_text, clip);
                }
            }
        }
    }
}
