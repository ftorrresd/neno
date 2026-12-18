//! Reloading the config file when it is saved: a bad edit keeps the last
//! good configuration in effect and reports the error.

use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;

use neno_client_core::config::{ConfigError, ConfigWatcher, Host, LiveConfig, Reload};
use neno_client_core::ssh::{LocalAccount, SshConfig};

struct Dir {
    dir: tempfile::TempDir,
}

impl Dir {
    fn new() -> Dir {
        Dir {
            dir: tempfile::tempdir().unwrap(),
        }
    }

    fn config_path(&self) -> PathBuf {
        self.dir.path().join("neno/config.toml")
    }

    fn write(&self, text: &str) {
        std::fs::create_dir_all(self.dir.path().join("neno")).unwrap();
        std::fs::write(self.config_path(), text).unwrap();
    }
}

fn host_names(live: &LiveConfig) -> Vec<String> {
    live.config()
        .hosts
        .iter()
        .map(|host| host.name.clone())
        .collect()
}

#[test]
fn a_bad_edit_keeps_the_last_good_config_and_reports_the_error() {
    let dir = Dir::new();
    dir.write("[hosts.dev]\n");
    let mut live = LiveConfig::load(dir.config_path());
    assert_eq!(host_names(&live), ["dev"]);
    assert!(live.problem().is_none());

    dir.write("[hosts.dev]\n[hosts.web]\nport = \"22\"\n");
    assert_eq!(live.reload(), Reload::Rejected);
    assert_eq!(host_names(&live), ["dev"], "the last good config stays");
    let Some(ConfigError::Invalid { path, invalid }) = live.problem() else {
        panic!("expected an invalid file, got {:?}", live.problem());
    };
    assert_eq!(path, &dir.config_path());
    assert_eq!(invalid.diagnostics[0].location.unwrap().line, 3);
    let shown = live.problem().unwrap().to_string();
    assert!(
        shown.contains("config.toml") && shown.contains("line 3: hosts.web.port"),
        "{shown}"
    );

    dir.write("[hosts.dev]\n[hosts.web]\nport = 22\n");
    assert_eq!(live.reload(), Reload::Applied);
    assert_eq!(host_names(&live), ["dev", "web"]);
    assert_eq!(live.config().host("web").unwrap().port, Some(22));
    assert!(live.problem().is_none());
}

#[test]
fn reloading_an_unchanged_file_changes_nothing() {
    let dir = Dir::new();
    dir.write("[hosts.dev]\n");
    let mut live = LiveConfig::load(dir.config_path());
    let before = live.config().clone();

    assert_eq!(live.reload(), Reload::Unchanged);
    assert!(std::sync::Arc::ptr_eq(&before, live.config()));

    dir.write("[hosts.dev\n");
    assert_eq!(live.reload(), Reload::Rejected);
    assert_eq!(live.reload(), Reload::Unchanged);
    assert!(live.problem().is_some(), "the error is still shown");
}

#[test]
fn an_invalid_file_at_startup_means_the_defaults_and_an_error() {
    let dir = Dir::new();
    dir.write("[hosts.web]\nusr = \"me\"\n");

    let live = LiveConfig::load(dir.config_path());

    assert!(live.config().hosts.is_empty());
    assert!(matches!(live.problem(), Some(ConfigError::Invalid { .. })));
}

#[test]
fn without_a_file_the_defaults_apply() {
    let dir = Dir::new();
    let mut live = LiveConfig::load(dir.config_path());
    assert!(live.config().hosts.is_empty());
    assert!(live.problem().is_none());

    dir.write("[hosts.dev]\n");
    assert_eq!(live.reload(), Reload::Applied);
    assert_eq!(live.config().hosts, [Host::alias("dev")]);

    std::fs::remove_file(dir.config_path()).unwrap();
    assert_eq!(live.reload(), Reload::Applied);
    assert!(live.config().hosts.is_empty());
}

#[test]
fn an_unreadable_file_is_reported() {
    let dir = Dir::new();
    dir.write("[hosts.dev]\n");
    let mut live = LiveConfig::load(dir.config_path());

    std::fs::remove_file(dir.config_path()).unwrap();
    std::fs::create_dir(dir.config_path()).unwrap();
    assert_eq!(live.reload(), Reload::Rejected);
    assert_eq!(host_names(&live), ["dev"]);
    assert!(matches!(live.problem(), Some(ConfigError::Read { .. })));
}

