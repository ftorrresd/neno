//! Opening a Recipe (ADR 0017): its Tabs grouped by Host, each Tab's
//! Session found or created on its Host, and attached.
//!
//! ```text
//! config::Recipe ──► RecipePlan::new ──► HostTabs per Host, the Tab to focus
//!                                          │
//!   (the GUI: approval, then a window and a Connection per Host)
//!                                          ▼
//! RecipeOpening::start([HostPart{tabs, connection, options}, ..])
//!   one task per Host: wait until connected ─► per Tab, in Recipe order:
//!     Connection::open_recipe_session ─► attach ─► OpenedTab
//!   ──► HostOpened per Host, as each finishes (cancel(host) drops one)
//! ```
//!
//! - **Reuse.** A Tab's Session is the one whose metadata records the
//!   Recipe's and Tab's names ([`SessionSummary::recipe`]), never matched by
//!   Session name, so a renamed Session is still reused, and two computers
//!   with the same Recipe reuse each other's Sessions. A reused Session is
//!   attached ([`Opened::Reused`]), which Recovers it if it is Interrupted
//!   ([`Opened::Recovered`]); nothing runs in it. Only a Session created
//!   now ([`Opened::Created`]) gets the Tab's commands, and only when
//!   [`OpenOptions::run_commands`] says they may run (approval is the
//!   GUI's).
//! - **No duplicates.** The Host looks for the Tab's Session and creates it
//!   under a lock for that Recipe and Tab (`neno-server`'s
//!   `OpenRecipeSession`), so two Clients opening the Recipe at once get
//!   one Session per Tab. If an earlier race left several, the most
//!   recently attached is used ([`recipe_session`] is the same rule, for a
//!   listing) and the others are left alone.
//! - **Hosts apart.** Each Host's part waits until its [`Connection`] is
//!   connected (through reconnects, failures the user may retry, and
//!   login prompts), without holding up the other Hosts, and ends if the
//!   Connection is disconnected or the part is cancelled
//!   ([`RecipeOpening::cancel`], for a window closed first). A link that
//!   drops midway is waited out, and the Tab is opened again: opening is
//!   idempotent.
//! - **Order and focus.** [`HostOpened::tabs`] is in Recipe order: the GUI
//!   adds new Tabs after those already open, and focuses
//!   [`RecipePlan::focus`] at the end (the marked Tab, else the first).
//!   A Session listed in [`OpenOptions::open_sessions`] (its Tab is open in
//!   the window already) isn't attached again: focus that Tab.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::Arc;

use sha2::{Digest, Sha256};
use tokio::sync::mpsc;
use tokio::task::AbortHandle;

use crate::bridge::{
    ActivityHandler, AttachOptions, AttachedSession, BridgeError, NewSession, RecipeLink,
    SessionState, SessionSummary,
};
use crate::config::{Config, Host, Recipe, RecipeTab};
use crate::connection::{Connection, ConnectionState};
use crate::releases::ReleaseError;
use crate::ssh::{AuthMethod, SshConfig};

/// A Recipe's Tabs grouped by Host, and the Tab to focus once it is open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecipePlan {
    /// The Recipe's name.
    pub recipe: String,
    /// Each Host the Recipe uses, in the order its first Tab comes, with
    /// its Tabs in Recipe order.
    pub hosts: Vec<HostTabs>,
    /// The Tab to focus at the end: the one marked `focus`, else the first.
    pub focus: TabRef,
}

/// One Host's part of a Recipe.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostTabs {
    /// The Host's name, as the Recipe gives it.
    pub host: String,
    /// Its Tabs, in Recipe order.
    pub tabs: Vec<RecipeTab>,
}

/// A Tab of a Recipe, by Host and name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabRef {
    /// The Tab's Host.
    pub host: String,
    /// The Tab's name.
    pub tab: String,
}

