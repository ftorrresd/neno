//! neno's own widget kit (ADR 0014): the title bar with the Tabs in it,
//! modal dialogs, the list picker behind the command palette, the host
//! picker and the Theme picker, banners and toasts. Every widget takes
//! its colours from the Theme's chrome colours (ADR 0015) and its sizes
//! from the display's scale factor.
//!
//! Widgets are plain state plus pure functions: keys and pointer events go
//! in, outcomes come out, and nothing here touches a window. Drawing goes
//! into a [`crate::Frame`].

mod colours;
mod dialog;
mod input;
mod metrics;
mod notice;
mod paint;
mod parts;
mod picker;
mod text_field;
mod title_bar;
mod window;

pub use colours::WidgetColours;
pub use dialog::{
    ButtonRole, Dialog, DialogButton, DialogField, DialogFocus, DialogHit, DialogLayout,
    DialogOutcome,
};
pub use input::{KeyInput, PointerButton, PointerEvent};
pub use notice::{Banner, BannerKind, NoticeAction, NoticeHit, NoticeLayout, Toast, Toasts};
pub use paint::UiPainter;
pub use picker::{
    ListPicker, PickerHit, PickerItem, PickerLayout, PickerOutcome, PickerPlacement, PickerRow,
};
pub use text_field::{FieldOutcome, TextField, TextPurpose};
pub use title_bar::{
    GroupId, GroupSlot, TabGroup, TabItem, TabSlot, TitleBar, TitleBarHit, TitleBarLayout,
};
pub use window::{
    CursorShape, ImeRequest, KeyResult, Overlay, OverlayLayout, PointerResult, ResizeDirection,
    UiAction, WindowLayout, WindowUi,
};
