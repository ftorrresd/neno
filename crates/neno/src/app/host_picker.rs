//! The host picker: it lists the Hosts to open (the Local Host under this
//! computer's name, the config file's, then the aliases of
//! `~/.ssh/config`), connects to any address typed into it, and adds
//! Hosts to the config file with its "Add host" form.
//!
//! [`HostPicker`] is the picker itself, on any [`WindowUi`]. A Window
//! shows it as an overlay (`host.choose`, Ctrl+Shift+H), and a Host chosen
//! there gets a Tab in that Window (ADR 0020, `window/host_picker.rs`).
//! [`PickerWindow`] shows it in a window of its own, which `neno
//! --new-window` and `neno` alone open (with nothing to restore, `neno`
//! opens the Local Host instead): a Host chosen there gets this very
//! window ([`super::Client`] puts a Window on the Host in it), unless the
//! Host has a Window of its own already: then that Window comes forward
//! and the picker closes.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use neno_client_core::config::{ConfigEdit, EditError, Host, LOCAL_HOST};
use neno_commands::fuzzy_match;
use neno_commands::ids;
use neno_platform::{Clipboard, Event};
use neno_render::ui::{
    Dialog, DialogButton, DialogField, ImeRequest, KeyInput, KeyResult, ListPicker, PickerItem,
    PickerOutcome, PickerPlacement, PointerEvent, PointerResult, TextField, TextPurpose, UiAction,
    WindowUi,
};
use neno_render::{Damage, Fonts, Frame};

use super::commands::Commands;
use super::look::Look;
use super::surface::Surface;

/// The Hosts the picker offers, as the app knows them when it opens.
#[derive(Clone, Debug, Default)]
pub struct HostChoices {
    /// Whether to list the Local Host first, under its display name.
    pub local: bool,
    /// The config file's Hosts, in file order.
    pub configured: Vec<Host>,
    /// The aliases of `~/.ssh/config` (those the config file names too
    /// are left out).
    pub aliases: Vec<String>,
    /// Why `~/.ssh/config` couldn't be read, if it couldn't.
    pub alias_problem: Option<String>,
    /// The Hosts with a Connection open, marked "open".
    pub open: BTreeSet<String>,
    /// The config file the "Add host" form writes to; `None`: no form.
    pub config_path: Option<PathBuf>,
    /// The local user, the remote user when nothing else names one.
    pub local_user: Option<String>,
}

/// What the app should do after an event in the picker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PickerNext {
    /// Keep it open.
    Open,
    /// Close it.
    Close,
    /// Open this Host (the form may have just added it to the config
    /// file).
    Connect(Host),
    /// Quit neno (`app.quit`).
    Quit,
}

/// What one of the picker's items does.
#[derive(Clone, Debug)]
enum Choice {
    Host(Host),
    /// Connect to what was typed, as `ssh` would.
    Typed(String),
    Add,
}

const GROUP_LOCAL: &str = "This computer";
const GROUP_CONFIGURED: &str = "Hosts";
const GROUP_ALIASES: &str = "~/.ssh/config";
const GROUP_MORE: &str = "More";

const ADD: &str = "add";
const CANCEL: &str = "cancel";

/// The "Add host" form's fields.
const ADDRESS: usize = 0;
const PORT: usize = 1;
const USER: usize = 2;
const AUTHENTICATION: usize = 3;

/// The host picker on a [`WindowUi`]: its list, or the "Add host" form
/// over it. The UI it is given is the one it opened on.
pub(crate) struct HostPicker {
    choices: HostChoices,
    /// What each of the picker's items does now.
    shown: Vec<Choice>,
    /// The picker's query while the form is open over it.
    query: String,
    /// The query the list was last filtered for.
    filtered: Option<String>,
}

impl HostPicker {
    /// Opens the picker on `ui`, offering `choices`.
    pub fn open(choices: HostChoices, ui: &mut WindowUi) -> HostPicker {
        let mut picker = HostPicker {
            choices,
            shown: Vec::new(),
            query: String::new(),
            filtered: None,
        };
        picker.show_picker(ui);
        picker
    }

