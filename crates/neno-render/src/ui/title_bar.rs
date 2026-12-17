//! neno's own title bar (ADR 0015) with the Tabs in it: the Tabs on the
//! left, the new-tab button and its menu, a drag area showing the Host
//! and its Connection state, and the window buttons on the right.
//!
//! Layout is arithmetic on the window width and scale factor alone (Tabs
//! share the width equally; text never decides a size), so hit-testing
//! needs no fonts.

use neno_vt::Rgb;

use crate::frame::{Frame, Rect};

use super::colours::WidgetColours;
use super::metrics::{line, px};
use super::paint::{self, Corners, TextStyle, UiPainter};
use super::parts::{Direction, alert_dot, centre, chevron, cross, plus};

/// The bar's height in logical pixels.
pub(crate) const BAR_HEIGHT: f64 = 38.0;
/// A Tab's height; Tabs sit on the bar's bottom edge.
const TAB_HEIGHT: f64 = 30.0;
const TAB_MIN: f64 = 100.0;
const TAB_MAX: f64 = 220.0;
/// The narrowest a Tab gets when only one fits.
const TAB_SQUEEZED: f64 = 40.0;
const LEFT_PAD: f64 = 6.0;
const RIGHT_PAD: f64 = 4.0;
const NEW_TAB: f64 = 30.0;
const NEW_TAB_MENU: f64 = 22.0;
const SCROLL_BUTTON: f64 = 22.0;
const DRAG_MIN: f64 = 120.0;
const WINDOW_BUTTON: f64 = 40.0;
/// The close box inside a Tab, and its distance from the Tab's right end.
const TAB_CLOSE: f64 = 18.0;
const TAB_CLOSE_INSET: f64 = 6.0;

/// One Tab as the title bar shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabItem {
    /// The Client's identifier for the Tab, handed back in hits.
    pub id: u64,
    /// The Session's name, or the terminal title when it has none.
    pub title: String,
    /// The Session raised an Alert the user hasn't seen.
    pub alert: bool,
    /// Another Client holds Control: this Tab is read-only.
    pub read_only: bool,
}

impl TabItem {
    /// A Tab with this label, no Alert, holding Control.
    pub fn new(id: u64, title: impl Into<String>) -> TabItem {
        TabItem {
            id,
            title: title.into(),
            alert: false,
            read_only: false,
        }
    }

    /// The same Tab with or without an Alert marker.
    pub fn with_alert(mut self, alert: bool) -> TabItem {
        self.alert = alert;
        self
    }

    /// The same Tab, read-only or not.
    pub fn with_read_only(mut self, read_only: bool) -> TabItem {
        self.read_only = read_only;
        self
    }
}

/// A part of the title bar under the pointer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TitleBarHit {
    /// A Tab (by id).
    Tab(u64),
    /// A Tab's close box.
    TabClose(u64),
    /// The new-tab button.
    NewTab,
    /// The new-tab menu button (detached and Interrupted Sessions).
    NewTabMenu,
    /// Shows Tabs hidden on the left.
    ScrollLeft,
    /// Shows Tabs hidden on the right.
    ScrollRight,
    /// Minimise the window.
    Minimize,
    /// Maximise or restore the window.
    Maximize,
    /// Close the window.
    Close,
    /// Anywhere else: drags the window, double-click maximises.
    DragArea,
}

/// The title bar's state: its Tabs, which one is active, and what the
/// pointer is over.
#[derive(Clone, Debug)]
pub struct TitleBar {
    host: String,
    status: Option<String>,
    tabs: Vec<TabItem>,
    active: Option<u64>,
    scroll: usize,
    follow_active: bool,
    hovered: Option<TitleBarHit>,
    pressed: Option<TitleBarHit>,
    maximized: bool,
    focused: bool,
}

impl TitleBar {
    /// A title bar for the Host called `host`, with no Tabs.
    pub fn new(host: impl Into<String>) -> TitleBar {
        TitleBar {
            host: host.into(),
            status: None,
            tabs: Vec::new(),
            active: None,
            scroll: 0,
            follow_active: true,
            hovered: None,
            pressed: None,
            maximized: false,
            focused: true,
        }
    }

    /// The Host's name.
    pub fn host(&self) -> &str {
        &self.host
    }