impl RecipePlan {
    /// Groups `recipe`'s Tabs by Host.
    pub fn new(recipe: &Recipe) -> RecipePlan {
        let mut hosts: Vec<HostTabs> = Vec::new();
        for tab in &recipe.tabs {
            match hosts.iter_mut().find(|part| part.host == tab.host) {
                Some(part) => part.tabs.push(tab.clone()),
                None => hosts.push(HostTabs {
                    host: tab.host.clone(),
                    tabs: vec![tab.clone()],
                }),
            }
        }
        let focus = recipe
            .tabs
            .iter()
            .find(|tab| tab.focus)
            .or(recipe.tabs.first())
            .map(|tab| TabRef {
                host: tab.host.clone(),
                tab: tab.name.clone(),
            })
            .unwrap_or(TabRef {
                host: String::new(),
                tab: String::new(),
            });
        RecipePlan {
            recipe: recipe.name.clone(),
            hosts,
            focus,
        }
    }

    /// The part of the Recipe on `host`, if it uses that Host.
    pub fn host(&self, host: &str) -> Option<&HostTabs> {
        self.hosts.iter().find(|part| part.host == host)
    }
}

/// Where each Host that a Recipe can name connects, as far as the config
/// file and ssh_config tell: the address, port, user, host key alias and
/// key files that decide which machine and account its commands run on
/// (ADR 0017). An approval covers them, so that editing `[hosts.<name>]`
/// or the ssh_config alias behind it asks again.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RecipeHosts(BTreeMap<String, String>);

impl RecipeHosts {
    /// Every Host the Recipes of `config` name, resolved through `ssh`
    /// (`None`: no ssh_config; only the config file's settings count).
    pub fn from_config(config: &Config, ssh: Option<&SshConfig>) -> RecipeHosts {
        let mut hosts = BTreeMap::new();
        for tab in config.recipes.iter().flat_map(|recipe| &recipe.tabs) {
            if hosts.contains_key(&tab.host) {
                continue;
            }
            let host = config
                .host(&tab.host)
                .cloned()
                .unwrap_or_else(|| Host::alias(&tab.host));
            hosts.insert(tab.host.clone(), describe(&host, ssh));
        }
        RecipeHosts(hosts)
    }

    /// Where `host` connects, in a form only meant for hashing; empty if
    /// it isn't known.
    pub fn connection(&self, host: &str) -> &str {
        self.0.get(host).map_or("", String::as_str)
    }
}

/// What decides where `host` connects, one `key=value` line each.
fn describe(host: &Host, ssh: Option<&SshConfig>) -> String {
    let mut text = format!(
        "address={:?}\nuser={:?}\nport={:?}\nidentity-file={:?}\n",
        host.address, host.user, host.port, host.identity_file
    );
    let Some(ssh) = ssh else {
        return text;
    };
    match host.resolve(ssh) {
        Ok(resolved) => {
            let target = resolved.target;
            text.push_str(&format!(
                "resolved-host={:?}\nresolved-port={}\nresolved-user={:?}\nhost-key-alias={:?}\n",
                target.host, target.port, target.user, target.host_key_alias
            ));
            for method in &target.auth {
                let files: Vec<&PathBuf> = match method {
                    AuthMethod::KeyFile(file) => vec![file],
                    AuthMethod::AgentKeys { key_files, .. } => key_files.iter().collect(),
                    AuthMethod::Certificate { certificate, key } => vec![certificate, key],
                    _ => Vec::new(),
                };
                for file in files {
                    text.push_str(&format!("key-file={file:?}\n"));
                }
            }
        }
        Err(error) => text.push_str(&format!("unresolved={error}\n")),
    }
    text
}

