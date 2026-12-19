//! The SSH layer's questions, asked in a window's dialogs.
//!
//! A Connection's [`WindowPrompter`] is the [`Prompter`] it logs in with.
//! Each question goes to the Connection's inbox as a [`Prompt`] holding the
//! way back; the app hands it to a Window, which shows it as a dialog and
//! sends the user's answer, which the login task awaits. A Window that
//! closes drops its Prompts, which declines them. Answers are [`Secret`]s: wiped from
//! memory once used, never written anywhere.

use std::sync::Arc;

use neno_client_core::Secret;
use neno_client_core::ssh::{
    BoxFuture, HostKeyDecision, KeyboardInteractiveRequest, NewHostKey, PassphraseRequest,
    PasswordRequest, Prompter,
};
use tokio::sync::oneshot;

use super::core::{ConnectionEvent, Inbox};

/// A question from the SSH layer, and where its answer goes.
pub(crate) enum Prompt {
    /// A host key no known_hosts file lists.
    HostKey {
        key: NewHostKey,
        answer: oneshot::Sender<HostKeyDecision>,
    },
    /// An encrypted key file's passphrase.
    Passphrase {
        request: PassphraseRequest,
        answer: oneshot::Sender<Option<Secret>>,
    },
    /// The account's password.
    Password {
        request: PasswordRequest,
        answer: oneshot::Sender<Option<Secret>>,
    },
    /// One round of keyboard-interactive prompts.
    KeyboardInteractive {
        request: KeyboardInteractiveRequest,
        answer: oneshot::Sender<Option<Vec<Secret>>>,
    },
}

/// Asks a window's dialogs.
pub(crate) struct WindowPrompter {
    inbox: Arc<Inbox<ConnectionEvent>>,
}

impl WindowPrompter {
    pub fn new(inbox: Arc<Inbox<ConnectionEvent>>) -> WindowPrompter {
        WindowPrompter { inbox }
    }

    /// Posts a question and waits for its answer; a window that went away
    /// (or dropped the question) answers `declined`.
    fn ask<'a, T: Send + 'a>(
        &'a self,
        prompt: impl FnOnce(oneshot::Sender<T>) -> Prompt,
        declined: T,
    ) -> BoxFuture<'a, T> {
        let (answer, answered) = oneshot::channel();
        self.inbox.post(ConnectionEvent::Prompt(prompt(answer)));
        Box::pin(async move { answered.await.unwrap_or(declined) })
    }
}

impl Prompter for WindowPrompter {
    fn confirm_new_host_key<'a>(&'a self, key: &'a NewHostKey) -> BoxFuture<'a, HostKeyDecision> {
        let key = key.clone();
        self.ask(
            move |answer| Prompt::HostKey { key, answer },
            HostKeyDecision::Refuse,
        )
    }

    fn key_passphrase<'a>(
        &'a self,
        request: &'a PassphraseRequest,
    ) -> BoxFuture<'a, Option<Secret>> {
        let request = request.clone();
        self.ask(move |answer| Prompt::Passphrase { request, answer }, None)
    }

    fn password<'a>(&'a self, request: &'a PasswordRequest) -> BoxFuture<'a, Option<Secret>> {
        let request = request.clone();
        self.ask(move |answer| Prompt::Password { request, answer }, None)
    }

    fn keyboard_interactive<'a>(
        &'a self,
        request: &'a KeyboardInteractiveRequest,
    ) -> BoxFuture<'a, Option<Vec<Secret>>> {
        let request = request.clone();
        self.ask(
            move |answer| Prompt::KeyboardInteractive { request, answer },
            None,
        )
    }
}
