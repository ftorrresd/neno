//! The window's links to its Hosts as the user sees them: each
//! Connection's state in its Host's group header (and a banner, and the
//! notice while no Session is shown), and the dialogs the login asks: a
//! new host key's fingerprint, a key's passphrase, the password, each
//! keyboard-interactive round, and a changed host key, which blocks the
//! Host until the user trusts the new key or gives up. The app picks the
//! Window a login asks in: the one whose action started the Connection,
//! else the one focused last; each dialog names its Host.
//!
//! Secrets typed into these dialogs go straight from the field into a
//! [`Secret`] for the login, and the field is wiped; nothing is logged.

use std::collections::VecDeque;
use std::rc::Rc;

use neno_client_core::Secret;
use neno_client_core::bridge::ConnectError;
use neno_client_core::connection::ConnectionState;
use neno_client_core::ssh::{
    ChangedHostKey, HostKeyDecision, KeyboardInteractiveRequest, NewHostKey, PassphraseRequest,
    PasswordRequest, SshError,
};
use neno_render::ui::{Banner, BannerKind, Dialog, DialogButton, DialogField, TextField};

use super::super::core::Message;
use super::super::host_connection::HostConnection;
use super::super::prompts::Prompt;
use super::super::surface::Surface;
use super::Window;
use super::dialogs::OpenDialog;

/// The banner saying the window isn't connected, and what to do.
pub(super) const CONNECTION_BANNER: u64 = 10;
/// The banner naming the ssh_config directives the connection didn't
/// honour.
const SSH_CONFIG_BANNER: u64 = 11;
/// The banners of the other Hosts' Connections, by their groups: from
/// here up.
const HOST_BANNERS: u64 = 1 << 32;

/// The banner of the Connection of the Host in Tab-row group `group`
/// (other than the Window's own Host).
pub(super) fn host_banner_id(group: u64) -> u64 {
    HOST_BANNERS + group
}

/// The group whose Host's banner `id` is, if it is one.
pub(super) fn host_banner_group(id: u64) -> Option<u64> {
    id.checked_sub(HOST_BANNERS)
}

/// Dialog buttons.
const ANSWER: &str = "login-answer";
const DECLINE: &str = "login-decline";
const TRUST_CHANGED: &str = "host-key-trust";
const KEEP_OLD: &str = "host-key-disconnect";

/// Banner buttons.
const RETRY: &str = "retry";
const LOG_IN: &str = "log-in";
const REVIEW_KEY: &str = "review-host-key";

/// What the window's dialog is asking, if it asks for the login.
pub(super) enum Asking {
    /// A question from the SSH layer.
    Prompt(Box<HostPrompt>),
    /// Whether to trust the key a Host presents in place of the one known.
    ChangedKey(Rc<HostConnection>, Box<ChangedHostKey>),
}

/// A question of the login to the Host called `host` (as the user sees
/// it).
pub(crate) struct HostPrompt {
    pub host: String,
    pub prompt: Prompt,
}

/// The login's questions not shown yet (the one shown is
/// `Window::dialog`'s).
pub(super) type Waiting = VecDeque<HostPrompt>;