/// The hash an approval of `recipe`'s commands is kept under (ADR 0017):
/// SHA-256, in hex, of every Tab's Host, where that Host connects
/// (`hosts`), its starting directory and commands, in Recipe order. Tab
/// names and focus don't count: they run nothing.
pub fn approval_hash(recipe: &Recipe, hosts: &RecipeHosts) -> String {
    let mut hasher = Sha256::new();
    // Every string length-prefixed, so that no two contents read alike.
    let mut put = |bytes: &[u8]| {
        hasher.update((bytes.len() as u64).to_be_bytes());
        hasher.update(bytes);
    };
    put(b"neno recipe approval 2");
    for tab in &recipe.tabs {
        put(b"tab");
        put(tab.host.as_bytes());
        put(hosts.connection(&tab.host).as_bytes());
        match &tab.directory {
            Some(directory) => {
                put(b"directory");
                put(directory.as_bytes());
            }
            None => put(b"home"),
        }
        put(&(tab.commands.len() as u64).to_be_bytes());
        for command in &tab.commands {
            put(command.as_bytes());
        }
    }
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Whether opening `tabs` would run commands: one of them has some. Only
/// the Tabs whose Session is created now count; a reused Session runs
/// nothing.
pub fn runs_commands<'a>(mut tabs: impl Iterator<Item = &'a RecipeTab>) -> bool {
    tabs.any(|tab| !tab.commands.is_empty())
}

/// The Session a Recipe's Tab opened before, among `sessions` (a Host's
/// listing): the one recording that Recipe and Tab, the most recently
/// attached if there are several. The Host applies the same rule when the
/// Recipe opens; this tells beforehand whether a Tab would be created
/// (and so whether its commands would run).
pub fn recipe_session<'a>(
    sessions: &'a [SessionSummary],
    recipe: &str,
    tab: &str,
) -> Option<&'a SessionSummary> {
    sessions
        .iter()
        .filter(|session| {
            session
                .recipe
                .as_ref()
                .is_some_and(|link| link.recipe == recipe && link.tab == tab)
        })
        .max_by_key(|session| {
            (
                session.attached_at.unwrap_or(session.created_at),
                session.created_at,
            )
        })
}

/// How to open a Host's part of a Recipe.
#[derive(Clone, Debug, Default)]
pub struct OpenOptions {
    /// Whether the commands of the Tabs whose Sessions are created now may
    /// run: the user approved them. `false` creates the Sessions without
    /// commands ("Open without running").
    pub run_commands: bool,
    /// How each Session is attached; its size is also a new Session's
    /// size (80 × 24 when 0 × 0).
    pub attach: AttachOptions,
    /// The Sessions whose Tabs are open in the Host's window already:
    /// they are not attached again.
    pub open_sessions: Vec<String>,
}

/// How a Tab's Session came to be open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Opened {
    /// Created now, with the Tab's commands if they may run.
    Created,
    /// It was there, running; nothing runs in it.
    Reused,
    /// It was there, Interrupted, and attaching Recovered it; nothing runs
    /// in it.
    Recovered,
}

/// A Tab whose Session is open.
pub struct OpenedTab {
    /// The Tab's name.
    pub tab: String,
    /// Its Session, as the Host gave it before attaching.
    pub session: SessionSummary,
    /// How.
    pub opened: Opened,
    /// The attached Session for a new Tab, or `None` when its Tab is open
    /// in the window already ([`OpenOptions::open_sessions`]): focus that.
    pub attached: Option<AttachedSession>,
}

impl std::fmt::Debug for OpenedTab {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OpenedTab")
            .field("tab", &self.tab)
            .field("session", &self.session.session_id)
            .field("opened", &self.opened)
            .field("attached", &self.attached.is_some())
            .finish()
    }
}

/// Why a Host's part of a Recipe stopped.
#[derive(Debug, thiserror::Error)]
pub enum RecipeError {
    /// The Host's Connection was disconnected (its window closed) before
    /// the part was done.
    #[error("the Host was disconnected")]
    Disconnected,
    /// A Tab's Session couldn't be found, created or attached.
    #[error("the Tab {tab}: {error}")]
    Tab {
        /// The Tab.
        tab: String,
        /// What went wrong.
        error: Box<ReleaseError>,
    },
}

/// What came of a Host's part of a Recipe.
#[derive(Debug)]
pub struct HostOpened {
    /// The Host.
    pub host: String,
    /// The Tabs that opened, in Recipe order: all of them unless `error`.
    pub tabs: Vec<OpenedTab>,
    /// Why the rest didn't open.
    pub error: Option<RecipeError>,
}

