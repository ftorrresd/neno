//! Programmatic edits of the config file (the "Add host" form, the Theme
//! picker, key bindings) keep the user's comments and formatting.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use neno_client_core::config::{self, CheckContext, ConfigEdit, EditError, Host};

struct Dir {
    dir: tempfile::TempDir,
}

impl Dir {
    fn new() -> Dir {
        Dir {
            dir: tempfile::tempdir().unwrap(),
        }
    }

    fn path(&self) -> PathBuf {
        self.dir.path().join("neno/config.toml")
    }

    fn write(&self, text: &str) {
        std::fs::create_dir_all(self.path().parent().unwrap()).unwrap();
        std::fs::write(self.path(), text).unwrap();
    }

    fn read(&self) -> String {
        std::fs::read_to_string(self.path()).unwrap()
    }
}

fn mode(path: &Path) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o7777
}

const HAND_WRITTEN: &str = r#"# My neno config.
#   Hosts I use every day.

[hosts.web]   # production!
address   =   "web.example.com"   # the new box
user = 'deploy'

# Just the alias from ~/.ssh/config.
[hosts.dev]
"#;

#[test]
fn adding_a_host_keeps_everything_else_as_it_was() {
    let dir = Dir::new();
    dir.write(HAND_WRITTEN);

    let mut edit = ConfigEdit::open(dir.path()).unwrap();
    edit.set_host(&Host {
        name: "db".into(),
        address: Some("10.0.0.7".into()),
        user: None,
        port: Some(2222),
        identity_file: Some("~/.ssh/db_ed25519".into()),
        clipboard_write: true,
        theme: None,
    });
    edit.save().unwrap();

    assert_eq!(
        dir.read(),
        format!(
            "{HAND_WRITTEN}\n[hosts.db]\naddress = \"10.0.0.7\"\nport = 2222\nidentity-file = \"~/.ssh/db_ed25519\"\n"
        )
    );
    let config = config::load(&dir.path(), &CheckContext::default())
        .unwrap()
        .config;
    assert_eq!(config.host("db").unwrap().port, Some(2222));
}

#[test]
fn changing_a_host_keeps_its_comments_and_other_keys() {
    let dir = Dir::new();
    dir.write(HAND_WRITTEN);

    let mut edit = ConfigEdit::open(dir.path()).unwrap();
    edit.set_host(&Host {
        name: "web".into(),
        address: Some("web2.example.com".into()),
        user: None,
        port: Some(22),
        identity_file: None,
        clipboard_write: true,
        theme: None,
    });
    edit.save().unwrap();

    assert_eq!(
        dir.read(),
        HAND_WRITTEN
            .replace("\"web.example.com\"", "\"web2.example.com\"")
            .replace("user = 'deploy'\n", "port = 22\n")
    );
}

#[test]
fn a_host_that_may_not_write_the_clipboard_says_so_and_only_then() {
    let dir = Dir::new();
    dir.write(HAND_WRITTEN);

    let mut edit = ConfigEdit::open(dir.path()).unwrap();
    edit.set_host(&Host {
        clipboard_write: false,
        ..Host::alias("dev")
    });
    edit.save().unwrap();
    assert_eq!(
        dir.read(),
        format!("{HAND_WRITTEN}clipboard-write = false\n")
    );
    let config = config::load(&dir.path(), &CheckContext::default())
        .unwrap()
        .config;
    assert!(!config.host("dev").unwrap().clipboard_write);

    let mut edit = ConfigEdit::open(dir.path()).unwrap();
    edit.set_host(&Host::alias("dev"));
    edit.save().unwrap();
    assert_eq!(dir.read(), HAND_WRITTEN);
}

#[test]
fn setting_a_value_adds_an_entry_for_a_host_that_is_only_an_alias() {
    let dir = Dir::new();
    dir.write(HAND_WRITTEN);

    let mut edit = ConfigEdit::open(dir.path()).unwrap();
    edit.set(&["hosts", "staging", "port"], 2200);
    edit.set(&["hosts", "my.box", "user"], "root");
    edit.set(&["hosts", "my.box", "address"], "box.example.com");
    edit.save().unwrap();

    assert_eq!(
        dir.read(),
        format!(
            "{HAND_WRITTEN}\n[hosts.staging]\nport = 2200\n\n[hosts.\"my.box\"]\nuser = \"root\"\naddress = \"box.example.com\"\n"
        )
    );
}

#[test]
fn an_alias_only_host_gets_an_entry_holding_just_its_theme() {
    let dir = Dir::new();
    dir.write(HAND_WRITTEN);

    let mut edit = ConfigEdit::open(dir.path()).unwrap();
    edit.set(&["hosts", "prod", "theme"], "Dracula");
    edit.save().unwrap();

    assert_eq!(
        dir.read(),
        format!("{HAND_WRITTEN}\n[hosts.prod]\ntheme = \"Dracula\"\n")
    );
    let config = config::load(&dir.path(), &CheckContext::default())
        .unwrap()
        .config;
    assert_eq!(config.theme_name_for("prod"), "Dracula");
}

#[test]
fn writing_a_host_from_the_form_keeps_its_theme() {
    let dir = Dir::new();
    dir.write("[hosts.prod]\ntheme = \"Dracula\" # red for production\n");

    let mut edit = ConfigEdit::open(dir.path()).unwrap();
    edit.set_host(&Host {
        port: Some(2222),
        ..Host::alias("prod")
    });
    edit.save().unwrap();

    assert_eq!(
        dir.read(),
        "[hosts.prod]\ntheme = \"Dracula\" # red for production\nport = 2222\n"
    );
}