    /// Offers `choices` from now on (a Host's Connection opened or
    /// closed, the config file changed), keeping what was typed.
    pub fn set_choices(&mut self, choices: HostChoices, ui: &mut WindowUi) {
        self.choices = choices;
        if ui.picker().is_some() {
            self.filter(ui);
        }
    }

    /// The list follows its query after typing (text the input method
    /// committed, a paste).
    pub fn sync(&mut self, ui: &mut WindowUi) {
        let query = ui.picker().map(|picker| picker.query().to_owned());
        if query.is_some() && query != self.filtered {
            self.filter(ui);
        }
    }

    /// What the picker does with what its widgets ask: `None` for what
    /// isn't the picker's (moving the window, say).
    pub fn action(&mut self, action: &UiAction, ui: &mut WindowUi) -> Option<PickerNext> {
        let next = match action {
            UiAction::Picker(PickerOutcome::QueryChanged) => {
                self.filter(ui);
                PickerNext::Open
            }
            UiAction::Picker(PickerOutcome::Accepted(index)) => self.accepted(*index, ui),
            UiAction::Picker(PickerOutcome::Cancelled) => PickerNext::Close,
            UiAction::Picker(_) => PickerNext::Open,
            UiAction::DialogPressed(ADD) => self.add_host(ui),
            UiAction::DialogPressed(_) | UiAction::DialogCancelled => {
                self.show_picker(ui);
                PickerNext::Open
            }
            _ => return None,
        };
        Some(next)
    }

    fn accepted(&mut self, index: usize, ui: &mut WindowUi) -> PickerNext {
        match self.shown.get(index).cloned() {
            Some(Choice::Host(host)) => PickerNext::Connect(host),
            Some(Choice::Typed(destination)) => PickerNext::Connect(Host::alias(destination)),
            Some(Choice::Add) => {
                self.show_form(ui);
                PickerNext::Open
            }
            None => PickerNext::Open,
        }
    }

    fn show_picker(&mut self, ui: &mut WindowUi) {
        let mut picker = ListPicker::with_search("Host name, ssh_config alias or address")
            .with_prompt("Open a host");
        if !self.query.is_empty()
            && let Some(field) = picker.search_mut()
        {
            field.set_text(&self.query);
        }
        ui.open_picker(picker, PickerPlacement::Top);
        self.filter(ui);
    }