/// How often a Tab is tried again after its link dropped midway.
const ATTEMPTS: u32 = 5;

/// Opens a Host's part of `recipe`: waits until `connection` is up, then
/// finds or creates each Tab's Session and attaches it, in order. Stops at
/// the first Tab that fails, or when the Connection is disconnected. Drop
/// the future to cancel it.
pub async fn open_host_tabs(
    connection: &Connection,
    recipe: &str,
    part: &HostTabs,
    options: &OpenOptions,
) -> HostOpened {
    let mut opened = HostOpened {
        host: part.host.clone(),
        tabs: Vec::new(),
        error: None,
    };
    for tab in &part.tabs {
        match open_tab(connection, recipe, tab, options).await {
            Ok(tab) => opened.tabs.push(tab),
            Err(error) => {
                opened.error = Some(error);
                break;
            }
        }
    }
    opened
}

async fn open_tab(
    connection: &Connection,
    recipe: &str,
    tab: &RecipeTab,
    options: &OpenOptions,
) -> Result<OpenedTab, RecipeError> {
    let (cols, rows) = match (options.attach.cols, options.attach.rows) {
        (0, _) | (_, 0) => (80, 24),
        size => size,
    };
    let new = NewSession {
        cols,
        rows,
        name: Some(tab.name.clone()),
        directory: tab.directory.as_ref().map(PathBuf::from),
        commands: if options.run_commands {
            tab.commands.clone()
        } else {
            Vec::new()
        },
        recipe: Some(RecipeLink {
            recipe: recipe.to_owned(),
            tab: tab.name.clone(),
        }),
    };
    let mut attempt = 0;
    loop {
        attempt += 1;
        wait_until_connected(connection).await?;
        let error = match try_open_tab(connection, tab, &new, options).await {
            Ok(opened) => return Ok(opened),
            Err(error) => error,
        };
        if attempt >= ATTEMPTS || !worth_retrying(connection, &error) {
            return Err(RecipeError::Tab {
                tab: tab.name.clone(),
                error: Box::new(error),
            });
        }
    }
}

async fn try_open_tab(
    connection: &Connection,
    tab: &RecipeTab,
    new: &NewSession,
    options: &OpenOptions,
) -> Result<OpenedTab, ReleaseError> {
    let found = connection.open_recipe_session(new).await?;
    let session = found.session;
    let opened = if found.created {
        Opened::Created
    } else if session.state == SessionState::Interrupted {
        Opened::Recovered
    } else {
        Opened::Reused
    };
    let attached = if options.open_sessions.contains(&session.session_id) {
        None
    } else {
        Some(
            connection
                .attach(&session.session_id, options.attach.clone())
                .await?,
        )
    };
    Ok(OpenedTab {
        tab: tab.name.clone(),
        session,
        opened,
        attached,
    })
}

/// Whether a Tab that failed with `error` should be tried again: the link
/// dropped (the Connection then reconnects), or its Session Ended between
/// finding and attaching it (the next try creates one).
fn worth_retrying(connection: &Connection, error: &ReleaseError) -> bool {
    if connection.state() != ConnectionState::Connected {
        return true;
    }
    match error {
        ReleaseError::NoSuchSession { .. } => true,
        ReleaseError::Bridge(error) => match error {
            BridgeError::Closed { .. }
            | BridgeError::NotConnected { .. }
            | BridgeError::Timeout { .. }
            | BridgeError::Launch(_) => true,
            BridgeError::Refused(refusal) => refusal.code() == neno_proto::ErrorCode::NoSuchSession,
            _ => false,
        },
        _ => false,
    }
}

/// Waits until `connection` is connected, through reconnecting and the
/// states only the user can get out of (a failure to retry, a login to
/// answer). `Err` once it is disconnected.
async fn wait_until_connected(connection: &Connection) -> Result<(), RecipeError> {
    let mut states = connection.states();
    let state = states
        .wait_for(|state| {
            matches!(
                state,
                ConnectionState::Connected | ConnectionState::Disconnected
            )
        })
        .await
        .map(|state| state.clone())
        .unwrap_or(ConnectionState::Disconnected);
    match state {
        ConnectionState::Connected => Ok(()),
        _ => Err(RecipeError::Disconnected),
    }
}

