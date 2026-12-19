//! A window's widgets and where its input goes: the title bar, banners,
//! toasts and at most one overlay (a modal dialog or a picker), above the
//! terminal. [`WindowUi`] is a pure state machine: the Client feeds it the
//! platform layer's keys, text and pointer events, and acts on what comes
//! back ([`KeyResult`], [`PointerResult`], [`UiAction`]). Nothing here
//! opens a window or talks to a Host.

use std::time::Duration;

use neno_commands::{CommandId, Key, KeyBindings, KeyRoute, Modifiers, NamedKey, ids};
use neno_theme::Chrome;

use crate::fonts::Fonts;
use crate::frame::{Frame, Rect};

use super::colours::WidgetColours;
use super::dialog::{Dialog, DialogFocus, DialogHit, DialogLayout, DialogOutcome};
use super::input::{KeyInput, PointerButton, PointerEvent};
use super::notice::{Banner, NoticeHit, NoticeLayout, Toasts};
use super::paint::{self, UiPainter};
use super::picker::{ListPicker, PickerHit, PickerLayout, PickerOutcome, PickerPlacement};
use super::text_field::TextPurpose;
use super::title_bar::{GroupId, TitleBar, TitleBarHit, TitleBarLayout};

/// How far (logical pixels) the pointer moves with the button down before
/// a press on the title bar becomes a window move.
const DRAG_THRESHOLD: f64 = 4.0;
/// The longest gap between the presses of a double-click.
const DOUBLE_CLICK: Duration = Duration::from_millis(400);
/// The resize band along the window's edges, inside the window (winit
/// can't put it outside), and the size of the corner zones.
const EDGE: f64 = 6.0;
const CORNER: f64 = 14.0;
/// How much the terminal is mixed towards its background behind a modal
/// dialog (of 255).
const SCRIM: u8 = 140;

/// A window edge or corner to resize from (winit's `ResizeDirection`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResizeDirection {
    North,
    South,
    East,
    West,
    NorthEast,
    NorthWest,
    SouthEast,
    SouthWest,
}

/// The pointer shape to show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CursorShape {
    /// The arrow.
    Default,
    /// The text beam (over a text field or the terminal).
    Text,
    /// A resize arrow.
    Resize(ResizeDirection),
}

/// What the Client should do after an event the widgets handled.
#[derive(Clone, Debug, PartialEq)]
pub enum UiAction {
    /// Start moving the window (`Window::drag_window`), with the button
    /// still down.
    StartMove,
    /// Start resizing the window from an edge (`drag_resize_window`).
    StartResize(ResizeDirection),
    /// Show the window menu at this point (`show_window_menu`).
    ShowWindowMenu {
        /// Position.
        x: f64,
        /// Position.
        y: f64,
    },
    /// Minimise the window.
    Minimize,
    /// Maximise or restore the window.
    ToggleMaximize,
    /// Close the window (its Tabs Detach).
    CloseWindow,
    /// Switch to this Tab.
    ActivateTab(u64),
    /// Close this Tab (Detach).
    CloseTab(u64),
    /// Rename this Tab's Session (a double-click on it).
    RenameTab(u64),
    /// Open a new Tab.
    NewTab,
    /// Open a new Tab on the Host of this group (its header's "+").
    NewTabIn(GroupId),
    /// Open the new-tab menu below this button
    /// (`PickerPlacement::Below`).
    OpenNewTabMenu(Rect),
    /// A dialog button was pressed. The dialog stays open until the Client
    /// closes it.
    DialogPressed(&'static str),
    /// Escape in a dialog without a cancel button.
    DialogCancelled,
    /// The open picker's outcome (never `PickerOutcome::None`).
    Picker(PickerOutcome),
    /// A banner's button.
    BannerAction {
        /// The banner.
        id: u64,
        /// The button.
        action: &'static str,
    },
    /// A banner's close box.
    BannerDismissed(u64),
    /// A toast's button.
    ToastAction {
        /// The toast.
        id: u64,
        /// The button.
        action: &'static str,
    },
    /// A toast's close box.
    ToastDismissed(u64),
}

/// Where a key went.
#[derive(Clone, Debug, PartialEq)]
pub enum KeyResult {
    /// The widgets used it (maybe with something for the Client to do).
    Handled(Option<UiAction>),
    /// Run this command (check its availability first).
    Command(CommandId),
    /// Paste the clipboard's text into the focused field with
    /// [`WindowUi::text`].
    Paste,
    /// Encode it for the terminal.
    Terminal,
}

/// Where a pointer event went.
#[derive(Clone, Debug, PartialEq)]
pub enum PointerResult {
    /// The widgets used it.
    Handled(Option<UiAction>),
    /// The terminal gets it (selection, mouse reporting). Coordinates are
    /// the window's: subtract [`WindowUi::terminal_area`]'s origin.
    Terminal,
}

/// The IME's settings for the focused text field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImeRequest {
    /// The field's box, for placing the candidate window.
    pub area: Rect,
    /// Normal text, or a password (turn the IME off).
    pub purpose: TextPurpose,
}