impl Window {
    /// Where the Connection to the Host is now: the title bar, a banner,
    /// and the notice say so; the first time it is connected, the first
    /// Tab opens.
    pub(super) fn link_state(&mut self, state: ConnectionState, surface: &mut dyn Surface) {
        // A login that gave up (the Host's grace time, a dropped link)
        // takes its question with it.
        self.drop_unanswerable(surface);
        if state == self.state {
            return;
        }
        self.state = state.clone();
        self.shown_hosts[0].state = state.clone();
        let status = status(&self.state);
        self.view
            .ui_mut()
            .title_bar_mut()
            .set_status(status.map(str::to_owned));
        match state {
            ConnectionState::Connected => {
                self.remove_connection_banner(surface);
                // Transfers the lost link interrupted go on.
                self.resume_transfers();
                if !self.first_tabs_opened {
                    let warnings = self.connection.warnings();
                    for warning in &warnings {
                        eprintln!("neno: {}: {warning}", self.connection.display_name());
                    }
                    if warnings.is_empty() {
                        self.remove_banner(SSH_CONFIG_BANNER, surface);
                    } else {
                        // Seen in the window: a desktop launch shows no
                        // standard error.
                        let text = format!(
                            "~/.ssh/config for {}: {}",
                            self.connection.display_name(),
                            warnings.join("; ")
                        );
                        self.show_banner(
                            Banner::new(SSH_CONFIG_BANNER, BannerKind::Warning, text).dismissible(),
                            surface,
                        );
                    }
                    self.first_tabs_opened = true;
                    // A Recipe's Tabs, the Workspace's, or a new Session.
                    self.reached(surface);
                }
            }
            ConnectionState::Connecting
            | ConnectionState::Authenticating
            | ConnectionState::Installing => {
                // Retrying: the banner goes until the attempt settles.
                self.remove_connection_banner(surface);
            }
            ConnectionState::Reconnecting { attempt, error, .. } => {
                let text = format!(
                    "The connection to {} was lost ({error}). Reconnecting, attempt {}…",
                    self.connection.display_name(),
                    attempt + 1
                );
                eprintln!("neno: {text}");
                self.show_connection_banner(
                    Banner::new(CONNECTION_BANNER, BannerKind::Warning, text)
                        .with_action(RETRY, "Retry now"),
                    surface,
                );
            }
            ConnectionState::AuthenticationRequired { error } => {
                let text = format!(
                    "{} needs you to log in again: {error}",
                    self.connection.display_name()
                );
                eprintln!("neno: {text}");
                self.show_connection_banner(
                    Banner::new(CONNECTION_BANNER, BannerKind::Warning, text)
                        .with_action(LOG_IN, "Log in"),
                    surface,
                );
            }
            ConnectionState::Failed { error } => {
                let text = format!(
                    "Could not connect to {}: {error}",
                    self.connection.display_name()
                );
                eprintln!("neno: {text}");
                let changed = changed_key(&error).cloned().map(Box::new);
                let banner = Banner::new(CONNECTION_BANNER, BannerKind::Warning, text);
                let banner = match &changed {
                    Some(_) => banner.with_action(REVIEW_KEY, "Review the new key"),
                    None => banner.with_action(RETRY, "Retry"),
                };
                self.show_connection_banner(banner, surface);
                if let Some(changed) = changed {
                    let connection = self.connection.clone();
                    self.ask_about_changed_key(connection, changed, surface);
                }
            }
            _ => {}
        }
        self.show_notice();
        self.view.invalidate();
        surface.request_redraw();
    }

    /// The text the window shows while it has no Session to show.
    pub(super) fn link_notice(&self) -> String {
        state_notice(&self.connection.display_name(), &self.state, &self.notice)
    }

    /// A banner for the Connection of a Host the Window shows besides its
    /// own, while it isn't connected and needs the user, or nothing.
    pub(super) fn host_banner(
        &mut self,
        connection: &Rc<HostConnection>,
        state: &ConnectionState,
        surface: &mut dyn Surface,
    ) {
        let Some(group) = (self.shown_hosts.iter())
            .find(|h| Rc::ptr_eq(&h.connection, connection))
            .map(|h| h.group)
        else {
            return;
        };
        let id = host_banner_id(group);
        let host = connection.display_name();
        let banner = match state {
            ConnectionState::Reconnecting { attempt, error, .. } => Some(
                Banner::new(
                    id,
                    BannerKind::Warning,
                    format!(
                        "The connection to {host} was lost ({error}). Reconnecting, attempt {}…",
                        attempt + 1
                    ),
                )
                .with_action(RETRY, "Retry now"),
            ),
            ConnectionState::AuthenticationRequired { error } => Some(
                Banner::new(
                    id,
                    BannerKind::Warning,
                    format!("{host} needs you to log in again: {error}"),
                )
                .with_action(LOG_IN, "Log in"),
            ),
            ConnectionState::Failed { error } => {
                let banner = Banner::new(
                    id,
                    BannerKind::Warning,
                    format!("Could not connect to {host}: {error}"),
                );
                let changed = changed_key(error).cloned().map(Box::new);
                let banner = match &changed {
                    Some(_) => banner.with_action(REVIEW_KEY, "Review the new key"),
                    None => banner.with_action(RETRY, "Retry"),
                };
                if let Some(changed) = changed {
                    self.ask_about_changed_key(connection.clone(), changed, surface);
                }
                Some(banner)
            }
            _ => None,
        };
        let shown = self.view.ui().banners().iter().find(|b| b.id == id);
        match banner {
            Some(banner) if shown.map(|b| &b.text) != Some(&banner.text) => {
                eprintln!("neno: {}", banner.text);
                self.show_banner(banner, surface);
            }
            Some(_) => {}
            None => self.remove_banner(id, surface),
        }
    }

