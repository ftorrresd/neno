//! One neno process per desktop login (Seam 3, without a display): a
//! second `neno --connect <host>`, `neno --new-window` or `neno` hands its
//! request to the neno already running on the display and exits, and a
//! socket left by a neno that died doesn't stand in the way.

mod common;

use std::os::unix::fs::DirBuilderExt;
use std::os::unix::net::UnixListener;
use std::sync::mpsc::channel;
use std::time::Duration;

use common::{Sandbox, run, stderr, stdout};
use neno::instance::{self, Listener, Opening, Reached};

/// A display name, so that `neno` looks for an instance (no window opens:
/// the running "instance" is this test).
const DISPLAY: &str = "wayland-neno-test";

#[test]
fn a_second_neno_hands_its_request_to_the_running_one() {
    let sandbox = Sandbox::new();
    let dir = sandbox.home.join("run");
    let path = dir.join(format!("instance-{DISPLAY}.socket"));
    let listener = Listener::bind(&path).unwrap();
    let (tx, requests) = channel();
    listener
        .serve(move |opening| {
            let _ = tx.send(opening);
        })
        .unwrap();

    let cases: [(&[&str], Option<&str>); 3] = [
        (&["--connect", "web"], Some("web")),
        (&["--new-window"], None),
        (&[], None),
    ];
    for (args, host) in cases {
        let output = run(sandbox
            .neno(args)
            .env("WAYLAND_DISPLAY", DISPLAY)
            .env("NENO_TEST_INSTANCE_DIR", &dir)
            .env("XDG_ACTIVATION_TOKEN", "token-1"));

        assert!(output.status.success(), "{args:?}: {output:?}");
        assert_eq!(stdout(&output), "", "{args:?}");
        assert_eq!(stderr(&output), "", "{args:?}");
        let opening = requests.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(
            opening,
            Opening {
                host: host.map(str::to_owned),
                recipe: None,
                activation_token: Some("token-1".to_owned()),
            },
            "{args:?}"
        );
    }
}

#[test]
fn each_display_has_its_own_instance() {
    let sandbox = Sandbox::new();
    let dir = sandbox.home.join("run");
    let listener = Listener::bind(&dir.join(format!("instance-{DISPLAY}.socket"))).unwrap();
    listener.serve(|_| {}).unwrap();

    // On another display, there's no neno running: this one tries to
    // open its window there, and there's no such display.
    let output = run(sandbox
        .neno(&["--connect", "web"])
        .env("WAYLAND_DISPLAY", "wayland-neno-test-other")
        .env("NENO_TEST_INSTANCE_DIR", &dir)
        .env("NENO_SERVER_BIN", common::local::server_bin()));

    assert_eq!(output.status.code(), Some(1), "{output:?}");
    // It was the instance while it ran, and its socket went with it.
    assert!(
        !dir.join("instance-wayland-neno-test-other.socket").exists(),
        "{output:?}"
    );
}

#[test]
fn a_socket_left_by_a_neno_that_died_is_replaced() {
    let sandbox = Sandbox::new();
    let path = sandbox.home.join("run/instance-x.socket");
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(path.parent().unwrap())
        .unwrap();
    // Bound and closed: the file stays, nothing listens.
    drop(UnixListener::bind(&path).unwrap());
    assert!(path.exists());

    let opening = Opening {
        host: None,
        recipe: None,
        activation_token: None,
    };
    let reached = instance::reach_or_listen(&path, &opening).unwrap();

    let Reached::Listening(listener) = reached else {
        panic!("{reached:?}");
    };
    let (tx, requests) = channel();
    listener
        .serve(move |opening| {
            let _ = tx.send(opening);
        })
        .unwrap();
    assert!(matches!(
        instance::reach_or_listen(&path, &opening).unwrap(),
        Reached::Delivered
    ));
    assert_eq!(requests.recv().unwrap(), opening);
}

#[test]
fn once_the_instance_quits_the_next_neno_becomes_one() {
    let sandbox = Sandbox::new();
    let path = sandbox.home.join("run/instance-x.socket");
    let listener = Listener::bind(&path).unwrap();
    listener.serve(|_| {}).unwrap();
    drop(listener);

    assert!(!path.exists());
    let opening = Opening {
        host: Some("web".to_owned()),
        recipe: None,
        activation_token: None,
    };
    assert!(!instance::send(&path, &opening).unwrap());
    assert!(matches!(
        instance::reach_or_listen(&path, &opening).unwrap(),
        Reached::Listening(_)
    ));
}

#[test]
fn the_socket_folder_must_be_private() {
    use std::os::unix::fs::PermissionsExt;

    let sandbox = Sandbox::new();
    let dir = sandbox.home.join("shared");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o777)).unwrap();

    let error = Listener::bind(&dir.join("instance-x.socket")).unwrap_err();

    assert!(error.to_string().contains("0700"), "{error}");
}

const RECIPES: &str = r#"
[hosts.web]

[recipes.work]
host = "web"

[[recipes.work.tabs]]
name = "dev"

[recipes.notes]
host = "web"

[[recipes.notes.tabs]]
name = "notes"
"#;

#[test]
fn neno_recipe_hands_the_recipe_to_the_running_neno() {
    let sandbox = Sandbox::new();
    sandbox.write_config(RECIPES);
    let dir = sandbox.home.join("run");
    let path = dir.join(format!("instance-{DISPLAY}.socket"));
    let listener = Listener::bind(&path).unwrap();
    let (tx, requests) = channel();
    listener
        .serve(move |opening| {
            let _ = tx.send(opening);
        })
        .unwrap();

    let output = run(sandbox
        .neno(&["--recipe", "work"])
        .env("WAYLAND_DISPLAY", DISPLAY)
        .env("NENO_TEST_INSTANCE_DIR", &dir)
        .env("XDG_ACTIVATION_TOKEN", "token-1"));

    assert!(output.status.success(), "{output:?}");
    assert_eq!(stderr(&output), "");
    let opening = requests.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(
        opening,
        Opening {
            host: None,
            recipe: Some("work".to_owned()),
            activation_token: Some("token-1".to_owned()),
        }
    );
}

#[test]
fn an_unknown_recipe_is_an_error_that_lists_the_recipes() {
    let sandbox = Sandbox::new();
    sandbox.write_config(RECIPES);
    let dir = sandbox.home.join("run");
    let path = dir.join(format!("instance-{DISPLAY}.socket"));
    let listener = Listener::bind(&path).unwrap();
    let (tx, requests) = channel();
    listener
        .serve(move |opening| {
            let _ = tx.send(opening);
        })
        .unwrap();

    let output = run(sandbox
        .neno(&["--recipe", "nope"])
        .env("WAYLAND_DISPLAY", DISPLAY)
        .env("NENO_TEST_INSTANCE_DIR", &dir));

    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert_eq!(
        stderr(&output),
        "neno: there is no Recipe called nope. The Recipes are: work, notes\n"
    );
    assert!(
        requests.recv_timeout(Duration::from_millis(300)).is_err(),
        "nothing reached the running neno"
    );

    // Without Recipes, it says so.
    sandbox.write_config("");
    let output = run(&mut sandbox.neno(&["--recipe", "nope"]));
    assert_eq!(
        stderr(&output),
        "neno: there is no Recipe called nope: the config file has no Recipes\n"
    );
}