#[test]
fn saving_the_file_reloads_it() {
    let dir = Dir::new();
    dir.write("[hosts.dev]\n");
    let mut live = LiveConfig::load(dir.config_path());
    let (saved, saves) = mpsc::channel();
    let _watcher = ConfigWatcher::start(live.path(), move || {
        let _ = saved.send(());
    })
    .unwrap();

    // What the GUI does: reload whenever the watcher says so.
    let mut reload_after_save = |text: &str| {
        dir.write(text);
        loop {
            saves
                .recv_timeout(Duration::from_secs(5))
                .expect("the save is noticed");
            match live.reload() {
                Reload::Unchanged => continue,
                outcome => return outcome,
            }
        }
    };

    assert_eq!(
        reload_after_save("[hosts.dev]\n[hosts.web]\n"),
        Reload::Applied
    );
    assert_eq!(
        reload_after_save("[hosts.dev]\n[hosts.web\n"),
        Reload::Rejected
    );
    assert_eq!(reload_after_save("[hosts.web]\n"), Reload::Applied);
    assert_eq!(live.config().hosts, [Host::alias("web")]);
}

fn recipe_tabs(live: &LiveConfig, recipe: &str) -> Vec<(String, String, Vec<String>)> {
    live.config()
        .recipe(recipe)
        .map(|recipe| {
            recipe
                .tabs
                .iter()
                .map(|tab| (tab.name.clone(), tab.host.clone(), tab.commands.clone()))
                .collect()
        })
        .unwrap_or_default()
}

/// `~/.ssh/config` in its own home directory.
fn ssh_config(dir: &Dir, text: &str) -> SshConfig {
    let home = dir.dir.path().join("home");
    std::fs::create_dir_all(home.join(".ssh")).unwrap();
    std::fs::write(home.join(".ssh/config"), text).unwrap();
    SshConfig {
        path: home.join(".ssh/config"),
        local: LocalAccount {
            user: "alice".into(),
            home: home.clone(),
            uid: 1000,
            host_name: "desk".into(),
        },
        neno_known_hosts: dir.dir.path().join("neno/known_hosts"),
    }
}

#[test]
fn saved_recipe_changes_apply_and_bad_ones_keep_the_last_good_recipes() {
    let dir = Dir::new();
    let ssh = ssh_config(&dir, "Host dev\n");
    dir.write("[recipes.api]\nhost = \"dev\"\n[[recipes.api.tabs]]\nname = \"server\"\ncommands = [\"make run\"]\n");
    let mut live = LiveConfig::load_with_ssh_config(dir.config_path(), Some(ssh));
    assert!(live.problem().is_none(), "{:?}", live.problem());
    let server = (
        "server".to_owned(),
        "dev".to_owned(),
        vec!["make run".to_owned()],
    );
    assert_eq!(recipe_tabs(&live, "api"), std::slice::from_ref(&server));

    dir.write(
        "[recipes.api]\nhost = \"dev\"\n[[recipes.api.tabs]]\nname = \"server\"\ncommands = [\"make run\"]\n\
         [[recipes.api.tabs]]\nname = \"logs\"\ncommands = [\"tail -F api.log\"]\n",
    );
    assert_eq!(live.reload(), Reload::Applied);
    let logs = (
        "logs".to_owned(),
        "dev".to_owned(),
        vec!["tail -F api.log".to_owned()],
    );
    assert_eq!(recipe_tabs(&live, "api"), [server, logs]);

    dir.write("[recipes.api]\nhost = \"web\"\n[[recipes.api.tabs]]\nname = \"server\"\n");
    assert_eq!(live.reload(), Reload::Rejected);
    assert_eq!(
        recipe_tabs(&live, "api").len(),
        2,
        "the last good Recipes stay"
    );
    let shown = live.problem().unwrap().to_string();
    assert!(
        shown.contains("line 2: recipes.api.host: there is no Host `web`"),
        "{shown}"
    );
}