    /// Changes the Host's name.
    pub fn set_host(&mut self, host: impl Into<String>) {
        self.host = host.into();
    }

    /// The Connection state shown next to the Host's name.
    pub fn status(&self) -> Option<&str> {
        self.status.as_deref()
    }

    /// Shows a Connection state ("Reconnecting…") next to the Host's name,
    /// or nothing.
    pub fn set_status(&mut self, status: Option<String>) {
        self.status = status;
    }

    /// The Tabs, left to right.
    pub fn tabs(&self) -> &[TabItem] {
        &self.tabs
    }

    /// Replaces the Tabs. The active Tab stays active if it's still there.
    pub fn set_tabs(&mut self, tabs: Vec<TabItem>) {
        self.tabs = tabs;
        if self
            .active
            .is_some_and(|id| !self.tabs.iter().any(|t| t.id == id))
        {
            self.active = None;
        }
    }

    /// The active Tab.
    pub fn active(&self) -> Option<u64> {
        self.active
    }

    /// Makes a Tab active and scrolls it into view.
    pub fn set_active(&mut self, id: Option<u64>) {
        self.active = id;
        self.follow_active = true;
    }

    /// Whether the window is maximised (the maximise button shows
    /// "restore").
    pub fn maximized(&self) -> bool {
        self.maximized
    }

    /// Sets whether the window is maximised.
    pub fn set_maximized(&mut self, maximized: bool) {
        self.maximized = maximized;
    }

    /// Whether the window has keyboard focus (an unfocused bar is dimmed).
    pub fn focused(&self) -> bool {
        self.focused
    }

    /// Sets whether the window has keyboard focus.
    pub fn set_focused(&mut self, focused: bool) {
        self.focused = focused;
    }

    /// The part under the pointer, drawn highlighted.
    pub fn hovered(&self) -> Option<TitleBarHit> {
        self.hovered
    }

    /// Sets the part under the pointer.
    pub fn set_hovered(&mut self, hit: Option<TitleBarHit>) {
        self.hovered = hit;
    }

    /// The button held down, drawn pressed.
    pub fn pressed(&self) -> Option<TitleBarHit> {
        self.pressed
    }

    /// Sets the button held down.
    pub fn set_pressed(&mut self, hit: Option<TitleBarHit>) {
        self.pressed = hit;
    }

    /// Scrolls overflowing Tabs by `delta` Tabs (negative: towards the
    /// first), for a bar `width` pixels wide at `scale`.
    pub fn scroll_tabs(&mut self, delta: i64, width: u32, scale: f64) {
        let first = self.layout(width, scale).first as i64;
        self.scroll = (first + delta).clamp(0, self.tabs.len() as i64) as usize;
        self.follow_active = false;
    }