/// A Host's part of a Recipe to open, with the Host's Connection.
pub struct HostPart {
    /// The Host and its Tabs (from [`RecipePlan::hosts`]).
    pub tabs: HostTabs,
    /// The Host's Connection (its window's).
    pub connection: Connection,
    /// How to open them.
    pub options: OpenOptions,
}

/// A Recipe being opened on its Hosts, each Host's part in a task of its
/// own (see the [module docs](self)). Dropping it cancels the parts that
/// haven't finished.
pub struct RecipeOpening {
    parts: HashMap<String, AbortHandle>,
    results: mpsc::UnboundedReceiver<HostOpened>,
}

impl RecipeOpening {
    /// Starts opening `recipe` on each Host of `parts`. `on_result` is
    /// called from a background task whenever a Host's part finishes: a GUI
    /// wakes its event loop there and takes it with
    /// [`RecipeOpening::try_next`]. Needs a tokio runtime.
    pub fn start(
        recipe: &str,
        parts: Vec<HostPart>,
        on_result: Option<ActivityHandler>,
    ) -> RecipeOpening {
        let (sender, results) = mpsc::unbounded_channel();
        let recipe: Arc<str> = recipe.into();
        let handles = parts
            .into_iter()
            .map(|part| {
                let host = part.tabs.host.clone();
                let sender = sender.clone();
                let recipe = recipe.clone();
                let on_result = on_result.clone();
                let task = tokio::spawn(async move {
                    let opened =
                        open_host_tabs(&part.connection, &recipe, &part.tabs, &part.options).await;
                    let _ = sender.send(opened);
                    if let Some(on_result) = on_result {
                        on_result();
                    }
                });
                (host, task.abort_handle())
            })
            .collect();
        RecipeOpening {
            parts: handles,
            results,
        }
    }

    /// Drops `host`'s part if it hasn't finished (its window closed):
    /// nothing more is opened there, and no [`HostOpened`] comes for it.
    /// Returns whether it was still going.
    pub fn cancel(&mut self, host: &str) -> bool {
        match self.parts.remove(host) {
            Some(task) => {
                let going = !task.is_finished();
                task.abort();
                going
            }
            None => false,
        }
    }

    /// The Hosts whose parts haven't finished, such as those still waiting
    /// for their Host to connect.
    pub fn waiting(&self) -> Vec<String> {
        let mut hosts: Vec<String> = self
            .parts
            .iter()
            .filter(|(_, task)| !task.is_finished())
            .map(|(host, _)| host.clone())
            .collect();
        hosts.sort();
        hosts
    }

    /// The next Host's part to finish; `None` once every part finished or
    /// was cancelled.
    pub async fn next(&mut self) -> Option<HostOpened> {
        self.results.recv().await
    }

    /// A Host's part that finished, if one did since the last call.
    pub fn try_next(&mut self) -> Option<HostOpened> {
        self.results.try_recv().ok()
    }
}

