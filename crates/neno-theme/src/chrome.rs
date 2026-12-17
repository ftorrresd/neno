//! neno's own window colours: the tab strip, title bar, dialogs, command
//! palette and Control bar (ADR 0015).

use crate::rgb::Rgb;

/// The contrast (WCAG 2) that chrome text needs against its background.
pub const MINIMUM_CONTRAST: f64 = 4.5;

/// How far the tab strip, title bar and dialogs move from the terminal
/// background toward the foreground.
const RAISED: f64 = 0.1;

/// One chrome colour. Each has a key in a TOML Theme's `[chrome]` table.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ChromeRole {
    TitleBar,
    TitleBarText,
    TabStrip,
    TabText,
    ActiveTab,
    ActiveTabText,
    Dialog,
    DialogText,
    ListSelection,
    ListSelectionText,
    Alert,
    ControlBar,
    ControlBarText,
}

impl ChromeRole {
    pub const ALL: [ChromeRole; 13] = [
        ChromeRole::TitleBar,
        ChromeRole::TitleBarText,
        ChromeRole::TabStrip,
        ChromeRole::TabText,
        ChromeRole::ActiveTab,
        ChromeRole::ActiveTabText,
        ChromeRole::Dialog,
        ChromeRole::DialogText,
        ChromeRole::ListSelection,
        ChromeRole::ListSelectionText,
        ChromeRole::Alert,
        ChromeRole::ControlBar,
        ChromeRole::ControlBarText,
    ];

    /// Every text colour with the background it is drawn on.
    pub const TEXT_ON_BACKGROUND: [(ChromeRole, ChromeRole); 6] = [
        (ChromeRole::TitleBarText, ChromeRole::TitleBar),
        (ChromeRole::TabText, ChromeRole::TabStrip),
        (ChromeRole::ActiveTabText, ChromeRole::ActiveTab),
        (ChromeRole::DialogText, ChromeRole::Dialog),
        (ChromeRole::ListSelectionText, ChromeRole::ListSelection),
        (ChromeRole::ControlBarText, ChromeRole::ControlBar),
    ];

    /// The key in a TOML Theme's `[chrome]` table.
    pub fn key(self) -> &'static str {
        match self {
            ChromeRole::TitleBar => "title-bar",
            ChromeRole::TitleBarText => "title-bar-text",
            ChromeRole::TabStrip => "tab-strip",
            ChromeRole::TabText => "tab-text",
            ChromeRole::ActiveTab => "active-tab",
            ChromeRole::ActiveTabText => "active-tab-text",
            ChromeRole::Dialog => "dialog",
            ChromeRole::DialogText => "dialog-text",
            ChromeRole::ListSelection => "list-selection",
            ChromeRole::ListSelectionText => "list-selection-text",
            ChromeRole::Alert => "alert",
            ChromeRole::ControlBar => "control-bar",
            ChromeRole::ControlBarText => "control-bar-text",
        }
    }

    pub fn from_key(key: &str) -> Option<ChromeRole> {
        ChromeRole::ALL.into_iter().find(|role| role.key() == key)
    }

    fn index(self) -> usize {
        self as usize
    }
}

/// Every chrome colour, resolved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Chrome {
    /// neno's own title bar (on GNOME).
    pub title_bar: Rgb,
    pub title_bar_text: Rgb,
    /// The strip behind the Tabs.
    pub tab_strip: Rgb,
    /// Labels of Tabs other than the active one.
    pub tab_text: Rgb,
    pub active_tab: Rgb,
    pub active_tab_text: Rgb,
    /// Dialogs and the command palette.
    pub dialog: Rgb,
    pub dialog_text: Rgb,
    /// The selected entry in dialog and command palette lists.
    pub list_selection: Rgb,
    pub list_selection_text: Rgb,
    /// Alert markers.
    pub alert: Rgb,
    /// The bar shown while this Client is read-only (another Client holds
    /// Control).
    pub control_bar: Rgb,
    pub control_bar_text: Rgb,
}

impl Chrome {
    pub fn get(&self, role: ChromeRole) -> Rgb {
        match role {
            ChromeRole::TitleBar => self.title_bar,
            ChromeRole::TitleBarText => self.title_bar_text,
            ChromeRole::TabStrip => self.tab_strip,
            ChromeRole::TabText => self.tab_text,
            ChromeRole::ActiveTab => self.active_tab,
            ChromeRole::ActiveTabText => self.active_tab_text,
            ChromeRole::Dialog => self.dialog,
            ChromeRole::DialogText => self.dialog_text,
            ChromeRole::ListSelection => self.list_selection,
            ChromeRole::ListSelectionText => self.list_selection_text,
            ChromeRole::Alert => self.alert,
            ChromeRole::ControlBar => self.control_bar,
            ChromeRole::ControlBarText => self.control_bar_text,
        }
    }
}

/// Chrome colours a TOML Theme states.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct StatedChrome([Option<Rgb>; 13]);

impl StatedChrome {
    pub(crate) fn set(&mut self, role: ChromeRole, colour: Rgb) {
        self.0[role.index()] = Some(colour);
    }

    pub(crate) fn get(&self, role: ChromeRole) -> Option<Rgb> {
        self.0[role.index()]
    }
}

/// The Theme colours chrome is worked out from.
pub(crate) struct ChromeSource {
    pub background: Rgb,
    pub foreground: Rgb,
    pub selection_background: Rgb,
    pub selection_foreground: Option<Rgb>,
    pub yellow: Rgb,
    pub blue: Rgb,
}

pub(crate) fn work_out(source: &ChromeSource, stated: &StatedChrome) -> Chrome {
    let colour = |role: ChromeRole, worked_out: Rgb| stated.get(role).unwrap_or(worked_out);
    let raised = source.background.mix(source.foreground, RAISED);

    let title_bar = colour(ChromeRole::TitleBar, raised);
    let tab_strip = colour(ChromeRole::TabStrip, raised);
    let active_tab = colour(ChromeRole::ActiveTab, source.background);
    let dialog = colour(ChromeRole::Dialog, raised);
    let list_selection = colour(ChromeRole::ListSelection, source.selection_background);
    let control_bar = colour(ChromeRole::ControlBar, source.blue);

    // Worked-out text starts from a Theme colour and is made readable on
    // the background it ends up on.
    let text = |role: ChromeRole, start: Rgb, background: Rgb| {
        stated
            .get(role)
            .unwrap_or_else(|| start.with_contrast_against(background, MINIMUM_CONTRAST))
    };
    let fg = source.foreground;
    let on_control_bar = if source.background.contrast_ratio(control_bar)
        >= source.foreground.contrast_ratio(control_bar)
    {
        source.background
    } else {
        source.foreground
    };

    Chrome {
        title_bar,
        title_bar_text: text(ChromeRole::TitleBarText, fg, title_bar),
        tab_strip,
        tab_text: text(ChromeRole::TabText, fg, tab_strip),
        active_tab,
        active_tab_text: text(ChromeRole::ActiveTabText, fg, active_tab),
        dialog,
        dialog_text: text(ChromeRole::DialogText, fg, dialog),
        list_selection,
        list_selection_text: text(
            ChromeRole::ListSelectionText,
            source.selection_foreground.unwrap_or(fg),
            list_selection,
        ),
        alert: colour(ChromeRole::Alert, source.yellow),
        control_bar,
        control_bar_text: text(ChromeRole::ControlBarText, on_control_bar, control_bar),
    }
}