/// The overlay: at most one at a time.
#[derive(Debug)]
pub enum Overlay {
    /// A modal dialog: it takes every key, and blocks the Tabs and the
    /// terminal.
    Dialog(Dialog),
    /// A picker (palette, host picker, new-tab menu): it takes typing,
    /// bound commands still run, and a click outside cancels it.
    Picker(ListPicker, PickerPlacement),
}

/// Where an overlay's parts are.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OverlayLayout {
    /// A dialog's.
    Dialog(DialogLayout),
    /// A picker's.
    Picker(PickerLayout),
}

impl OverlayLayout {
    /// The dialog's layout, if a dialog is open.
    pub fn dialog(&self) -> Option<&DialogLayout> {
        match self {
            OverlayLayout::Dialog(d) => Some(d),
            OverlayLayout::Picker(_) => None,
        }
    }

    /// The picker's layout, if a picker is open.
    pub fn picker(&self) -> Option<&PickerLayout> {
        match self {
            OverlayLayout::Picker(p) => Some(p),
            OverlayLayout::Dialog(_) => None,
        }
    }
}

/// Where everything in the window is, in physical pixels.
#[derive(Clone, Debug)]
pub struct WindowLayout {
    /// The title bar.
    pub title_bar: TitleBarLayout,
    /// The banners, top to bottom.
    pub banners: Vec<NoticeLayout>,
    /// The terminal (what is left below the title bar and banners).
    pub terminal: Rect,
    /// The open overlay.
    pub overlay: Option<OverlayLayout>,
    /// The visible toasts.
    pub toasts: Vec<NoticeLayout>,
}

/// What the pointer is over (or was pressed on).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Target {
    Edge(ResizeDirection),
    Bar(TitleBarHit),
    Dialog(DialogHit),
    Picker(PickerHit),
    Banner(u64, NoticeHit),
    Toast(u64, NoticeHit),
    Terminal,
    /// Under a modal dialog.
    Blocked,
}

#[derive(Clone, Copy, Debug)]
struct Press {
    target: Target,
    button: PointerButton,
    x: f64,
    y: f64,
}

/// A window's widgets and input routing.
pub struct WindowUi {
    painter: UiPainter,
    colours: WidgetColours,
    width: u32,
    height: u32,
    title_bar: TitleBar,
    banners: Vec<Banner>,
    toasts: Toasts,
    overlay: Option<Overlay>,
    press: Option<Press>,
    last_click: Option<(Target, Duration, f64, f64)>,
    terminal_capture: bool,
    hover: Option<Target>,
    dirty: bool,
}

impl WindowUi {
    /// The widgets of a Host's window: a title bar showing `host`, drawn
    /// with the Theme's `chrome` colours at display scale `scale`. UI text
    /// uses the embedded font from `fonts` (`Fonts::embedded()`).
    pub fn new(fonts: Fonts, scale: f64, chrome: &Chrome, host: impl Into<String>) -> WindowUi {
        WindowUi {
            painter: UiPainter::new(fonts, scale),
            colours: WidgetColours::from_chrome(chrome),
            width: 0,
            height: 0,
            title_bar: TitleBar::new(host),
            banners: Vec::new(),
            toasts: Toasts::new(),
            overlay: None,
            press: None,
            last_click: None,
            terminal_capture: false,
            hover: None,
            dirty: true,
        }
    }

    // State ------------------------------------------------------------------