    /// Where everything goes in a bar `width` physical pixels wide at
    /// display scale `scale`.
    pub fn layout(&self, width: u32, scale: f64) -> TitleBarLayout {
        let p = |lp: f64| px(lp, scale);
        let height = p(BAR_HEIGHT);
        let tab_top = height - p(TAB_HEIGHT);
        let tab_h = height - tab_top;

        // Window buttons from the right edge.
        let button_w = p(WINDOW_BUTTON);
        let buttons_x = width.saturating_sub(p(RIGHT_PAD) + 3 * button_w);
        let minimize = Rect::new(buttons_x, 0, button_w, height);
        let maximize = Rect::new(buttons_x + button_w, 0, button_w, height);
        let close = Rect::new(buttons_x + 2 * button_w, 0, button_w, height);

        // Tabs from the left.
        let n = self.tabs.len();
        let left = p(LEFT_PAD);
        let reserved = p(LEFT_PAD) + p(NEW_TAB) + p(NEW_TAB_MENU) + p(DRAG_MIN);
        let avail = buttons_x.saturating_sub(reserved);
        let (tab_w, visible, overflow) = if n == 0 {
            (0, 0, false)
        } else if n as u32 * p(TAB_MIN) <= avail {
            let w = (avail / n as u32).clamp(p(TAB_MIN), p(TAB_MAX));
            (w, n, false)
        } else {
            let inner = avail.saturating_sub(2 * p(SCROLL_BUTTON));
            let k = (inner / p(TAB_MIN)).max(1) as usize;
            let w = if k == 1 {
                inner.max(p(TAB_SQUEEZED))
            } else {
                inner / k as u32
            };
            (w, k.min(n), true)
        };

        let max_first = n - visible;
        let mut first = self.scroll.min(max_first);
        if self.follow_active
            && let Some(a) = self.active_index()
        {
            if a < first {
                first = a;
            } else if a >= first + visible {
                first = a + 1 - visible;
            }
        }

        let mut x = left;
        let mut scroll_left = None;
        let mut scroll_right = None;
        if overflow {
            scroll_left = Some(Rect::new(x, tab_top, p(SCROLL_BUTTON), tab_h));
            x += p(SCROLL_BUTTON);
        }
        let close_size = p(TAB_CLOSE);
        let mut tabs = Vec::with_capacity(visible);
        for tab in &self.tabs[first..first + visible] {
            let rect = Rect::new(x, tab_top, tab_w, tab_h);
            let close = Rect::new(
                (x + tab_w).saturating_sub(p(TAB_CLOSE_INSET) + close_size),
                tab_top + (tab_h.saturating_sub(close_size)) / 2,
                close_size,
                close_size,
            );
            tabs.push(TabSlot {
                id: tab.id,
                rect,
                close,
            });
            x += tab_w;
        }
        if overflow {
            scroll_right = Some(Rect::new(x, tab_top, p(SCROLL_BUTTON), tab_h));
            x += p(SCROLL_BUTTON);
        }
        let new_tab = Rect::new(x, tab_top, p(NEW_TAB), tab_h);
        x += p(NEW_TAB);
        let new_tab_menu = Rect::new(x, tab_top, p(NEW_TAB_MENU), tab_h);
        x += p(NEW_TAB_MENU);
        let drag = Rect::new(x, 0, buttons_x.saturating_sub(x), height);

        let hidden_alert = |range: &[TabItem]| range.iter().any(|t| t.alert);
        TitleBarLayout {
            width,
            height,
            scale,
            tabs,
            first,
            scroll_left,
            scroll_right,
            new_tab,
            new_tab_menu,
            drag,
            minimize,
            maximize,
            close,
            alert_left: hidden_alert(&self.tabs[..first]),
            alert_right: hidden_alert(&self.tabs[first + visible..]),
        }
    }

    fn active_index(&self) -> Option<usize> {
        let id = self.active?;
        self.tabs.iter().position(|t| t.id == id)
    }

    pub(crate) fn tab(&self, id: u64) -> Option<&TabItem> {
        self.tabs.iter().find(|t| t.id == id)
    }
}

/// A visible Tab's place in the bar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabSlot {
    /// The Tab's id.
    pub id: u64,
    /// The whole Tab.
    pub rect: Rect,
    /// Its close box.
    pub close: Rect,
}

/// Where the title bar's parts are, in physical pixels.
#[derive(Clone, Debug)]
pub struct TitleBarLayout {
    width: u32,
    height: u32,
    pub(crate) scale: f64,
    tabs: Vec<TabSlot>,
    first: usize,
    scroll_left: Option<Rect>,
    scroll_right: Option<Rect>,
    pub(crate) new_tab: Rect,
    pub(crate) new_tab_menu: Rect,
    pub(crate) drag: Rect,
    pub(crate) minimize: Rect,
    pub(crate) maximize: Rect,
    pub(crate) close: Rect,
    alert_left: bool,
    alert_right: bool,
}

impl TitleBarLayout {
    /// The bar's height in physical pixels.
    pub fn height(&self) -> u32 {
        self.height
    }

    /// The bar's width.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// The visible Tabs, left to right.
    pub fn tabs(&self) -> &[TabSlot] {
        &self.tabs
    }

    /// The button that shows Tabs hidden on the left (only when Tabs
    /// overflow).
    pub fn scroll_left(&self) -> Option<Rect> {
        self.scroll_left
    }

    /// The button that shows Tabs hidden on the right.
    pub fn scroll_right(&self) -> Option<Rect> {
        self.scroll_right
    }

    /// Whether a Tab hidden on the left has an Alert (its scroll button
    /// shows the marker).
    pub fn alert_hidden_left(&self) -> bool {
        self.alert_left
    }