    /// A button of the banner of the Connection of the Host in group
    /// `group`.
    pub(super) fn host_banner_action(
        &mut self,
        group: u64,
        action: &str,
        surface: &mut dyn Surface,
    ) {
        let Some(host) = self.shown_hosts.iter().find(|h| h.group == group) else {
            return;
        };
        let connection = host.connection.clone();
        match action {
            RETRY | LOG_IN => connection.retry(),
            REVIEW_KEY => {
                if let Some(changed) = host.state.error().and_then(changed_key).cloned() {
                    self.ask_about_changed_key(connection, Box::new(changed), surface);
                }
            }
            _ => {}
        }
    }

    /// A question from the login: shown at once, or after the one shown.
    pub(super) fn prompt(&mut self, prompt: HostPrompt, surface: &mut dyn Surface) {
        if matches!(self.dialog, Some(OpenDialog::Login(_))) {
            self.waiting.push_back(prompt);
        } else {
            self.show_prompt(prompt, surface);
        }
    }

    /// Recording a changed host key of the Host called `host` that the
    /// user trusted finished: connect again with it.
    pub(super) fn trusted(
        &mut self,
        host: &str,
        result: Result<(), String>,
        surface: &mut dyn Surface,
    ) {
        let Some(entry) = self
            .shown_hosts
            .iter()
            .find(|h| h.connection.name() == host)
        else {
            return;
        };
        let (connection, group) = (entry.connection.clone(), entry.group);
        match result {
            Ok(()) => connection.retry(),
            Err(error) => {
                eprintln!("neno: {}: {error}", connection.display_name());
                let id = match Rc::ptr_eq(&connection, &self.connection) {
                    true => CONNECTION_BANNER,
                    false => host_banner_id(group),
                };
                self.show_connection_banner(
                    Banner::new(id, BannerKind::Warning, error)
                        .with_action(REVIEW_KEY, "Review the new key"),
                    surface,
                );
            }
        }
    }

    /// A banner's button about the Connection.
    pub(super) fn connection_banner_action(&mut self, action: &str, surface: &mut dyn Surface) {
        match action {
            RETRY | LOG_IN => self.connection.retry(),
            REVIEW_KEY => {
                if let Some(changed) = self
                    .state
                    .error()
                    .and_then(changed_key)
                    .cloned()
                    .map(Box::new)
                {
                    let connection = self.connection.clone();
                    self.ask_about_changed_key(connection, changed, surface);
                }
            }
            _ => {}
        }
    }

    /// The login's dialog was answered (`button`; `None`: cancelled).
    pub(super) fn login_answered(&mut self, asking: Asking, button: Option<&str>) {
        let answered = button == Some(ANSWER) || button == Some(TRUST_CHANGED);
        match asking {
            Asking::Prompt(prompt) => self.answer(prompt.prompt, answered),
            Asking::ChangedKey(connection, changed) if answered => {
                self.trust_changed_key(&connection, *changed);
            }
            // The window stays as it is: not connected, saying why.
            Asking::ChangedKey(..) => {}
        }
        self.view.ui_mut().close_overlay();
    }

