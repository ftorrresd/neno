//! The window's link to its Host as the user sees it: the Connection's
//! state in the title bar (and a banner, and the notice while no Session
//! is shown), and the dialogs the login asks: a new host key's
//! fingerprint, a key's passphrase, the password, each keyboard-interactive
//! round, and a changed host key, which blocks the window until the user
//! trusts the new key or gives up.
//!
//! Secrets typed into these dialogs go straight from the field into a
//! [`Secret`] for the login, and the field is wiped; nothing is logged.

use std::collections::VecDeque;

use neno_client_core::Secret;
use neno_client_core::bridge::ConnectError;
use neno_client_core::connection::ConnectionState;
use neno_client_core::ssh::{
    ChangedHostKey, HostKeyDecision, KeyboardInteractiveRequest, NewHostKey, PassphraseRequest,
    PasswordRequest, SshError,
};
use neno_render::ui::{Banner, BannerKind, Dialog, DialogButton, DialogField, TextField};

use super::super::core::{Message, connected_warnings};
use super::super::prompts::Prompt;
use super::super::surface::Surface;
use super::{Connection, Link};

/// The banner saying the window isn't connected, and what to do.
pub(super) const CONNECTION_BANNER: u64 = 10;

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
    Prompt(Box<Prompt>),
    /// Whether to trust the key a Host presents in place of the one known.
    ChangedKey(Box<ChangedHostKey>),
}

/// The login's questions not shown yet (the one shown is in
/// `Connection::asking`).
pub(super) type Waiting = VecDeque<Prompt>;