    /// Sets the window's size in physical pixels.
    pub fn set_size(&mut self, width: u32, height: u32) {
        if (width, height) != (self.width, self.height) {
            self.width = width;
            self.height = height;
            self.dirty = true;
        }
    }

    /// The display scale factor.
    pub fn scale(&self) -> f64 {
        self.painter.scale()
    }

    /// Changes the display scale factor (a resize follows).
    pub fn set_scale(&mut self, scale: f64) {
        self.painter.set_scale(scale);
        self.dirty = true;
    }

    /// Recolours everything for a Theme's chrome colours.
    pub fn set_chrome(&mut self, chrome: &Chrome) {
        self.colours = WidgetColours::from_chrome(chrome);
        self.dirty = true;
    }

    /// Whether the window changed since it was last drawn.
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// The title bar.
    pub fn title_bar(&self) -> &TitleBar {
        &self.title_bar
    }

    /// The title bar, to change its Tabs, Host, Connection state, or
    /// maximised and focused state.
    pub fn title_bar_mut(&mut self) -> &mut TitleBar {
        self.dirty = true;
        &mut self.title_bar
    }

    /// The window gained or lost keyboard focus.
    pub fn set_focused(&mut self, focused: bool) {
        self.title_bar.set_focused(focused);
        self.dirty = true;
    }

    /// Shows a banner below the others, or replaces the one with the same
    /// id.
    pub fn show_banner(&mut self, banner: Banner) {
        match self.banners.iter_mut().find(|b| b.id == banner.id) {
            Some(existing) => *existing = banner,
            None => self.banners.push(banner),
        }
        self.dirty = true;
    }

    /// Removes a banner.
    pub fn remove_banner(&mut self, id: u64) {
        self.banners.retain(|b| b.id != id);
        self.dirty = true;
    }

    /// The banners, top to bottom.
    pub fn banners(&self) -> &[Banner] {
        &self.banners
    }

    /// The toasts.
    pub fn toasts(&self) -> &Toasts {
        &self.toasts
    }

    /// The toasts, to show, update or dismiss one.
    pub fn toasts_mut(&mut self) -> &mut Toasts {
        self.dirty = true;
        &mut self.toasts
    }

    /// Removes expired toasts; `now` is on the toasts' clock. Ask
    /// [`Toasts::next_deadline`] when to call this next.
    pub fn expire_toasts(&mut self, now: Duration) {
        if self.toasts.expire(now) {
            self.dirty = true;
        }
    }

    /// Opens a modal dialog, replacing any overlay.
    pub fn open_dialog(&mut self, dialog: Dialog) {
        self.overlay = Some(Overlay::Dialog(dialog));
        self.press = None;
        self.dirty = true;
    }

    /// Opens a picker, replacing any overlay.
    pub fn open_picker(&mut self, picker: ListPicker, placement: PickerPlacement) {
        self.overlay = Some(Overlay::Picker(picker, placement));
        self.press = None;
        self.dirty = true;
    }

    /// Closes the overlay. `false` if none was open.
    pub fn close_overlay(&mut self) -> bool {
        self.press = None;
        self.dirty = true;
        self.overlay.take().is_some()
    }

    /// Closes the open dialog and hands it back, to open it again later.
    /// `None` (and nothing closes) if the overlay isn't a dialog.
    pub fn take_dialog(&mut self) -> Option<Dialog> {
        if !matches!(self.overlay, Some(Overlay::Dialog(_))) {
            return None;
        }
        self.press = None;
        self.dirty = true;
        match self.overlay.take() {
            Some(Overlay::Dialog(dialog)) => Some(dialog),
            _ => None,
        }
    }

    /// The open overlay.
    pub fn overlay(&self) -> Option<&Overlay> {
        self.overlay.as_ref()
    }

    /// The open dialog.
    pub fn dialog(&self) -> Option<&Dialog> {
        match &self.overlay {
            Some(Overlay::Dialog(d)) => Some(d),
            _ => None,
        }
    }

    /// The open dialog, to change it (an error line, a new round of
    /// keyboard-interactive prompts).
    pub fn dialog_mut(&mut self) -> Option<&mut Dialog> {
        self.dirty = true;
        match &mut self.overlay {
            Some(Overlay::Dialog(d)) => Some(d),
            _ => None,
        }
    }