    /// Sends the answer the open dialog holds, or declines.
    fn answer(&mut self, prompt: Prompt, answered: bool) {
        let dialog = self.view.ui_mut().dialog_mut();
        match prompt {
            Prompt::HostKey { answer, .. } => {
                let decision = if answered {
                    HostKeyDecision::Trust
                } else {
                    HostKeyDecision::Refuse
                };
                let _ = answer.send(decision);
            }
            Prompt::Passphrase { answer, .. } | Prompt::Password { answer, .. } => {
                let secret = answered
                    .then(|| dialog.and_then(|d| d.take_field_text(0)))
                    .flatten()
                    .map(|text| Secret::from(text.as_str()));
                let _ = answer.send(secret);
            }
            Prompt::KeyboardInteractive { request, answer } => {
                let secrets = answered
                    .then(|| {
                        let dialog = dialog?;
                        (0..request.prompts.len())
                            .map(|i| dialog.take_field_text(i).map(|t| Secret::from(t.as_str())))
                            .collect::<Option<Vec<_>>>()
                    })
                    .flatten();
                let _ = answer.send(secrets);
            }
        }
    }

    /// Shows a question of the login's; `false` if nobody waits for its
    /// answer any more.
    pub(super) fn show_prompt(&mut self, prompt: HostPrompt, surface: &mut dyn Surface) -> bool {
        if prompt_abandoned(&prompt.prompt) {
            return false;
        }
        let host = &prompt.host;
        let dialog = match &prompt.prompt {
            Prompt::HostKey { key, .. } => new_host_key_dialog(host, key),
            Prompt::Passphrase { request, .. } => passphrase_dialog(host, request),
            Prompt::Password { request, .. } => password_dialog(host, request),
            Prompt::KeyboardInteractive { request, .. } => {
                keyboard_interactive_dialog(host, request)
            }
        };
        self.open_dialog(
            OpenDialog::Login(Asking::Prompt(Box::new(prompt))),
            dialog,
            surface,
        );
        true
    }

    /// The changed host key's dialog: the window can't connect until the
    /// user trusts the new key here.
    fn ask_about_changed_key(
        &mut self,
        connection: Rc<HostConnection>,
        changed: Box<ChangedHostKey>,
        surface: &mut dyn Surface,
    ) {
        if matches!(self.dialog, Some(OpenDialog::Login(Asking::ChangedKey(..)))) {
            return;
        }
        let dialog = changed_host_key_dialog(&connection.display_name(), &changed);
        self.open_dialog(
            OpenDialog::Login(Asking::ChangedKey(connection, changed)),
            dialog,
            surface,
        );
    }

    fn trust_changed_key(&mut self, connection: &Rc<HostConnection>, changed: ChangedHostKey) {
        let connector = self.core.connector.clone();
        let host = connection.host().clone();
        let name = host.name.clone();
        let inbox = self.inbox.clone();
        self.core.runtime.spawn(async move {
            let result =
                tokio::task::spawn_blocking(move || connector.trust_changed_key(&host, &changed))
                    .await
                    .unwrap_or_else(|error| Err(error.to_string()));
            inbox.post(Message::Trusted { host: name, result });
        });
    }

    /// Closes the login's dialog if its question can't be answered any
    /// more (the login gave up meanwhile), and drops such waiting ones.
    fn drop_unanswerable(&mut self, surface: &mut dyn Surface) {
        self.waiting
            .retain(|prompt| !prompt_abandoned(&prompt.prompt));
        self.close_dialog_if(
            |open| {
                matches!(open, OpenDialog::Login(Asking::Prompt(prompt)) if prompt_abandoned(&prompt.prompt))
            },
            surface,
        );
    }

    fn show_connection_banner(&mut self, banner: Banner, surface: &mut dyn Surface) {
        self.show_banner(banner, surface);
    }

    fn remove_connection_banner(&mut self, surface: &mut dyn Surface) {
        if self
            .view
            .ui()
            .banners()
            .iter()
            .any(|banner| banner.id == CONNECTION_BANNER)
        {
            self.view.ui_mut().remove_banner(CONNECTION_BANNER);
            self.resized(surface.size(), surface);
        }
    }
}