    /// Whether a Tab hidden on the right has an Alert.
    pub fn alert_hidden_right(&self) -> bool {
        self.alert_right
    }

    /// The new-tab menu button, where the menu opens below.
    pub fn new_tab_menu(&self) -> Rect {
        self.new_tab_menu
    }

    /// The drag area (where the Host's name is shown).
    pub fn drag_area(&self) -> Rect {
        self.drag
    }

    /// What is at `(x, y)`, or `None` outside the bar.
    pub fn hit(&self, x: f64, y: f64) -> Option<TitleBarHit> {
        if !Rect::new(0, 0, self.width, self.height).contains(x, y) {
            return None;
        }
        let buttons = [
            (self.minimize, TitleBarHit::Minimize),
            (self.maximize, TitleBarHit::Maximize),
            (self.close, TitleBarHit::Close),
        ];
        for (rect, hit) in buttons {
            if rect.contains(x, y) {
                return Some(hit);
            }
        }
        for (rect, hit) in [
            (self.scroll_left, TitleBarHit::ScrollLeft),
            (self.scroll_right, TitleBarHit::ScrollRight),
        ] {
            if rect.is_some_and(|r| r.contains(x, y)) {
                return Some(hit);
            }
        }
        for tab in &self.tabs {
            if tab.rect.contains(x, y) {
                if tab.rect.width >= px(TAB_MIN / 2.0, self.scale) && tab.close.contains(x, y) {
                    return Some(TitleBarHit::TabClose(tab.id));
                }
                return Some(TitleBarHit::Tab(tab.id));
            }
        }
        if self.new_tab.contains(x, y) {
            return Some(TitleBarHit::NewTab);
        }
        if self.new_tab_menu.contains(x, y) {
            return Some(TitleBarHit::NewTabMenu);
        }
        Some(TitleBarHit::DragArea)
    }

    /// Where a part is (to place a menu or a tooltip below it). `None` for
    /// a Tab that is scrolled out of sight or a scroll button that isn't
    /// shown.
    pub fn part(&self, hit: TitleBarHit) -> Option<Rect> {
        match hit {
            TitleBarHit::Tab(id) => self.tabs.iter().find(|t| t.id == id).map(|t| t.rect),
            TitleBarHit::TabClose(id) => self.tabs.iter().find(|t| t.id == id).map(|t| t.close),
            TitleBarHit::NewTab => Some(self.new_tab),
            TitleBarHit::NewTabMenu => Some(self.new_tab_menu),
            TitleBarHit::ScrollLeft => self.scroll_left,
            TitleBarHit::ScrollRight => self.scroll_right,
            TitleBarHit::Minimize => Some(self.minimize),
            TitleBarHit::Maximize => Some(self.maximize),
            TitleBarHit::Close => Some(self.close),
            TitleBarHit::DragArea => Some(self.drag),
        }
    }
}

