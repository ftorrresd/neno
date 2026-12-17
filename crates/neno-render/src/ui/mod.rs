//! neno's own widget kit (ADR 0014): the title bar with the Tabs in it,
//! modal dialogs, the list picker behind the command palette, the host
//! picker and the Theme picker, banners and toasts. Every widget takes
//! its colours from the Theme's chrome colours (ADR 0015) and its sizes
//! from the display's scale factor.
//!
//! Widgets are plain state plus pure functions: keys and pointer events go
//! in, outcomes come out, and nothing here touches a window. Drawing goes
//! into a [`crate::Frame`].

mod dialog;
mod input;
mod metrics;
mod picker;
mod text_field;
mod title_bar;

pub use dialog::{ButtonRole, Dialog, DialogButton, DialogField, DialogFocus, DialogOutcome};
pub use input::{KeyInput, PointerButton, PointerEvent};
pub use picker::{ListPicker, PickerItem, PickerOutcome, PickerRow};
pub use text_field::{FieldOutcome, TextField, TextPurpose};
pub use title_bar::{TabItem, TabSlot, TitleBar, TitleBarHit, TitleBarLayout};