    /// The open picker.
    pub fn picker(&self) -> Option<&ListPicker> {
        match &self.overlay {
            Some(Overlay::Picker(p, _)) => Some(p),
            _ => None,
        }
    }

    /// The open picker, to give it new items after a search.
    pub fn picker_mut(&mut self) -> Option<&mut ListPicker> {
        self.dirty = true;
        match &mut self.overlay {
            Some(Overlay::Picker(p, _)) => Some(p),
            _ => None,
        }
    }

    // Layout -----------------------------------------------------------------

    /// Where the terminal goes: below the title bar and the banners. Size
    /// the terminal grid to this, and copy the terminal's frame here
    /// before [`WindowUi::draw`].
    pub fn terminal_area(&self) -> Rect {
        let scale = self.painter.scale();
        let top = self.title_bar.layout(self.width, scale).height()
            + self.banners.len() as u32 * Banner::height(scale);
        let top = top.min(self.height);
        Rect::new(0, top, self.width, self.height - top)
    }

    /// Where everything is.
    pub fn layout(&mut self) -> WindowLayout {
        let scale = self.painter.scale();
        let title_bar = self.title_bar.layout(self.width, scale);
        let mut y = title_bar.height();
        let bh = Banner::height(scale);
        let mut banners = Vec::with_capacity(self.banners.len());
        for banner in &self.banners {
            banners.push(banner.layout(&mut self.painter, Rect::new(0, y, self.width, bh)));
            y += bh;
        }
        let terminal = self.terminal_area();
        let below_bar = Rect::new(
            0,
            title_bar.height(),
            self.width,
            self.height.saturating_sub(title_bar.height()),
        );
        let overlay = match &self.overlay {
            Some(Overlay::Dialog(d)) => Some(OverlayLayout::Dialog(
                d.layout(&mut self.painter, below_bar),
            )),
            Some(Overlay::Picker(p, placement)) => Some(OverlayLayout::Picker(p.layout(
                &mut self.painter,
                below_bar,
                *placement,
            ))),
            None => None,
        };
        let toasts = self.toasts.layout(&mut self.painter, terminal);
        WindowLayout {
            title_bar,
            banners,
            terminal,
            overlay,
            toasts,
        }
    }

    /// Draws the widgets over `frame`, which already holds the terminal at
    /// [`WindowUi::terminal_area`] and is the window's size.
    pub fn draw(&mut self, frame: &mut Frame) {
        let layout = self.layout();
        let whole = Rect::new(0, 0, frame.width(), frame.height());
        let c = self.colours;
        self.title_bar
            .draw(&mut self.painter, frame, &layout.title_bar, &c);
        for (banner, l) in self.banners.iter().zip(&layout.banners) {
            let hovered = match self.hover {
                Some(Target::Banner(id, hit)) if id == banner.id => Some(hit),
                _ => None,
            };
            banner.draw(&mut self.painter, frame, l, hovered, &c);
        }
        let toast_hover = match self.hover {
            Some(Target::Toast(id, hit)) => Some((id, hit)),
            _ => None,
        };
        self.toasts
            .draw(&mut self.painter, frame, &layout.toasts, toast_hover, &c);
        match (&self.overlay, &layout.overlay) {
            (Some(Overlay::Dialog(d)), Some(OverlayLayout::Dialog(l))) => {
                let below = Rect::new(
                    0,
                    layout.title_bar.height(),
                    self.width,
                    self.height.saturating_sub(layout.title_bar.height()),
                );
                paint::tint(frame, below.intersect(whole), c.scrim, SCRIM, whole);
                d.draw(&mut self.painter, frame, l, &c);
            }
            (Some(Overlay::Picker(p, _)), Some(OverlayLayout::Picker(l))) => {
                p.draw(&mut self.painter, frame, l, &c);
            }
            _ => {}
        }
        self.dirty = false;
    }

    /// The IME's settings while a text field has focus; `None` when keys
    /// go to the terminal or a button (the terminal's own IME handling
    /// applies then).
    pub fn ime(&mut self) -> Option<ImeRequest> {
        let layout = self.layout();
        match (&self.overlay, layout.overlay) {
            (Some(Overlay::Dialog(d)), Some(OverlayLayout::Dialog(l))) => {
                let Some(DialogFocus::Field(i)) = d.focus() else {
                    return None;
                };
                Some(ImeRequest {
                    area: l.field(i)?,
                    purpose: d.field(i)?.purpose(),
                })
            }
            (Some(Overlay::Picker(p, _)), Some(OverlayLayout::Picker(l))) => Some(ImeRequest {
                area: l.search()?,
                purpose: p.search()?.purpose(),
            }),
            _ => None,
        }
    }