/// What the window shows for `host` while its Connection is at `state`
/// and it has no Session to show (`connected`: what it shows once
/// connected).
pub(super) fn state_notice(host: &str, state: &ConnectionState, connected: &str) -> String {
    match state {
        ConnectionState::Connecting => format!("Connecting to {host}…"),
        ConnectionState::Authenticating => format!("Logging in to {host}…"),
        ConnectionState::Installing => format!("Installing neno-server on {host}…"),
        ConnectionState::Connected => connected.to_owned(),
        ConnectionState::Reconnecting { error, .. } => {
            format!("The connection to {host} was lost:\n\n{error}\n\nReconnecting…")
        }
        ConnectionState::AuthenticationRequired { error } => {
            format!("{host} needs you to log in:\n\n{error}\n\nChoose Log in above to try again.")
        }
        ConnectionState::Failed { error } => {
            format!("Could not connect to {host}:\n\n{error}")
        }
        _ => format!("Not connected to {host}."),
    }
}

/// What a Host's header (or the title bar) says after its name; nothing
/// while connected.
pub(super) fn status(state: &ConnectionState) -> Option<&'static str> {
    match state {
        ConnectionState::Connected => None,
        ConnectionState::Connecting => Some("connecting"),
        ConnectionState::Authenticating => Some("authenticating"),
        ConnectionState::Installing => Some("installing"),
        ConnectionState::Reconnecting { .. } => Some("reconnecting"),
        ConnectionState::AuthenticationRequired { .. } => Some("needs authentication"),
        ConnectionState::Failed { .. } => Some("failed"),
        _ => Some("disconnected"),
    }
}

/// The changed host key behind a failure, if that is what it is.
fn changed_key(error: &ConnectError) -> Option<&ChangedHostKey> {
    match error {
        ConnectError::Ssh(SshError::HostKeyChanged(changed)) => Some(changed),
        _ => None,
    }
}

/// Whether nobody waits for the answer any more.
fn prompt_abandoned(prompt: &Prompt) -> bool {
    match prompt {
        Prompt::HostKey { answer, .. } => answer.is_closed(),
        Prompt::Passphrase { answer, .. } | Prompt::Password { answer, .. } => answer.is_closed(),
        Prompt::KeyboardInteractive { answer, .. } => answer.is_closed(),
    }
}

/// `host` (`address`, port `port`), leaving out what repeats the name.
fn where_(host: &str, address: &str, port: u16) -> String {
    if address == host && port == 22 {
        host.to_owned()
    } else if port == 22 {
        format!("{host} ({address})")
    } else {
        format!("{host} ({address}, port {port})")
    }
}

/// A host key seen for the first time: its fingerprint, and an explicit
/// choice. Enter doesn't trust it.
pub(super) fn new_host_key_dialog(host: &str, key: &NewHostKey) -> Dialog {
    let mut body = format!(
        "neno has not connected to {} before, so it can't tell whether this is \
         really that Host. Compare the fingerprint below with the one its \
         administrator gave you (`ssh-keygen -lf` on the Host's key) before you trust it.",
        where_(host, &key.host, key.port)
    );
    if !key.other_known_algorithms.is_empty() {
        body.push_str(&format!(
            "\nneno already knows a key of another type for it ({}): a new type \
             of key deserves a closer look.",
            key.other_known_algorithms.join(", ")
        ));
    }
    Dialog::new(format!("Trust the host key of {host}?"))
        .with_body(body)
        .with_detail(format!("{} {}", key.algorithm(), key.fingerprint()))
        .with_button(DialogButton::new(ANSWER, "Trust and connect"))
        .with_button(
            DialogButton::new(DECLINE, "Don't connect")
                .as_cancel()
                .as_default(),
        )
}