impl TitleBar {
    /// Draws the bar across the top of `frame`, laid out by
    /// [`TitleBar::layout`] for the frame's width and the painter's scale.
    pub fn draw(
        &self,
        painter: &mut UiPainter,
        frame: &mut Frame,
        layout: &TitleBarLayout,
        c: &WidgetColours,
    ) {
        let bar = Rect::new(0, 0, layout.width, layout.height);
        let clip = bar.intersect(Rect::new(0, 0, frame.width(), frame.height()));
        let scale = painter.scale();
        let p = |lp: f64| px(lp, scale);
        paint::fill(frame, bar, c.title_bar, clip);
        let tab_top = layout.new_tab.y;
        let band = Rect::new(0, tab_top, layout.drag.x, layout.height - tab_top);
        paint::fill(frame, band, c.tab_strip, clip);

        // The line under the bar, broken by the active Tab.
        let t = line(painter.scale());
        let under = Rect::new(0, layout.height - t, layout.width, t);
        paint::fill(frame, under, c.tab_divider, clip);

        let dim = !self.focused;
        let text = |normal: Rgb| if dim { c.title_bar_dim } else { normal };
        for (i, slot) in layout.tabs.iter().enumerate() {
            let Some(tab) = self.tab(slot.id) else {
                continue;
            };
            let active = self.active == Some(slot.id);
            let hovered = matches!(self.hovered, Some(TitleBarHit::Tab(id) | TitleBarHit::TabClose(id)) if id == slot.id);
            let radius = p(7.0);
            if active {
                paint::round_rect(frame, slot.rect, radius, Corners::Top, c.active_tab, clip);
            } else if hovered {
                let r = Rect::new(
                    slot.rect.x,
                    slot.rect.y,
                    slot.rect.width,
                    slot.rect.height - t,
                );
                paint::round_rect(frame, r, radius, Corners::Top, c.tab_hover, clip);
            }
            // A divider between two Tabs that are both plain.
            let next = layout.tabs.get(i + 1);
            let plain = |s: &TabSlot| {
                self.active != Some(s.id)
                    && !matches!(self.hovered, Some(TitleBarHit::Tab(id) | TitleBarHit::TabClose(id)) if id == s.id)
            };
            if let Some(next) = next
                && plain(slot)
                && plain(next)
            {
                let h = slot.rect.height / 2;
                let y = slot.rect.y + (slot.rect.height - h) / 2;
                paint::fill(
                    frame,
                    Rect::new(slot.rect.x + slot.rect.width - t, y, t, h),
                    c.tab_divider,
                    clip,
                );
            }

            let fg = match (active, hovered, dim) {
                (true, _, _) => c.active_tab_text,
                (false, false, false) => c.tab_text,
                (false, false, true) => c.tab_dim,
                (false, true, false) => c.tab_hover_text,
                (false, true, true) => c.tab_hover_dim,
            };
            let show_close = (active || hovered) && slot.rect.width >= p(TAB_MIN / 2.0);
            let mut x = slot.rect.x + p(10.0);
            let (_, cy) = centre(slot.rect);
            if tab.alert {
                alert_dot(
                    painter,
                    frame,
                    x as f32 + 3.5 * painter.scale() as f32,
                    cy,
                    c,
                    clip,
                );
                x += p(13.0);
            }
            let end = if show_close {
                slot.close.x.saturating_sub(p(4.0))
            } else {
                slot.rect.x + slot.rect.width.saturating_sub(p(10.0))
            };
            let label_rect = Rect::new(x, slot.rect.y, end.saturating_sub(x), slot.rect.height);
            let label = if tab.read_only {
                format!("{READ_ONLY_ICON} {}", tab.title)
            } else {
                tab.title.clone()
            };
            painter.text_in(
                frame,
                label_rect,
                &label,
                TextStyle::plain(fg),
                clip.intersect(slot.rect),
            );
            if show_close {
                if self.hovered == Some(TitleBarHit::TabClose(slot.id)) {
                    let (cx, cy) = centre(slot.close);
                    let bg = if active {
                        c.title_bar_hover
                    } else {
                        c.title_bar_pressed
                    };
                    paint::circle(frame, cx, cy, slot.close.width as f32 / 2.0, bg, clip);
                }
                cross(painter, frame, slot.close, 8.0, fg, clip);
            }
        }

        let icon = text(c.title_bar_text);
        let button_bg = |frame: &mut Frame, hit: TitleBarHit, rect: Rect, round: bool| {
            let bg = if self.pressed == Some(hit) {
                Some(c.title_bar_pressed)
            } else if self.hovered == Some(hit) {
                Some(c.title_bar_hover)
            } else {
                None
            };
            if let Some(bg) = bg {
                if round {
                    let (cx, cy) = centre(rect);
                    paint::circle(frame, cx, cy, p(12.0) as f32, bg, clip);
                } else {
                    let inset = p(3.0);
                    let r = Rect::new(
                        rect.x + inset / 2,
                        rect.y + inset,
                        rect.width - inset,
                        rect.height - 2 * inset,
                    );
                    paint::round_rect(frame, r, p(5.0), Corners::All, bg, clip);
                }
            }
        };
        if let Some(rect) = layout.scroll_left {
            button_bg(frame, TitleBarHit::ScrollLeft, rect, false);
            chevron(painter, frame, rect, 10.0, Direction::Left, icon, clip);
            if layout.alert_left {
                alert_dot(
                    painter,
                    frame,
                    (rect.x + rect.width - p(5.0)) as f32,
                    (rect.y + p(7.0)) as f32,
                    c,
                    clip,
                );
            }
        }
        if let Some(rect) = layout.scroll_right {
            button_bg(frame, TitleBarHit::ScrollRight, rect, false);
            chevron(painter, frame, rect, 10.0, Direction::Right, icon, clip);
            if layout.alert_right {
                alert_dot(
                    painter,
                    frame,
                    (rect.x + rect.width - p(5.0)) as f32,
                    (rect.y + p(7.0)) as f32,
                    c,
                    clip,
                );
            }
        }
        button_bg(frame, TitleBarHit::NewTab, layout.new_tab, false);
        plus(painter, frame, layout.new_tab, 11.0, icon, clip);
        button_bg(frame, TitleBarHit::NewTabMenu, layout.new_tab_menu, false);
        chevron(
            painter,
            frame,
            layout.new_tab_menu,
            8.0,
            Direction::Down,
            icon,
            clip,
        );

        // The Host and its Connection state in the drag area.
        let pad = p(12.0);
        let drag = layout.drag;
        let room = Rect::new(
            drag.x + pad,
            tab_top,
            drag.width.saturating_sub(2 * pad),
            layout.height - tab_top,
        );
        if room.width > 0 {
            let host_style = TextStyle::bold(text(c.title_bar_text));
            let used = painter.text_in(frame, room, &self.host, host_style, clip);
            if let Some(status) = &self.status {
                let gap = p(8.0);
                let rest = Rect::new(
                    room.x + used + gap,
                    room.y,
                    room.width.saturating_sub(used + gap),
                    room.height,
                );
                if rest.width > p(24.0) {
                    painter.text_in(
                        frame,
                        rest,
                        &format!("· {status}"),
                        TextStyle::plain(c.title_bar_dim),
                        clip,
                    );
                }
            }
        }

        // Window buttons.
        button_bg(frame, TitleBarHit::Minimize, layout.minimize, true);
        let (cx, cy) = centre(layout.minimize);
        let h = p(5.0) as f32;
        let lt = painter.scale() as f32 * 1.25;
        paint::line(
            frame,
            (cx - h, cy + h * 0.6),
            (cx + h, cy + h * 0.6),
            lt,
            icon,
            clip,
        );

        button_bg(frame, TitleBarHit::Maximize, layout.maximize, true);
        let (cx, cy) = centre(layout.maximize);
        let side = p(10.0);
        let t = line(painter.scale());
        if self.maximized {
            let small = p(8.0);
            let off = p(2.0);
            let back = Rect::new((cx - h) as u32 + off, (cy - h) as u32, small, small);
            let front = Rect::new((cx - h) as u32, (cy - h) as u32 + off, small, small);
            outline(frame, back, t, icon, clip);
            paint::fill(frame, front, c.title_bar, clip);
            if self.hovered == Some(TitleBarHit::Maximize)
                || self.pressed == Some(TitleBarHit::Maximize)
            {
                let bg = if self.pressed == Some(TitleBarHit::Maximize) {
                    c.title_bar_pressed
                } else {
                    c.title_bar_hover
                };
                paint::fill(frame, front, bg, clip);
            }
            outline(frame, front, t, icon, clip);
        } else {
            let square = Rect::new(
                (cx - side as f32 / 2.0) as u32,
                (cy - side as f32 / 2.0) as u32,
                side,
                side,
            );
            outline(frame, square, t, icon, clip);
        }

        button_bg(frame, TitleBarHit::Close, layout.close, true);
        cross(painter, frame, layout.close, 10.0, icon, clip);
    }
}

/// The icon in front of a read-only Tab's label: Nerd Font `nf-fa-lock`.
const READ_ONLY_ICON: char = '\u{f023}';

fn outline(frame: &mut Frame, r: Rect, t: u32, color: Rgb, clip: Rect) {
    paint::fill(frame, Rect::new(r.x, r.y, r.width, t), color, clip);
    paint::fill(
        frame,
        Rect::new(r.x, r.y + r.height - t, r.width, t),
        color,
        clip,
    );
    paint::fill(frame, Rect::new(r.x, r.y, t, r.height), color, clip);
    paint::fill(
        frame,
        Rect::new(r.x + r.width - t, r.y, t, r.height),
        color,
        clip,
    );
}