    // Keys and text ----------------------------------------------------------

    /// Routes a key press. A modal dialog takes every key (Ctrl+V and the
    /// paste key ask for [`KeyResult::Paste`]). An open picker takes the
    /// palette keys and typing, while bound commands still run. Otherwise
    /// bound keys run commands and the rest go to the terminal.
    pub fn key(&mut self, input: &KeyInput, bindings: &KeyBindings) -> KeyResult {
        match &mut self.overlay {
            Some(Overlay::Dialog(dialog)) => {
                if is_paste(input, bindings) {
                    return if dialog.focused_field().is_some() {
                        KeyResult::Paste
                    } else {
                        KeyResult::Handled(None)
                    };
                }
                self.dirty = true;
                KeyResult::Handled(match dialog.key(input) {
                    DialogOutcome::None => None,
                    DialogOutcome::Pressed(id) => Some(UiAction::DialogPressed(id)),
                    DialogOutcome::Cancelled => Some(UiAction::DialogCancelled),
                })
            }
            Some(Overlay::Picker(picker, _)) => {
                if picker.has_search() && is_paste(input, bindings) {
                    return KeyResult::Paste;
                }
                let outcome = match &input.event {
                    Some(event) => match bindings.route(event, true) {
                        KeyRoute::Palette(key) => picker.navigate(key),
                        KeyRoute::Command(id) => return KeyResult::Command(id),
                        KeyRoute::PaletteField | KeyRoute::Terminal => picker.key(input),
                    },
                    None => picker.key(input),
                };
                self.dirty = true;
                KeyResult::Handled(picker_action(outcome))
            }
            None => match &input.event {
                Some(event) => match bindings.route(event, false) {
                    KeyRoute::Command(id) => KeyResult::Command(id),
                    _ => KeyResult::Terminal,
                },
                None => KeyResult::Terminal,
            },
        }
    }

    /// Committed text (an IME commit, or the clipboard after
    /// [`KeyResult::Paste`]) for the focused field. `false` if no field has
    /// focus: the terminal gets it.
    pub fn text(&mut self, text: &str) -> bool {
        let used = match &mut self.overlay {
            Some(Overlay::Dialog(d)) => d.insert_text(text),
            Some(Overlay::Picker(p, _)) => p.insert_text(text),
            None => false,
        };
        self.dirty |= used;
        used
    }

    /// The IME's composition for the focused field. `false` if no field has
    /// focus.
    pub fn preedit(&mut self, text: &str, cursor: Option<(usize, usize)>) -> bool {
        let used = match &mut self.overlay {
            Some(Overlay::Dialog(d)) => d.set_preedit(text, cursor),
            Some(Overlay::Picker(p, _)) => p.set_preedit(text, cursor),
            None => false,
        };
        self.dirty |= used;
        used
    }

    // Pointer ----------------------------------------------------------------

    /// The pointer shape at `(x, y)`.
    pub fn cursor_at(&mut self, x: f64, y: f64) -> CursorShape {
        let layout = self.layout();
        match self.target_at(&layout, x, y) {
            Target::Edge(d) => CursorShape::Resize(d),
            Target::Dialog(DialogHit::Field(_)) | Target::Picker(PickerHit::Search) => {
                CursorShape::Text
            }
            Target::Terminal => CursorShape::Text,
            _ => CursorShape::Default,
        }
    }

    /// Routes a pointer event.
    pub fn pointer(&mut self, event: PointerEvent) -> PointerResult {
        match event {
            PointerEvent::Moved { x, y } => self.moved(x, y),
            PointerEvent::Pressed { x, y, button, time } => self.pressed(x, y, button, time),
            PointerEvent::Released { x, y, button } => self.released(x, y, button),
            PointerEvent::Scrolled { x, y, lines } => self.scrolled(x, y, lines),
            PointerEvent::Left => {
                if self.terminal_capture {
                    return PointerResult::Terminal;
                }
                self.set_hover(None);
                PointerResult::Handled(None)
            }
        }
    }