impl Drop for RecipeOpening {
    fn drop(&mut self) {
        for task in self.parts.values() {
            task.abort();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tab(name: &str, host: &str, focus: bool) -> RecipeTab {
        RecipeTab {
            name: name.to_owned(),
            host: host.to_owned(),
            directory: None,
            commands: Vec::new(),
            focus,
        }
    }

    fn recipe(tabs: Vec<RecipeTab>) -> Recipe {
        Recipe {
            name: "api".to_owned(),
            tabs,
        }
    }

    fn names(part: &HostTabs) -> Vec<&str> {
        part.tabs.iter().map(|tab| tab.name.as_str()).collect()
    }

    #[test]
    fn groups_tabs_by_host_in_recipe_order() {
        let plan = RecipePlan::new(&recipe(vec![
            tab("dev", "web", false),
            tab("db", "data", false),
            tab("logs", "web", false),
            tab("shell", "data", false),
        ]));
        assert_eq!(plan.recipe, "api");
        let hosts: Vec<&str> = plan.hosts.iter().map(|part| part.host.as_str()).collect();
        assert_eq!(hosts, ["web", "data"]);
        assert_eq!(names(plan.host("web").unwrap()), ["dev", "logs"]);
        assert_eq!(names(plan.host("data").unwrap()), ["db", "shell"]);
        assert!(plan.host("elsewhere").is_none());
    }

    #[test]
    fn focuses_the_marked_tab() {
        let plan = RecipePlan::new(&recipe(vec![
            tab("dev", "web", false),
            tab("db", "data", true),
        ]));
        assert_eq!(
            plan.focus,
            TabRef {
                host: "data".to_owned(),
                tab: "db".to_owned()
            }
        );
    }

    #[test]
    fn focuses_the_first_tab_when_none_is_marked() {
        let plan = RecipePlan::new(&recipe(vec![
            tab("dev", "web", false),
            tab("db", "data", false),
        ]));
        assert_eq!(
            plan.focus,
            TabRef {
                host: "web".to_owned(),
                tab: "dev".to_owned()
            }
        );
    }

    fn summary(
        id: &str,
        link: Option<(&str, &str)>,
        created: u64,
        attached: Option<u64>,
    ) -> SessionSummary {
        SessionSummary {
            session_id: id.to_owned(),
            name: Some("renamed".to_owned()),
            state: SessionState::Running,
            release_id: "0.0.1".to_owned(),
            cwd: None,
            attachers: None,
            created_at: created,
            interruption: None,
            recipe: link.map(|(recipe, tab)| RecipeLink {
                recipe: recipe.to_owned(),
                tab: tab.to_owned(),
            }),
            alerts: Vec::new(),
            attached_at: attached,
            at_prompt: true,
        }
    }

    #[test]
    fn finds_a_tabs_session_by_its_recipe_link_not_its_name() {
        let sessions = [
            summary("a", None, 1, None),
            summary("b", Some(("api", "logs")), 2, None),
            summary("c", Some(("web", "dev")), 3, None),
            summary("d", Some(("api", "dev")), 4, None),
        ];
        assert_eq!(
            recipe_session(&sessions, "api", "dev").unwrap().session_id,
            "d"
        );
        assert!(recipe_session(&sessions, "api", "renamed").is_none());
        assert!(recipe_session(&sessions, "api", "db").is_none());
    }

    #[test]
    fn of_several_takes_the_most_recently_attached() {
        let sessions = [
            summary("old-attached-late", Some(("api", "dev")), 10, Some(500)),
            summary("new-attached-early", Some(("api", "dev")), 20, Some(100)),
            summary("never-attached", Some(("api", "dev")), 30, None),
        ];
        assert_eq!(
            recipe_session(&sessions, "api", "dev").unwrap().session_id,
            "old-attached-late"
        );
    }

    fn commands_tab(host: &str, directory: Option<&str>, commands: &[&str]) -> RecipeTab {
        RecipeTab {
            directory: directory.map(str::to_owned),
            commands: commands.iter().map(|c| (*c).to_owned()).collect(),
            ..tab("dev", host, false)
        }
    }

    #[test]
    fn the_approval_hash_covers_every_tabs_host_directory_and_commands() {
        let base = recipe(vec![
            commands_tab("web", Some("~/src"), &["make", "make run"]),
            commands_tab("lab", None, &[]),
        ]);
        let hosts = RecipeHosts::default();
        let hash = approval_hash(&base, &hosts);
        assert_eq!(hash.len(), 64);
        assert!(hash.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_eq!(
            approval_hash(&base.clone(), &hosts),
            hash,
            "the same content"
        );

        let mut changes = Vec::new();
        let mut changed = base.clone();
        changed.tabs[0].commands[1] = "make run!".into();
        changes.push(changed);
        let mut changed = base.clone();
        changed.tabs[0].commands.push("ls".into());
        changes.push(changed);
        let mut changed = base.clone();
        changed.tabs[0].host = "web2".into();
        changes.push(changed);
        let mut changed = base.clone();
        changed.tabs[0].directory = Some("~/src2".into());
        changes.push(changed);
        let mut changed = base.clone();
        changed.tabs[1].directory = Some(String::new());
        changes.push(changed);
        let mut changed = base.clone();
        // Commands moved from one Tab to the next.
        changed.tabs[0].commands = vec!["make".into()];
        changed.tabs[1].commands = vec!["make run".into()];
        changes.push(changed);
        let mut changed = base.clone();
        // Joined differently.
        changed.tabs[0].commands = vec!["makemake run".into()];
        changes.push(changed);
        for changed in &changes {
            assert_ne!(approval_hash(changed, &hosts), hash, "{changed:?}");
        }

        // What runs nowhere else: names and focus.
        let mut same = base.clone();
        same.tabs[0].name = "build".into();
        same.tabs[1].focus = true;
        assert_eq!(approval_hash(&same, &hosts), hash);
    }

    /// The config file with `[hosts.web]` set to `settings`, and a Recipe
    /// that runs `make` on web.
    fn config_with_web(settings: &str) -> Config {
        let text = format!(
            "[hosts.web]\n{settings}\n[recipes.build]\n[[recipes.build.tabs]]\nname = \"dev\"\n\
             host = \"web\"\ncommands = [\"make\"]\n"
        );
        let context = crate::config::CheckContext::default();
        crate::config::Config::parse(&text, &context)
            .expect("a good config")
            .config
    }

    #[test]
    fn the_approval_hash_covers_where_each_host_connects() {
        let hash = |settings: &str| {
            let config = config_with_web(settings);
            let hosts = RecipeHosts::from_config(&config, None);
            approval_hash(config.recipe("build").unwrap(), &hosts)
        };
        let base = hash("address = \"10.0.0.1\"\nuser = \"deploy\"");
        assert_eq!(hash("address = \"10.0.0.1\"\nuser = \"deploy\""), base);
        for changed in [
            "address = \"10.0.0.2\"\nuser = \"deploy\"",
            "address = \"10.0.0.1\"\nuser = \"root\"",
            "address = \"10.0.0.1\"\nuser = \"deploy\"\nport = 2222",
            "address = \"10.0.0.1\"\nuser = \"deploy\"\nidentity-file = \"~/.ssh/other\"",
        ] {
            assert_ne!(hash(changed), base, "{changed}");
        }
    }

    #[test]
    fn the_approval_hash_covers_the_ssh_config_alias_behind_a_host() {
        let home = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(home.path().join(".ssh")).unwrap();
        let ssh = SshConfig {
            path: home.path().join(".ssh/config"),
            local: crate::ssh::LocalAccount {
                user: "alice".to_owned(),
                home: home.path().to_owned(),
                uid: 1000,
                host_name: "desk".to_owned(),
            },
            neno_known_hosts: home.path().join("known_hosts"),
        };
        let config = config_with_web("address = \"web-alias\"");
        let recipe = config.recipe("build").unwrap();
        let hash = |ssh_config: &str| {
            std::fs::write(home.path().join(".ssh/config"), ssh_config).unwrap();
            approval_hash(recipe, &RecipeHosts::from_config(&config, Some(&ssh)))
        };
        let base = hash("Host web-alias\n  HostName 10.0.0.1\n");
        assert_eq!(hash("Host web-alias\n  HostName 10.0.0.1\n"), base);
        assert_ne!(hash("Host web-alias\n  HostName 10.0.0.9\n"), base);
        assert_ne!(
            hash("Host web-alias\n  HostName 10.0.0.1\n  User root\n"),
            base
        );
    }

    #[test]
    fn commands_need_approval_only_in_tabs_that_create_a_session() {
        let base = recipe(vec![
            commands_tab("web", None, &["make"]),
            commands_tab("web", None, &[]),
        ]);
        assert!(runs_commands(base.tabs.iter()));
        assert!(!runs_commands(base.tabs[1..].iter()));
    }
}