    /// Lists what matches the picker's query: matching Hosts (the config
    /// file's first), connecting to what was typed if it isn't a Host's
    /// name, and adding a Host.
    fn filter(&mut self, ui: &mut WindowUi) {
        let Some(picker) = ui.picker() else {
            return;
        };
        self.filtered = Some(picker.query().to_owned());
        let query = picker.query().trim().to_owned();
        let mut matched: Vec<(i32, usize, PickerItem, Choice)> = Vec::new();
        // The Local Host, under this computer's name; `local` reaches it
        // too.
        let local = self.choices.local.then(|| {
            let host = self
                .choices
                .configured
                .iter()
                .find(|host| host.is_local())
                .cloned()
                .unwrap_or_else(Host::local);
            let title = host.display_name();
            (host, title, GROUP_LOCAL, None)
        });
        let configured = self
            .choices
            .configured
            .iter()
            .filter(|host| !host.is_local())
            .map(|host| {
                let detail = describe(host);
                (host.clone(), host.name.clone(), GROUP_CONFIGURED, detail)
            });
        let aliases = self
            .choices
            .aliases
            .iter()
            .filter(|alias| !self.choices.configured.iter().any(|h| &h.name == *alias))
            .filter(|alias| *alias != LOCAL_HOST)
            .map(|alias| {
                let host = Host::alias(alias.clone());
                (host, alias.clone(), GROUP_ALIASES, None)
            });
        for (order, (host, title, group, detail)) in local
            .into_iter()
            .chain(configured)
            .chain(aliases)
            .enumerate()
        {
            let found = match fuzzy_match(&query, &title) {
                Some(found) => found,
                // The Local Host by its reserved name: nothing to mark.
                None if host.is_local() => match fuzzy_match(&query, &host.name) {
                    Some(mut found) => {
                        found.positions.clear();
                        found
                    }
                    None => continue,
                },
                None => continue,
            };
            let detail = if self.choices.open.contains(&host.name) {
                Some("open".to_owned())
            } else {
                detail
            };
            let mut item = PickerItem::new(title)
                .in_group(group)
                .with_marked(found.positions);
            if let Some(detail) = detail {
                item = item.with_detail(detail);
            }
            matched.push((found.score, order, item, Choice::Host(host)));
        }
        if !query.is_empty() {
            // Best matches first, each group together.
            matched.sort_by(|a, b| {
                let group = |item: &PickerItem| match item.group.as_deref() {
                    Some(GROUP_LOCAL) => 0,
                    Some(GROUP_CONFIGURED) => 1,
                    _ => 2,
                };
                group(&a.2)
                    .cmp(&group(&b.2))
                    .then(b.0.cmp(&a.0))
                    .then(a.1.cmp(&b.1))
            });
        }
        let exact = matched.iter().any(|(_, _, item, choice)| {
            item.title == query || matches!(choice, Choice::Host(host) if host.name == query)
        });
        let (mut items, mut shown): (Vec<PickerItem>, Vec<Choice>) = matched
            .into_iter()
            .map(|(_, _, item, choice)| (item, choice))
            .unzip();
        if !query.is_empty() && !exact && is_destination(&query) {
            items.push(
                PickerItem::new(format!("Connect to {query}"))
                    .in_group(GROUP_MORE)
                    .with_detail("as ssh does"),
            );
            shown.push(Choice::Typed(query.clone()));
        }
        if self.choices.config_path.is_some() {
            items.push(PickerItem::new("Add host…").in_group(GROUP_MORE));
            shown.push(Choice::Add);
        }
        let picker = ui.picker_mut().expect("checked above");
        let empty = match &self.choices.alias_problem {
            Some(problem) => format!("No Hosts ({problem})"),
            None => "No Hosts".to_owned(),
        };
        picker.set_empty_text(empty);
        picker.set_items(items);
        self.shown = shown;
    }

    /// Opens the "Add host" form over the picker, with what was typed as
    /// its address.
    fn show_form(&mut self, ui: &mut WindowUi) {
        let typed = ui
            .picker()
            .map(|picker| picker.query().trim().to_owned())
            .unwrap_or_default();
        self.query = typed.clone();
        let user = self
            .choices
            .local_user
            .as_deref()
            .unwrap_or("your user name");
        let mut address = TextField::new().with_placeholder("host name or IP address");
        address.set_text(&typed);
        let mut authentication =
            TextField::new().with_placeholder("ssh-agent, password, or a key file's path");
        authentication.set_text("ssh-agent");
        let dialog = Dialog::new("Add host")
            .with_body(
                "neno adds it to its config file and connects. Authentication: \
                 ssh-agent, password, or a key file's path.",
            )
            .with_field(DialogField::new("Address", address))
            .with_field(DialogField::new(
                "Port",
                TextField::new().with_placeholder("22"),
            ))
            .with_field(DialogField::new(
                "User",
                TextField::new().with_placeholder(format!("{user}, or ~/.ssh/config's")),
            ))
            .with_field(DialogField::new("Authentication", authentication))
            .with_button(DialogButton::new(CANCEL, "Cancel").as_cancel())
            .with_button(DialogButton::new(ADD, "Add and connect").as_default());
        ui.open_dialog(dialog);
    }