#[test]
fn removing_a_host_takes_its_comment_with_it() {
    let dir = Dir::new();
    dir.write(HAND_WRITTEN);

    let mut edit = ConfigEdit::open(dir.path()).unwrap();
    assert!(edit.remove(&["hosts", "dev"]));
    assert!(!edit.remove(&["hosts", "nope"]));
    assert!(edit.remove(&["hosts", "web", "user"]));
    edit.save().unwrap();

    assert_eq!(
        dir.read(),
        "# My neno config.\n#   Hosts I use every day.\n\n[hosts.web]   # production!\naddress   =   \"web.example.com\"   # the new box\n"
    );
}

#[test]
fn a_new_config_file_is_private() {
    let dir = Dir::new();

    let mut edit = ConfigEdit::open(dir.path()).unwrap();
    edit.set_host(&Host::alias("dev"));
    edit.save().unwrap();

    assert_eq!(dir.read(), "[hosts.dev]\n");
    assert_eq!(mode(&dir.path()), 0o600);
    assert_eq!(mode(dir.path().parent().unwrap()), 0o700);
}

#[test]
fn an_edited_file_keeps_its_permissions_and_leaves_no_temporary_files() {
    let dir = Dir::new();
    dir.write(HAND_WRITTEN);
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o640)).unwrap();

    let mut edit = ConfigEdit::open(dir.path()).unwrap();
    edit.set_host(&Host::alias("new"));
    edit.save().unwrap();

    assert_eq!(mode(&dir.path()), 0o640);
    let names: Vec<_> = std::fs::read_dir(dir.path().parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(names, ["config.toml"]);
}

#[test]
fn an_edit_that_would_break_the_file_is_refused() {
    let dir = Dir::new();
    dir.write(HAND_WRITTEN);

    let mut edit = ConfigEdit::open(dir.path()).unwrap();
    edit.set(&["colour"], "red");
    let error = edit.save().unwrap_err();

    let EditError::Invalid { invalid, .. } = &error else {
        panic!("expected Invalid, got {error:?}");
    };
    assert!(invalid.diagnostics[0].message.contains("colour"), "{error}");
    assert_eq!(dir.read(), HAND_WRITTEN);
}

#[test]
fn a_file_that_isnt_toml_cant_be_edited() {
    let dir = Dir::new();
    dir.write("[hosts.web\n");

    let error = ConfigEdit::open(dir.path()).unwrap_err();

    let EditError::Invalid { invalid, .. } = &error else {
        panic!("expected Invalid, got {error:?}");
    };
    assert_eq!(invalid.diagnostics[0].location.unwrap().line, 1);
}

#[test]
fn an_edit_never_overwrites_changes_saved_meanwhile() {
    let dir = Dir::new();
    dir.write(HAND_WRITTEN);

    let mut edit = ConfigEdit::open(dir.path()).unwrap();
    edit.set_host(&Host::alias("new"));
    dir.write("# Saved in an editor meanwhile.\n");

    assert!(matches!(edit.save(), Err(EditError::Changed { .. })));
    assert_eq!(dir.read(), "# Saved in an editor meanwhile.\n");
}

#[test]
fn a_symlinked_config_file_stays_a_symlink() {
    let dir = Dir::new();
    let target = dir.dir.path().join("dotfiles/neno.toml");
    std::fs::create_dir_all(target.parent().unwrap()).unwrap();
    std::fs::write(&target, HAND_WRITTEN).unwrap();
    std::fs::create_dir_all(dir.path().parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&target, dir.path()).unwrap();

    let mut edit = ConfigEdit::open(dir.path()).unwrap();
    edit.set_host(&Host::alias("new"));
    edit.save().unwrap();

    assert!(std::fs::symlink_metadata(dir.path()).unwrap().is_symlink());
    assert_eq!(
        std::fs::read_to_string(&target).unwrap(),
        format!("{HAND_WRITTEN}\n[hosts.new]\n")
    );
}

#[test]
fn a_file_with_a_mistake_elsewhere_can_still_be_edited() {
    let dir = Dir::new();
    dir.write("[hosts.web]\nport = 0\n");

    let mut edit = ConfigEdit::open(dir.path()).unwrap();
    edit.set_host(&Host::alias("dev"));
    edit.save().unwrap();
    assert_eq!(dir.read(), "[hosts.web]\nport = 0\n\n[hosts.dev]\n");

    // Another mistake is still refused.
    let mut edit = ConfigEdit::open(dir.path()).unwrap();
    edit.set(&["hosts", "dev", "port"], 0);
    assert!(matches!(edit.save(), Err(EditError::Invalid { .. })));
}

#[test]
fn a_key_binding_can_be_written_and_a_conflicting_one_is_refused() {
    let dir = Dir::new();
    dir.write("[hosts.dev]\n");

    let mut edit = ConfigEdit::open(dir.path()).unwrap();
    edit.set(&["keys", "palette.open"], "Ctrl+P");
    edit.set(&["keys", "tab.new"], Vec::<String>::new());
    edit.save().unwrap();
    assert_eq!(
        dir.read(),
        "[hosts.dev]\n\n[keys]\n\"palette.open\" = \"Ctrl+P\"\n\"tab.new\" = []\n"
    );

    let mut edit = ConfigEdit::open(dir.path()).unwrap();
    edit.set(&["keys", "tab.close"], "Ctrl+P");
    let error = edit.save().unwrap_err();
    assert!(matches!(error, EditError::Invalid { .. }), "{error:?}");
}