/// A changed host key: the old key, the advice for OpenSSH's files, and an
/// explicit trust step. Enter disconnects.
pub(super) fn changed_host_key_dialog(host: &str, changed: &ChangedHostKey) -> Dialog {
    let mut body = format!(
        "{} presents a different host key from the one neno knows. Someone could be \
         intercepting the connection, or the Host was reinstalled. neno won't connect \
         until you trust the new key.",
        where_(host, &changed.host, changed.port)
    );
    let mut detail = format!("{} {}", changed.key.algorithm(), changed.fingerprint());
    if let Some(advice) = changed.ssh_keygen_advice() {
        body.push_str(
            "\nIf you expected this, trust the new key here, and remove the old one \
             from OpenSSH's known_hosts too:",
        );
        detail = format!("{}\n{detail}", advice_commands(&advice));
    }
    Dialog::new(format!("The host key of {host} has changed"))
        .with_body(body)
        .with_detail(detail)
        .with_button(DialogButton::new(TRUST_CHANGED, "Trust the new key"))
        .with_button(
            DialogButton::new(KEEP_OLD, "Disconnect")
                .as_cancel()
                .as_default(),
        )
}

/// The `ssh-keygen -R …` commands in the client core's advice, one a
/// line.
fn advice_commands(advice: &str) -> String {
    let commands = advice
        .find("ssh-keygen -R")
        .map_or(advice, |start| &advice[start..]);
    commands.replace(" and ssh-keygen -R", "\nssh-keygen -R")
}

pub(super) fn passphrase_dialog(host: &str, request: &PassphraseRequest) -> Dialog {
    let name = request.path.file_name().map_or_else(
        || request.path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    );
    let mut dialog = Dialog::new(format!("Unlock {name}"))
        .with_body(format!(
            "The key {} is encrypted. Enter its passphrase to log in to {host}.",
            request.path.display()
        ))
        .with_field(DialogField::new("Passphrase", TextField::secret()))
        .with_button(DialogButton::new(DECLINE, "Skip this key").as_cancel())
        .with_button(DialogButton::new(ANSWER, "Unlock").as_default());
    if request.attempt > 1 {
        dialog.set_error(Some("Wrong passphrase. Try again.".to_owned()));
    }
    dialog
}

pub(super) fn password_dialog(host: &str, request: &PasswordRequest) -> Dialog {
    let mut dialog = Dialog::new(format!("Log in to {host}"))
        .with_body(format!(
            "{} asks for {}'s password.",
            where_(host, &request.host, request.port),
            request.user
        ))
        .with_field(DialogField::new("Password", TextField::secret()))
        .with_button(DialogButton::new(DECLINE, "Cancel").as_cancel())
        .with_button(DialogButton::new(ANSWER, "Log in").as_default());
    if request.attempt > 1 {
        dialog.set_error(Some("Wrong password. Try again.".to_owned()));
    }
    dialog
}

/// One keyboard-interactive round: the Host's own title, text and
/// questions; hidden answers unless the Host says they may show.
pub(super) fn keyboard_interactive_dialog(
    host: &str,
    request: &KeyboardInteractiveRequest,
) -> Dialog {
    let title = match request.name.trim() {
        "" => format!("Log in to {host}"),
        name => name.to_owned(),
    };
    let mut body = format!(
        "{} asks {}:",
        where_(host, &request.host, request.port),
        request.user
    );
    if !request.instructions.trim().is_empty() {
        body = format!("{body}\n{}", request.instructions.trim());
    }
    let mut dialog = Dialog::new(title).with_body(body);
    for prompt in &request.prompts {
        let field = if prompt.echo {
            TextField::new()
        } else {
            TextField::secret()
        };
        let label = prompt.text.trim().trim_end_matches(':').trim_end();
        dialog = dialog.with_field(DialogField::new(label, field));
    }
    let mut dialog = dialog
        .with_button(DialogButton::new(DECLINE, "Cancel").as_cancel())
        .with_button(DialogButton::new(ANSWER, "Continue").as_default());
    if request.attempt > 1 && request.round == 1 {
        dialog.set_error(Some("That didn't work. Try again.".to_owned()));
    }
    dialog
}