    /// The form's "Add and connect": writes the Host into the config file
    /// (keeping its comments and formatting) and connects, or says what is
    /// wrong in the form.
    fn add_host(&mut self, ui: &mut WindowUi) -> PickerNext {
        let Some(path) = self.choices.config_path.clone() else {
            return PickerNext::Open;
        };
        let Some(dialog) = ui.dialog() else {
            return PickerNext::Open;
        };
        let field = |index| {
            dialog
                .field_text(index)
                .unwrap_or_default()
                .trim()
                .to_owned()
        };
        let form = AddHost {
            address: field(ADDRESS),
            port: field(PORT),
            user: field(USER),
            authentication: field(AUTHENTICATION),
        };
        let result = form.host(&self.choices).and_then(|host| {
            write_host(&path, &host)?;
            Ok(host)
        });
        match result {
            Ok(host) => PickerNext::Connect(host),
            Err(error) => {
                if let Some(dialog) = ui.dialog_mut() {
                    dialog.set_error(Some(error));
                }
                PickerNext::Open
            }
        }
    }
}

/// The window showing the host picker.
pub struct PickerWindow {
    ui: WindowUi,
    frame: Frame,
    background: u32,
    picker: HostPicker,
    commands: Commands,
    /// A paste into a field waits for the clipboard's text.
    field_paste: bool,
    ime_field: Option<ImeRequest>,
}

impl PickerWindow {
    /// The picker on `surface`, offering `choices`.
    pub fn open(
        choices: HostChoices,
        look: &Look,
        commands: Commands,
        surface: &mut dyn Surface,
    ) -> PickerWindow {
        let mut ui = WindowUi::new(
            Fonts::embedded(),
            surface.scale_factor(),
            look.theme.chrome(),
            "Open a host",
        );
        let (width, height) = surface.size();
        ui.set_size(width, height);
        let bg = look.theme.background();
        let picker = HostPicker::open(choices, &mut ui);
        let window = PickerWindow {
            ui,
            frame: Frame::new(0, 0),
            background: (u32::from(bg.r) << 16) | (u32::from(bg.g) << 8) | u32::from(bg.b),
            picker,
            commands,
            field_paste: false,
            ime_field: None,
        };
        surface.set_title("Open a host — neno");
        surface.request_redraw();
        window
    }

    /// Offers `choices` from now on (a Host's window opened or closed, the
    /// config file changed), keeping what was typed.
    pub fn set_choices(&mut self, choices: HostChoices, surface: &mut dyn Surface) {
        self.picker.set_choices(choices, &mut self.ui);
        surface.request_redraw();
    }

    /// Takes the keys bound to commands from the config file.
    pub fn set_commands(&mut self, commands: Commands) {
        self.commands = commands;
    }

    /// The window's widgets: the picker, or the "Add host" form.
    pub fn ui(&self) -> &WindowUi {
        &self.ui
    }

    /// The items the picker shows now, as titles.
    pub fn items(&self) -> Vec<String> {
        self.ui
            .picker()
            .map(|picker| picker.items().iter().map(|i| i.title.clone()).collect())
            .unwrap_or_default()
    }

    /// Handles an event from the window.
    pub fn event(&mut self, event: Event, surface: &mut dyn Surface) -> PickerNext {
        let next = match event {
            Event::Resized { width, height } => {
                self.ui.set_size(width, height);
                surface.request_redraw();
                PickerNext::Open
            }
            Event::ScaleChanged(scale) => {
                self.ui.set_scale(scale);
                surface.request_redraw();
                PickerNext::Open
            }
            Event::Redraw => {
                self.draw(surface);
                PickerNext::Open
            }
            Event::Key(key) => self.key(&key, surface),
            Event::ImePreedit { text, cursor } => {
                self.ui.preedit(&text, cursor);
                self.edited(surface)
            }
            Event::ImeCommit(text) => {
                self.ui.text(&text);
                self.edited(surface)
            }
            Event::ClipboardText { clipboard, text } => {
                if clipboard == Clipboard::Standard && std::mem::take(&mut self.field_paste) {
                    let text = text.unwrap_or_default();
                    self.ui.text(text.lines().next().unwrap_or_default());
                    return self.edited(surface);
                }
                PickerNext::Open
            }
            Event::Pointer { event, .. } => self.pointer(event, surface),
            Event::Focused(focused) => {
                self.ui.set_focused(focused);
                surface.request_redraw();
                PickerNext::Open
            }
            Event::CloseRequested => PickerNext::Close,
            _ => PickerNext::Open,
        };
        self.sync_ime(surface);
        next
    }