#[test]
fn a_reload_sees_an_alias_added_to_ssh_config() {
    let dir = Dir::new();
    let ssh = ssh_config(&dir, "Host dev\n");
    dir.write("[recipes.api]\nhost = \"web\"\n[[recipes.api.tabs]]\nname = \"server\"\n");
    let mut live = LiveConfig::load_with_ssh_config(dir.config_path(), Some(ssh));
    assert!(live.problem().is_some());
    assert_eq!(live.reload(), Reload::Unchanged);

    ssh_config(&dir, "Host dev\nHost web\n");

    assert_eq!(live.reload(), Reload::Applied);
    assert_eq!(recipe_tabs(&live, "api")[0].1, "web");
}

#[test]
fn a_bad_keys_table_keeps_the_last_good_key_bindings() {
    let shown_key = |live: &LiveConfig| {
        live.config()
            .key_bindings()
            .shown_key("palette.open")
            .map(|key| key.to_string())
    };
    let dir = Dir::new();
    dir.write("[keys]\n\"palette.open\" = \"Ctrl+P\"\n");
    let mut live = LiveConfig::load_with_ssh_config(dir.config_path(), None);
    assert_eq!(shown_key(&live).as_deref(), Some("Ctrl+P"));

    dir.write("[keys]\n\"palette.open\" = \"Ctrl+O\"\n\"tab.nwe\" = []\n");
    assert_eq!(live.reload(), Reload::Rejected);
    assert_eq!(shown_key(&live).as_deref(), Some("Ctrl+P"));
    let shown = live.problem().unwrap().to_string();
    assert!(shown.contains("line 3: keys.\"tab.nwe\""), "{shown}");

    dir.write("[keys]\n\"palette.open\" = \"Ctrl+O\"\n");
    assert_eq!(live.reload(), Reload::Applied);
    assert_eq!(shown_key(&live).as_deref(), Some("Ctrl+O"));
}

#[test]
fn a_config_file_too_large_to_be_one_is_refused_unread() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    // Sparse: 1 GiB that takes no room.
    std::fs::File::create(&path)
        .unwrap()
        .set_len(1 << 30)
        .unwrap();
    let live = neno_client_core::config::LiveConfig::load_with_ssh_config(&path, None);
    let problem = live.problem().expect("a problem").to_string();
    assert!(problem.contains("larger than"), "{problem}");
}

/// A Recipe deleted while `[keys]` still binds it, and a Theme whose file
/// is gone, are warnings: the rest of the file applies, the binding is
/// dropped and the default Theme draws.
#[test]
fn a_deleted_recipe_or_theme_is_a_warning_and_the_rest_applies() {
    let dir = Dir::new();
    let ssh = ssh_config(&dir, "Host dev\n");
    dir.write(
        "[recipes.api]\nhost = \"dev\"\n[[recipes.api.tabs]]\nname = \"server\"\n\
         [keys]\n\"recipe.open.api\" = \"Ctrl+Shift+1\"\n",
    );
    let mut live = LiveConfig::load_with_ssh_config(dir.config_path(), Some(ssh));
    assert!(live.problem().is_none(), "{:?}", live.problem());

    dir.write(
        "theme = \"Gone Theme\"\n[hosts.web]\n\
         [keys]\n\"recipe.open.api\" = \"Ctrl+Shift+1\"\n",
    );
    assert_eq!(live.reload(), Reload::Applied, "{:?}", live.problem());
    assert!(live.config().recipe("api").is_none(), "the Recipe is gone");
    assert!(host_names(&live).contains(&"web".to_owned()));
    assert_eq!(live.config().theme, None, "the default Theme draws");
    assert!(
        live.config()
            .key_bindings()
            .keys("recipe.open.api")
            .is_empty()
    );
    let warnings: Vec<(usize, String)> = live
        .warnings()
        .iter()
        .map(|w| (w.location.unwrap().line, w.message.clone()))
        .collect();
    assert_eq!(warnings.len(), 2, "{warnings:?}");
    assert_eq!(warnings[0].0, 1, "{warnings:?}");
    assert!(
        warnings[0].1.contains("no Theme named \"Gone Theme\""),
        "{warnings:?}"
    );
    assert_eq!(warnings[1].0, 4, "{warnings:?}");
    assert!(
        warnings[1].1.contains("no Recipe called api"),
        "{warnings:?}"
    );
}