impl Connection {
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
                if !matches!(self.link, Link::Connected(_)) {
                    for warning in connected_warnings(self.remote.connection()) {
                        eprintln!("neno: {}: {warning}", self.host.name);
                    }
                    self.link = Link::Connected(self.remote.clone());
                    // A window opened for a Recipe shows its Tabs, not a
                    // new Session.
                    if self.has_recipe_parts() {
                        self.start_recipe_parts();
                    } else if self.tabs.is_empty() {
                        self.open_new_tab(surface);
                    }
                }
            }
            ConnectionState::Connecting
            | ConnectionState::Authenticating
            | ConnectionState::Installing => {
                // Retrying: the banner goes until the attempt settles.
                if !matches!(self.link, Link::Connected(_)) {
                    self.link = Link::Connecting;
                }
                self.remove_connection_banner(surface);
            }
            ConnectionState::Reconnecting { attempt, error, .. } => {
                let text = format!(
                    "The connection to {} was lost ({error}). Reconnecting, attempt {}…",
                    self.host.name,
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
                let text = format!("{} needs you to log in again: {error}", self.host.name);
                eprintln!("neno: {text}");
                self.not_connected();
                self.show_connection_banner(
                    Banner::new(CONNECTION_BANNER, BannerKind::Warning, text)
                        .with_action(LOG_IN, "Log in"),
                    surface,
                );
            }
            ConnectionState::Failed { error } => {
                let text = format!("Could not connect to {}: {error}", self.host.name);
                eprintln!("neno: {text}");
                self.not_connected();
                let changed = changed_key(&error).cloned().map(Box::new);
                let banner = Banner::new(CONNECTION_BANNER, BannerKind::Warning, text);
                let banner = match &changed {
                    Some(_) => banner.with_action(REVIEW_KEY, "Review the new key"),
                    None => banner.with_action(RETRY, "Retry"),
                };
                self.show_connection_banner(banner, surface);
                if let Some(changed) = changed {
                    self.ask_about_changed_key(changed, surface);
                }
            }
            ConnectionState::Disconnected => self.not_connected(),
            _ => {}
        }
        self.show_notice();
        self.view.invalidate();
        surface.request_redraw();
    }

    /// The text the window shows while it has no Session to show.
    pub(super) fn link_notice(&self) -> String {
        let host = &self.host.name;
        match &self.state {
            ConnectionState::Connecting => format!("Connecting to {host}…"),
            ConnectionState::Authenticating => format!("Logging in to {host}…"),
            ConnectionState::Installing => format!("Installing neno-server on {host}…"),
            ConnectionState::Connected => self.notice.clone(),
            ConnectionState::Reconnecting { error, .. } => {
                format!("The connection to {host} was lost:\n\n{error}\n\nReconnecting…")
            }
            ConnectionState::AuthenticationRequired { error } => format!(
                "{host} needs you to log in:\n\n{error}\n\nChoose Log in above to try again."
            ),
            ConnectionState::Failed { error } => {
                format!("Could not connect to {host}:\n\n{error}")
            }
            _ => format!("Not connected to {host}."),
        }
    }

    /// A question from the login: shown at once, or after the one shown.
    pub(super) fn prompt(&mut self, prompt: Prompt, surface: &mut dyn Surface) {
        if self.asking.is_some() {
            self.waiting.push_back(prompt);
        } else {
            self.show_prompt(prompt, surface);
        }
    }

    /// Recording a changed host key the user trusted finished: connect
    /// again with it.
    pub(super) fn trusted(&mut self, result: Result<(), String>, surface: &mut dyn Surface) {
        match result {
            Ok(()) => self.remote.connection().retry(),
            Err(error) => {
                eprintln!("neno: {}: {error}", self.host.name);
                self.show_connection_banner(
                    Banner::new(CONNECTION_BANNER, BannerKind::Warning, error)
                        .with_action(REVIEW_KEY, "Review the new key"),
                    surface,
                );
            }
        }
    }

    /// A banner's button about the Connection.
    pub(super) fn connection_banner_action(&mut self, action: &str, surface: &mut dyn Surface) {
        match action {
            RETRY | LOG_IN => self.remote.connection().retry(),
            REVIEW_KEY => {
                if let Some(changed) = self
                    .state
                    .error()
                    .and_then(changed_key)
                    .cloned()
                    .map(Box::new)
                {
                    self.ask_about_changed_key(changed, surface);
                }
            }
            _ => {}
        }
    }

    /// A button of the login's dialog. `false` if the dialog isn't the
    /// login's.
    pub(super) fn login_dialog_pressed(
        &mut self,
        button: Option<&str>,
        surface: &mut dyn Surface,
    ) -> bool {
        let Some(asking) = self.asking.take() else {
            return false;
        };
        let answered = button == Some(ANSWER) || button == Some(TRUST_CHANGED);
        match asking {
            Asking::Prompt(prompt) => self.answer(*prompt, answered),
            Asking::ChangedKey(changed) if answered => self.trust_changed_key(*changed),
            // The window stays as it is: not connected, saying why.
            Asking::ChangedKey(_) => {}
        }
        self.view.ui_mut().close_overlay();
        if let Some(next) = self.waiting.pop_front() {
            self.show_prompt(next, surface);
        }
        surface.request_redraw();
        true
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

    fn show_prompt(&mut self, prompt: Prompt, surface: &mut dyn Surface) {
        if prompt_abandoned(&prompt) {
            return;
        }
        let dialog = match &prompt {
            Prompt::HostKey { key, .. } => new_host_key_dialog(&self.host.name, key),
            Prompt::Passphrase { request, .. } => passphrase_dialog(&self.host.name, request),
            Prompt::Password { request, .. } => password_dialog(&self.host.name, request),
            Prompt::KeyboardInteractive { request, .. } => {
                keyboard_interactive_dialog(&self.host.name, request)
            }
        };
        self.open_login_dialog(dialog, Asking::Prompt(Box::new(prompt)), surface);
    }

    /// The changed host key's dialog: the window can't connect until the
    /// user trusts the new key here.
    fn ask_about_changed_key(&mut self, changed: Box<ChangedHostKey>, surface: &mut dyn Surface) {
        if matches!(self.asking, Some(Asking::ChangedKey(_))) {
            return;
        }
        let dialog = changed_host_key_dialog(&self.host.name, &changed);
        self.open_login_dialog(dialog, Asking::ChangedKey(changed), surface);
    }

    /// Opens a dialog of the login's over whatever else was open (the
    /// login comes first).
    fn open_login_dialog(&mut self, dialog: Dialog, asking: Asking, surface: &mut dyn Surface) {
        if let Some(Asking::Prompt(previous)) = self.asking.take() {
            self.answer(*previous, false);
        }
        self.renaming = None;
        self.menu = None;
        self.palette = None;
        self.view.ui_mut().close_overlay();
        self.view.ui_mut().open_dialog(dialog);
        self.asking = Some(asking);
        surface.request_redraw();
    }

    fn trust_changed_key(&mut self, changed: ChangedHostKey) {
        let connector = self.core.connector.clone();
        let host = self.host.clone();
        let inbox = self.inbox.clone();
        self.core.runtime.spawn(async move {
            let result =
                tokio::task::spawn_blocking(move || connector.trust_changed_key(&host, &changed))
                    .await
                    .unwrap_or_else(|error| Err(error.to_string()));
            inbox.post(Message::Trusted(result));
        });
    }

    /// Closes the login's dialog if its question can't be answered any
    /// more (the login gave up meanwhile), and drops such waiting ones.
    fn drop_unanswerable(&mut self, surface: &mut dyn Surface) {
        self.waiting.retain(|prompt| !prompt_abandoned(prompt));
        if let Some(Asking::Prompt(prompt)) = &self.asking
            && prompt_abandoned(prompt)
        {
            self.asking = None;
            self.view.ui_mut().close_overlay();
            if let Some(next) = self.waiting.pop_front() {
                self.show_prompt(next, surface);
            }
            surface.request_redraw();
        }
    }

    /// The window lost its link and isn't trying by itself.
    fn not_connected(&mut self) {
        if !matches!(self.link, Link::Connected(_)) {
            self.link = Link::Failed;
        }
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

/// What the title bar says after the Host's name; nothing while connected.
fn status(state: &ConnectionState) -> Option<&'static str> {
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