    fn key(&mut self, key: &neno_vt::KeyEvent, surface: &mut dyn Surface) -> PickerNext {
        if key.action == neno_vt::KeyAction::Release {
            return PickerNext::Open;
        }
        let Some(input) = KeyInput::from_vt(key) else {
            return PickerNext::Open;
        };
        let result = self.ui.key(&input, self.commands.bindings());
        surface.request_redraw();
        match result {
            // Escape: the user doesn't want a Host after all.
            KeyResult::Handled(Some(action)) => self.ui_action(action, surface),
            KeyResult::Paste => {
                self.field_paste = true;
                surface.read_clipboard(Clipboard::Standard);
                PickerNext::Open
            }
            // The picker is open already; other commands need a Host.
            KeyResult::Command(id) if id.as_str() == ids::HOST_CHOOSE => PickerNext::Open,
            KeyResult::Command(id) if id.as_str() == ids::APP_QUIT => PickerNext::Quit,
            KeyResult::Command(_) | KeyResult::Handled(None) | KeyResult::Terminal => {
                PickerNext::Open
            }
        }
    }

    fn pointer(&mut self, event: PointerEvent, surface: &mut dyn Surface) -> PickerNext {
        let result = self.ui.pointer(event);
        if let PointerEvent::Moved { x, y } = event {
            surface.set_cursor(self.ui.cursor_at(x, y));
        }
        let next = match result {
            // A click beside the picker: it stays, it's all the window has.
            PointerResult::Handled(Some(UiAction::Picker(PickerOutcome::Cancelled))) => {
                PickerNext::Open
            }
            PointerResult::Handled(Some(action)) => self.ui_action(action, surface),
            PointerResult::Handled(None) | PointerResult::Terminal => PickerNext::Open,
        };
        if self.ui.is_dirty() {
            surface.request_redraw();
        }
        next
    }

    fn ui_action(&mut self, action: UiAction, surface: &mut dyn Surface) -> PickerNext {
        surface.request_redraw();
        if let Some(next) = self.picker.action(&action, &mut self.ui) {
            return next;
        }
        match action {
            UiAction::StartMove => surface.drag_window(),
            UiAction::StartResize(direction) => surface.drag_resize_window(direction),
            UiAction::ShowWindowMenu { x, y } => surface.show_window_menu(x, y),
            UiAction::Minimize => surface.minimize(),
            UiAction::ToggleMaximize => {
                let maximized = surface.is_maximized();
                surface.set_maximized(!maximized);
                self.ui.title_bar_mut().set_maximized(!maximized);
            }
            UiAction::CloseWindow => return PickerNext::Close,
            _ => {}
        }
        PickerNext::Open
    }

    /// After typing into a field: the picker's list follows its query.
    fn edited(&mut self, surface: &mut dyn Surface) -> PickerNext {
        self.picker.sync(&mut self.ui);
        surface.request_redraw();
        PickerNext::Open
    }

    fn draw(&mut self, surface: &mut dyn Surface) {
        let (width, height) = surface.size();
        self.ui.set_size(width, height);
        // The picker is all the window shows: draw it whole.
        self.frame = Frame::from_pixels(
            width,
            height,
            vec![self.background; width as usize * height as usize],
        );
        self.ui.draw(&mut self.frame);
        if let Err(error) = surface.present(&self.frame, &Damage::full(width, height)) {
            eprintln!("neno: {error}");
        }
    }

    /// Points the input method at the focused field.
    fn sync_ime(&mut self, surface: &mut dyn Surface) {
        let field = self.ui.ime();
        if field == self.ime_field {
            return;
        }
        match field {
            Some(field) if field.purpose == TextPurpose::Password => surface.disable_ime(),
            Some(field) => {
                let area = field.area;
                surface.enable_ime((area.x, area.y, area.width, area.height));
            }
            None => surface.disable_ime(),
        }
        self.ime_field = field;
    }
}

