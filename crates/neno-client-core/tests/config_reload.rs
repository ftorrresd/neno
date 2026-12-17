//! Reloading the config file when it is saved: a bad edit keeps the last
//! good configuration in effect and reports the error.

use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;

use neno_client_core::config::{ConfigError, ConfigWatcher, Host, LiveConfig, Reload};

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