    fn moved(&mut self, x: f64, y: f64) -> PointerResult {
        if self.terminal_capture {
            return PointerResult::Terminal;
        }
        if let Some(press) = self.press
            && press.button == PointerButton::Left
            && matches!(
                press.target,
                Target::Bar(TitleBarHit::DragArea | TitleBarHit::Tab(_))
            )
        {
            let threshold = DRAG_THRESHOLD * self.painter.scale();
            if (x - press.x).hypot(y - press.y) > threshold {
                self.press = None;
                self.last_click = None;
                return PointerResult::Handled(Some(UiAction::StartMove));
            }
        }
        let layout = self.layout();
        let target = self.target_at(&layout, x, y);
        self.set_hover(Some(target));
        if target == Target::Terminal && self.press.is_none() {
            PointerResult::Terminal
        } else {
            PointerResult::Handled(None)
        }
    }

    fn pressed(&mut self, x: f64, y: f64, button: PointerButton, time: Duration) -> PointerResult {
        if self.terminal_capture {
            return PointerResult::Terminal;
        }
        let layout = self.layout();
        let target = self.target_at(&layout, x, y);
        let near = 4.0 * self.painter.scale();
        let double = button == PointerButton::Left
            && self.last_click.is_some_and(|(t, at, lx, ly)| {
                t == target
                    && time.saturating_sub(at) <= DOUBLE_CLICK
                    && (x - lx).hypot(y - ly) <= near
            });
        let press = Press {
            target,
            button,
            x,
            y,
        };
        let action = match (button, target) {
            (_, Target::Terminal) => {
                self.terminal_capture = true;
                return PointerResult::Terminal;
            }
            (PointerButton::Left, Target::Edge(d)) => Some(UiAction::StartResize(d)),
            (PointerButton::Left, Target::Bar(TitleBarHit::DragArea)) => {
                if double {
                    self.last_click = None;
                    Some(UiAction::ToggleMaximize)
                } else {
                    self.last_click = Some((target, time, x, y));
                    self.press = Some(press);
                    None
                }
            }
            (PointerButton::Left, Target::Bar(TitleBarHit::Tab(id))) => {
                self.press = Some(press);
                if double {
                    self.last_click = None;
                    Some(UiAction::RenameTab(id))
                } else {
                    self.last_click = Some((target, time, x, y));
                    Some(UiAction::ActivateTab(id))
                }
            }
            (PointerButton::Left, Target::Bar(hit)) => {
                self.title_bar.set_pressed(Some(hit));
                self.press = Some(press);
                self.dirty = true;
                None
            }
            (PointerButton::Right, Target::Bar(TitleBarHit::DragArea | TitleBarHit::Tab(_))) => {
                Some(UiAction::ShowWindowMenu { x, y })
            }
            (PointerButton::Middle, Target::Bar(TitleBarHit::Tab(_))) => {
                self.press = Some(press);
                None
            }
            (PointerButton::Left, Target::Dialog(DialogHit::Field(i))) => {
                if let Some(Overlay::Dialog(d)) = &mut self.overlay {
                    d.set_focus(DialogFocus::Field(i));
                    self.dirty = true;
                }
                None
            }
            (PointerButton::Left, Target::Dialog(DialogHit::Button(i))) => {
                if let Some(Overlay::Dialog(d)) = &mut self.overlay {
                    d.set_pressed(Some(i));
                    self.dirty = true;
                }
                self.press = Some(press);
                None
            }
            (_, Target::Picker(PickerHit::Outside)) => {
                self.dirty = true;
                Some(UiAction::Picker(PickerOutcome::Cancelled))
            }
            (PointerButton::Left, Target::Picker(PickerHit::Item(_)))
            | (
                PointerButton::Left,
                Target::Banner(_, NoticeHit::Action(_) | NoticeHit::Dismiss)
                | Target::Toast(_, NoticeHit::Action(_) | NoticeHit::Dismiss),
            ) => {
                self.press = Some(press);
                None
            }
            _ => None,
        };
        PointerResult::Handled(action)
    }