/// How a configured Host is reached, for its row: `user@address:port`,
/// whatever the file says of it.
fn describe(host: &Host) -> Option<String> {
    let address = host.address.as_deref().filter(|a| *a != host.name);
    if address.is_none() && host.user.is_none() && host.port.is_none() {
        return None;
    }
    let mut text = String::new();
    if let Some(user) = &host.user {
        text.push_str(user);
        text.push('@');
    }
    text.push_str(address.unwrap_or(&host.name));
    if let Some(port) = host.port {
        text.push_str(&format!(":{port}"));
    }
    Some(text)
}

/// Whether `text` can be connected to as `ssh` would: one word that isn't
/// an option.
fn is_destination(text: &str) -> bool {
    !text.is_empty() && !text.starts_with('-') && !text.chars().any(char::is_whitespace)
}

/// What the "Add host" form holds.
struct AddHost {
    address: String,
    port: String,
    user: String,
    authentication: String,
}

impl AddHost {
    /// The Host the form describes, or what is wrong with it.
    fn host(&self, choices: &HostChoices) -> Result<Host, String> {
        if self.address.is_empty() {
            return Err("Address: write the Host's name or IP address".to_owned());
        }
        if !is_destination(&self.address) {
            return Err("Address: one word, without spaces, not starting with -".to_owned());
        }
        if self.address.contains('@') {
            return Err("Address: write the user in the User field".to_owned());
        }
        // In any case: the config file warns about `[hosts.Local]` too.
        if self.address.eq_ignore_ascii_case(LOCAL_HOST) {
            return Err(
                "`local` is this computer, the Local Host; it has no SSH settings".to_owned(),
            );
        }
        if choices.configured.iter().any(|h| h.name == self.address) {
            return Err(format!(
                "{} is in the host list already: pick it there",
                self.address
            ));
        }
        let port = match self.port.as_str() {
            "" => None,
            port => match port.parse::<u16>() {
                Ok(port) if port > 0 => Some(port),
                _ => return Err("Port: a number from 1 to 65535".to_owned()),
            },
        };
        if self.user.chars().any(char::is_whitespace) {
            return Err("User: a user name has no spaces".to_owned());
        }
        let identity_file = match self.authentication.as_str() {
            "" | "ssh-agent" | "agent" | "password" => None,
            file => {
                let path = PathBuf::from(file);
                if !looks_like_path(file) {
                    return Err("Authentication: ssh-agent, password, or a key file's path \
                         (such as ~/.ssh/id_ed25519)"
                        .to_owned());
                }
                if !expand_home(&path).is_file() {
                    return Err(format!("Authentication: there is no key file at {file}"));
                }
                Some(path)
            }
        };
        Ok(Host {
            name: self.address.clone(),
            address: None,
            user: (!self.user.is_empty()).then(|| self.user.clone()),
            port,
            identity_file,
            ..Host::alias(self.address.clone())
        })
    }
}

fn looks_like_path(text: &str) -> bool {
    text.starts_with('~') || text.starts_with('/') || text.starts_with('.') || text.contains('/')
}

/// `~` is the home directory, as the config file reads it; so are relative
/// paths.
fn expand_home(path: &Path) -> PathBuf {
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default();
    match path.strip_prefix("~") {
        Ok(rest) => home.join(rest),
        Err(_) => home.join(path),
    }
}

/// Adds `host` to the config file at `path`.
fn write_host(path: &Path, host: &Host) -> Result<(), String> {
    let mut edit = ConfigEdit::open(path).map_err(|error| describe_edit_error(&error))?;
    edit.set_host(host);
    edit.save().map_err(|error| describe_edit_error(&error))
}

fn describe_edit_error(error: &EditError) -> String {
    match error {
        EditError::Changed { .. } => {
            "The config file was changed meanwhile: press Add and connect again".to_owned()
        }
        error => error.to_string(),
    }
}