    fn released(&mut self, x: f64, y: f64, button: PointerButton) -> PointerResult {
        if self.terminal_capture {
            self.terminal_capture = false;
            return PointerResult::Terminal;
        }
        let Some(press) = self.press.filter(|p| p.button == button) else {
            return PointerResult::Handled(None);
        };
        self.press = None;
        if self.title_bar.pressed().is_some() {
            self.title_bar.set_pressed(None);
            self.dirty = true;
        }
        if let Some(Overlay::Dialog(d)) = &mut self.overlay {
            d.set_pressed(None);
            self.dirty = true;
        }
        let layout = self.layout();
        let target = self.target_at(&layout, x, y);
        if target != press.target {
            return PointerResult::Handled(None);
        }
        let scale = self.painter.scale();
        let action = match (button, target) {
            (PointerButton::Middle, Target::Bar(TitleBarHit::Tab(id))) => {
                Some(UiAction::CloseTab(id))
            }
            (PointerButton::Left, Target::Bar(hit)) => match hit {
                TitleBarHit::Minimize => Some(UiAction::Minimize),
                TitleBarHit::Maximize => Some(UiAction::ToggleMaximize),
                TitleBarHit::Close => Some(UiAction::CloseWindow),
                TitleBarHit::NewTab => Some(UiAction::NewTab),
                TitleBarHit::GroupNewTab(group) => Some(UiAction::NewTabIn(group)),
                TitleBarHit::NewTabMenu => {
                    Some(UiAction::OpenNewTabMenu(layout.title_bar.new_tab_menu()))
                }
                TitleBarHit::TabClose(id) => Some(UiAction::CloseTab(id)),
                TitleBarHit::ScrollLeft | TitleBarHit::ScrollRight => {
                    let delta = if hit == TitleBarHit::ScrollLeft {
                        -1
                    } else {
                        1
                    };
                    self.title_bar.scroll_tabs(delta, self.width, scale);
                    self.dirty = true;
                    None
                }
                TitleBarHit::Tab(_) | TitleBarHit::DragArea | TitleBarHit::GroupHeader(_) => None,
            },
            (PointerButton::Left, Target::Dialog(DialogHit::Button(i))) => match &self.overlay {
                Some(Overlay::Dialog(d)) => d
                    .buttons()
                    .get(i)
                    .filter(|b| b.enabled)
                    .map(|b| UiAction::DialogPressed(b.id)),
                _ => None,
            },
            (PointerButton::Left, Target::Picker(PickerHit::Item(i))) => match &mut self.overlay {
                Some(Overlay::Picker(p, _)) => {
                    self.dirty = true;
                    picker_action(p.accept(i))
                }
                _ => None,
            },
            (PointerButton::Left, Target::Banner(id, NoticeHit::Action(action))) => {
                Some(UiAction::BannerAction { id, action })
            }
            (PointerButton::Left, Target::Banner(id, NoticeHit::Dismiss)) => {
                Some(UiAction::BannerDismissed(id))
            }
            (PointerButton::Left, Target::Toast(id, NoticeHit::Action(action))) => {
                Some(UiAction::ToastAction { id, action })
            }
            (PointerButton::Left, Target::Toast(id, NoticeHit::Dismiss)) => {
                Some(UiAction::ToastDismissed(id))
            }
            _ => None,
        };
        PointerResult::Handled(action)
    }

    fn scrolled(&mut self, x: f64, y: f64, lines: f64) -> PointerResult {
        if self.terminal_capture {
            return PointerResult::Terminal;
        }
        let steps = -lines.round() as i64;
        let layout = self.layout();
        match self.target_at(&layout, x, y) {
            Target::Terminal => return PointerResult::Terminal,
            Target::Picker(PickerHit::Item(_) | PickerHit::Inside) => {
                if let Some(Overlay::Picker(p, _)) = &mut self.overlay {
                    p.scroll_rows(steps as isize);
                    self.dirty = true;
                }
            }
            Target::Bar(_) if self.overlay.is_none() => {
                let (w, s) = (self.width, self.painter.scale());
                self.title_bar.scroll_tabs(steps, w, s);
                self.dirty = true;
            }
            _ => {}
        }
        PointerResult::Handled(None)
    }

    fn set_hover(&mut self, target: Option<Target>) {
        if self.hover == target {
            return;
        }
        self.hover = target;
        self.dirty = true;
        let bar = match target {
            Some(Target::Bar(hit)) => Some(hit),
            _ => None,
        };
        self.title_bar.set_hovered(bar);
        match &mut self.overlay {
            Some(Overlay::Dialog(d)) => d.set_hovered(match target {
                Some(Target::Dialog(DialogHit::Button(i))) => Some(i),
                _ => None,
            }),
            Some(Overlay::Picker(p, _)) => p.set_hovered(match target {
                Some(Target::Picker(PickerHit::Item(i))) => Some(i),
                _ => None,
            }),
            None => {}
        }
    }

    fn target_at(&self, layout: &WindowLayout, x: f64, y: f64) -> Target {
        if !self.title_bar.maximized()
            && let Some(d) = self.edge(x, y)
        {
            return d;
        }
        // A Host group's header drags the window, as the space beside the
        // Tabs does.
        let bar = layout.title_bar.hit(x, y).map(|hit| match hit {
            TitleBarHit::GroupHeader(_) => TitleBarHit::DragArea,
            hit => hit,
        });
        match &layout.overlay {
            Some(OverlayLayout::Dialog(d)) => {
                return match d.hit(x, y) {
                    DialogHit::Outside => match bar {
                        Some(
                            hit @ (TitleBarHit::DragArea
                            | TitleBarHit::Minimize
                            | TitleBarHit::Maximize
                            | TitleBarHit::Close),
                        ) => Target::Bar(hit),
                        _ => Target::Blocked,
                    },
                    hit => Target::Dialog(hit),
                };
            }
            Some(OverlayLayout::Picker(p)) => return Target::Picker(p.hit(x, y)),
            None => {}
        }
        for t in &layout.toasts {
            if let Some(hit) = t.hit(x, y) {
                return Target::Toast(t.id, hit);
            }
        }
        if let Some(hit) = bar {
            return Target::Bar(hit);
        }
        for b in &layout.banners {
            if let Some(hit) = b.hit(x, y) {
                return Target::Banner(b.id, hit);
            }
        }
        Target::Terminal
    }

    fn edge(&self, x: f64, y: f64) -> Option<Target> {
        let s = self.painter.scale();
        let (w, h) = (f64::from(self.width), f64::from(self.height));
        let band = EDGE * s;
        let corner = CORNER * s;
        if x < 0.0 || y < 0.0 || x >= w || y >= h {
            return None;
        }
        let (west, east) = (x < band, x >= w - band);
        let (north, south) = (y < band, y >= h - band);
        if !(west || east || north || south) {
            return None;
        }
        let (near_w, near_e) = (x < corner, x >= w - corner);
        let (near_n, near_s) = (y < corner, y >= h - corner);
        let d = if near_n && near_w {
            ResizeDirection::NorthWest
        } else if near_n && near_e {
            ResizeDirection::NorthEast
        } else if near_s && near_w {
            ResizeDirection::SouthWest
        } else if near_s && near_e {
            ResizeDirection::SouthEast
        } else if north {
            ResizeDirection::North
        } else if south {
            ResizeDirection::South
        } else if west {
            ResizeDirection::West
        } else {
            ResizeDirection::East
        };
        Some(Target::Edge(d))
    }
}

impl std::fmt::Debug for WindowUi {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WindowUi")
            .field("size", &(self.width, self.height))
            .field("title_bar", &self.title_bar)
            .field("banners", &self.banners)
            .field("overlay", &self.overlay)
            .finish_non_exhaustive()
    }
}

fn picker_action(outcome: PickerOutcome) -> Option<UiAction> {
    match outcome {
        PickerOutcome::None => None,
        other => Some(UiAction::Picker(other)),
    }
}

/// Ctrl+V, Shift+Insert, or the key bound to `clipboard.paste`.
fn is_paste(input: &KeyInput, bindings: &KeyBindings) -> bool {
    let Some(event) = &input.event else {
        return false;
    };
    let ctrl_v = event.modifiers == Modifiers::CTRL && event.key == Key::Char('v');
    let shift_insert =
        event.modifiers == Modifiers::SHIFT && event.key == Key::Named(NamedKey::Insert);
    ctrl_v
        || shift_insert
        || bindings
            .command_for(event)
            .is_some_and(|id| id.as_str() == ids::CLIPBOARD_PASTE)
}
