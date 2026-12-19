//! A window's login dialogs and its Connection state (Seam 2): what the
//! SSH layer asks comes to the window's dialogs through its Prompter, and
//! the title bar, banners and notice say where the Connection is. No
//! display, no containers: the Host is local (`common::local`), and the
//! questions are put to the window's Prompter the way the SSH layer puts
//! them (`tests/login_hosts.rs` logs in to real Hosts).

mod common;

use std::path::PathBuf;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use common::keys::press;
use common::window::{TIMEOUT, Window};
use neno_client_core::Secret;
use neno_client_core::config::Host;
use neno_client_core::connection::ReconnectPolicy;
use neno_client_core::ssh::{
    BoxFuture, HostKeyDecision, KeyboardInteractivePrompt, KeyboardInteractiveRequest, NewHostKey,
    PassphraseRequest, PasswordRequest, Prompter, PublicKey,
};
use neno_vt::Key;

/// Asks the window's Prompter on a thread of its own (the login runs on
/// the client core, not on the event loop), and hands back the answer.
fn ask<T: Send + 'static>(
    window: &Window,
    question: impl FnOnce(Arc<dyn Prompter>) -> BoxFuture<'static, T> + Send + 'static,
) -> JoinHandle<T> {
    let prompter = window.host_window().prompter();
    std::thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(question(prompter))
    })
}

/// Waits for a thread's answer, pumping the window meanwhile.
fn answer<T>(window: &mut Window, asked: JoinHandle<T>) -> T {
    let deadline = std::time::Instant::now() + TIMEOUT;
    while !asked.is_finished() {
        assert!(std::time::Instant::now() < deadline, "never answered");
        window.pump(Duration::from_millis(20));
    }
    asked.join().unwrap()
}

fn connected(window: &mut Window) {
    window.wait_for_prompt();
    assert_eq!(window.host_window().ui().title_bar().status(), None);
}

fn wait_for_dialog(window: &mut Window, title: &str) {
    window.wait_until(&format!("the dialog {title:?}"), |w| {
        w.host_window()
            .ui()
            .dialog()
            .is_some_and(|dialog| dialog.title() == title)
    });
}

fn dialog_text(window: &Window) -> String {
    let dialog = window.host_window().ui().dialog().expect("a dialog");
    format!(
        "{}\n{}\n{}\n{}",
        dialog.title(),
        dialog.body(),
        dialog.detail().unwrap_or_default(),
        dialog.error().unwrap_or_default()
    )
}

fn key(window: &mut Window, key: Key) {
    window.key(press(key, "", None));
}

fn enter(window: &mut Window) {
    window.type_text("\r");
}

fn ed25519_key() -> PublicKey {
    PublicKey::from_openssh(
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl",
    )
    .unwrap()
}

/// `'static` copies of the questions, for the asking threads.
fn password_request(attempt: u32) -> PasswordRequest {
    PasswordRequest {
        user: "neno-test".to_owned(),
        host: "192.0.2.7".to_owned(),
        port: 2222,
        attempt,
    }
}

#[test]
fn the_title_bar_says_connecting_until_the_window_is_connected() {
    let mut window = Window::open(800, 500);
    assert_eq!(
        window.host_window().ui().title_bar().status(),
        Some("connecting")
    );
    assert!(window.shown().contains("Connecting to lab"));
    connected(&mut window);
    assert!(window.host_window().ui().banners().is_empty());
    window.close();
}

#[test]
fn a_password_typed_into_the_dialog_goes_to_the_login() {
    let mut window = Window::open(800, 500);
    connected(&mut window);
    let asked = ask(&window, |prompter| {
        Box::pin(async move { prompter.password(&password_request(1)).await })
    });
    wait_for_dialog(&mut window, "Log in to lab");
    let text = dialog_text(&window);
    assert!(
        text.contains("lab (192.0.2.7, port 2222) asks for neno-test's password."),
        "{text}"
    );
    let dialog = window.host_window().ui().dialog().unwrap();
    assert!(dialog.field(0).unwrap().is_secret());
    assert_eq!(dialog.error(), None);

    window.type_text("hunter2");
    enter(&mut window);
    let password = answer(&mut window, asked).expect("a password");
    assert_eq!(password.expose(), "hunter2");
    assert!(window.host_window().ui().dialog().is_none());
    // What was typed went to the login, not to the Session.
    window.run("echo typed-$((6*7))", "typed-42");
    assert!(!window.shown().contains("hunter2"));
    window.close();
}

#[test]
fn a_refused_password_is_asked_again_with_an_error_and_can_be_cancelled() {
    let mut window = Window::open(800, 500);
    connected(&mut window);
    let asked = ask(&window, |prompter| {
        Box::pin(async move { prompter.password(&password_request(2)).await })
    });
    wait_for_dialog(&mut window, "Log in to lab");
    assert_eq!(
        window.host_window().ui().dialog().unwrap().error(),
        Some("Wrong password. Try again.")
    );
    window.type_text("half typed");
    key(&mut window, Key::Escape);
    assert!(answer(&mut window, asked).is_none());
    assert!(window.host_window().ui().dialog().is_none());
    window.close();
}

#[test]
fn a_key_passphrase_is_asked_for_by_its_file() {
    let mut window = Window::open(800, 500);
    connected(&mut window);
    let asked = ask(&window, |prompter| {
        Box::pin(async move {
            let request = PassphraseRequest {
                path: PathBuf::from("/home/alice/.ssh/id_work"),
                attempt: 1,
            };
            prompter.key_passphrase(&request).await
        })
    });
    wait_for_dialog(&mut window, "Unlock id_work");
    let text = dialog_text(&window);
    assert!(
        text.contains("The key /home/alice/.ssh/id_work is encrypted"),
        "{text}"
    );
    assert!(
        window
            .host_window()
            .ui()
            .dialog()
            .unwrap()
            .field(0)
            .unwrap()
            .is_secret()
    );
    window.type_text("correct horse");
    enter(&mut window);
    assert_eq!(
        answer(&mut window, asked).expect("a passphrase").expose(),
        "correct horse"
    );
    window.close();
}

#[test]
fn each_keyboard_interactive_round_shows_its_own_prompts() {
    let mut window = Window::open(800, 500);
    connected(&mut window);
    let asked = ask(&window, |prompter| {
        Box::pin(async move {
            let round = |round, prompts: Vec<(&str, bool)>, instructions: &str| {
                KeyboardInteractiveRequest {
                    user: "neno-test".to_owned(),
                    host: "lab.example.org".to_owned(),
                    port: 22,
                    name: String::new(),
                    instructions: instructions.to_owned(),
                    prompts: prompts
                        .into_iter()
                        .map(|(text, echo)| KeyboardInteractivePrompt {
                            text: text.to_owned(),
                            echo,
                        })
                        .collect(),
                    round,
                    attempt: 1,
                }
            };
            let first = prompter
                .keyboard_interactive(&round(
                    1,
                    vec![("Password: ", false), ("Your team: ", true)],
                    "",
                ))
                .await;
            let second = prompter
                .keyboard_interactive(&round(
                    2,
                    vec![("Verification code: ", false)],
                    "A code was sent to your phone.",
                ))
                .await;
            (first, second)
        })
    });
    wait_for_dialog(&mut window, "Log in to lab");
    {
        let dialog = window.host_window().ui().dialog().unwrap();
        let labels: Vec<&str> = dialog.fields().iter().map(|f| f.label.as_str()).collect();
        assert_eq!(labels, ["Password", "Your team"]);
        assert!(dialog.field(0).unwrap().is_secret());
        assert!(!dialog.field(1).unwrap().is_secret(), "echoed answers show");
    }
    window.type_text("s3cret");
    key(&mut window, Key::Tab);
    window.type_text("blue");
    enter(&mut window);

    window.wait_until("the second round", |w| {
        w.host_window()
            .ui()
            .dialog()
            .is_some_and(|d| d.fields().len() == 1)
    });
    let text = dialog_text(&window);
    assert!(text.contains("A code was sent to your phone."), "{text}");
    assert_eq!(
        window.host_window().ui().dialog().unwrap().fields()[0].label,
        "Verification code"
    );
    window.type_text("246810");
    enter(&mut window);

    let (first, second) = answer(&mut window, asked);
    let expose = |answers: Option<Vec<Secret>>| -> Vec<String> {
        answers
            .expect("answered")
            .iter()
            .map(|s| s.expose().to_owned())
            .collect()
    };
    assert_eq!(expose(first), ["s3cret", "blue"]);
    assert_eq!(expose(second), ["246810"]);
    window.close();
}

#[test]
fn a_new_host_key_shows_its_fingerprint_and_needs_an_explicit_choice() {
    let mut window = Window::open(800, 500);
    connected(&mut window);
    let new_key = || NewHostKey {
        host: "192.0.2.7".to_owned(),
        port: 22,
        key: ed25519_key(),
        other_known_algorithms: Vec::new(),
    };
    let fingerprint = new_key().fingerprint();

    // Enter (or Escape) doesn't trust it.
    let asked = ask(&window, move |prompter| {
        Box::pin(async move { prompter.confirm_new_host_key(&new_key()).await })
    });
    wait_for_dialog(&mut window, "Trust the host key of lab?");
    let text = dialog_text(&window);
    assert!(
        text.contains(&format!("ssh-ed25519 {fingerprint}")),
        "{text}"
    );
    enter(&mut window);
    assert_eq!(answer(&mut window, asked), HostKeyDecision::Refuse);

    // Trusting it is a button of its own.
    let asked = ask(&window, move |prompter| {
        Box::pin(async move { prompter.confirm_new_host_key(&new_key()).await })
    });
    wait_for_dialog(&mut window, "Trust the host key of lab?");
    let dialog = window.host_window().ui().dialog().unwrap();
    let trust = dialog
        .buttons()
        .iter()
        .position(|b| b.label == "Trust and connect")
        .expect("a trust button");
    // Focus it from the keyboard, as a user would with Tab.
    while window.host_window().ui().dialog().unwrap().focus()
        != Some(neno_render::ui::DialogFocus::Button(trust))
    {
        key(&mut window, Key::Tab);
    }
    enter(&mut window);
    assert_eq!(answer(&mut window, asked), HostKeyDecision::Trust);
    window.close();
}

#[test]
fn questions_come_one_after_another_and_closing_the_window_declines_them() {
    let mut window = Window::open(800, 500);
    connected(&mut window);
    let first = ask(&window, |prompter| {
        Box::pin(async move { prompter.password(&password_request(1)).await })
    });
    wait_for_dialog(&mut window, "Log in to lab");
    let second = ask(&window, |prompter| {
        Box::pin(async move {
            let request = PassphraseRequest {
                path: PathBuf::from("/k/id_a"),
                attempt: 1,
            };
            prompter.key_passphrase(&request).await
        })
    });
    window.pump_for(Duration::from_millis(200));
    // The second waits for the first.
    assert_eq!(
        window.host_window().ui().dialog().unwrap().title(),
        "Log in to lab"
    );
    window.type_text("pw");
    enter(&mut window);
    assert!(answer(&mut window, first).is_some());
    wait_for_dialog(&mut window, "Unlock id_a");

    window.close();
    assert!(second.join().unwrap().is_none(), "declined by closing");
}

/// Ends every bridge process of the window's local Host, as a dropped
/// link would.
fn drop_link(window: &Window) {
    let marker = window.host.home.to_string_lossy().into_owned();
    for entry in std::fs::read_dir("/proc").unwrap().flatten() {
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<i32>() else {
            continue;
        };
        let cmdline = std::fs::read(entry.path().join("cmdline")).unwrap_or_default();
        let environ = std::fs::read(entry.path().join("environ")).unwrap_or_default();
        let cmdline = String::from_utf8_lossy(&cmdline).replace('\0', " ");
        if cmdline.contains(" bridge") && String::from_utf8_lossy(&environ).contains(&marker) {
            let _ = std::process::Command::new("kill")
                .args(["-KILL", &pid.to_string()])
                .status();
        }
    }
}

#[test]
fn a_dropped_link_shows_reconnecting_and_the_session_comes_back() {
    let policy = ReconnectPolicy {
        first_delay: Duration::from_secs(2),
        max_delay: Duration::from_secs(2),
        heartbeat_interval: Duration::from_millis(500),
        heartbeat_timeout: Duration::from_secs(2),
    };
    let mut window = Window::open_with(Host::alias("lab"), 800, 500, |core| {
        core.with_reconnect_policy(policy)
    });
    connected(&mut window);
    window.run("echo before-$((1+1))", "before-2");

    drop_link(&window);
    window.wait_until("reconnecting", |w| {
        w.host_window().ui().title_bar().status() == Some("reconnecting")
    });
    let banner = window.host_window().ui().banners()[0].clone();
    assert!(
        banner.text.starts_with("The connection to lab was lost"),
        "{banner:?}"
    );
    assert_eq!(banner.actions[0].label, "Retry now");
    // The Session's last screen stays up meanwhile.
    assert!(window.shown().contains("before-2"));

    window.wait_until("connected again", |w| {
        w.host_window().ui().title_bar().status().is_none()
            && w.host_window().ui().banners().is_empty()
    });
    // Typing is refused until the Session has attached again.
    let deadline = std::time::Instant::now() + TIMEOUT;
    loop {
        window.type_text("echo after-$((2+2))\r");
        window.pump_for(Duration::from_millis(500));
        if window.shown().contains("after-4") {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "{}", window.shown());
    }
    window.close();
}

/// A dialog that opens while the login asks something waits for the
/// login's answer, and the login's dialog keeps its own buttons: the
/// other dialog's Enter can't decline the password.
#[test]
fn a_dialog_opened_over_a_login_question_waits_for_its_answer() {
    let desk = tempfile::tempdir().unwrap();
    let project = desk.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(project.join("README"), b"read me").unwrap();
    let mut window = Window::open(800, 500);
    connected(&mut window);
    let asked = ask(&window, |prompter| {
        Box::pin(async move { prompter.password(&password_request(1)).await })
    });
    wait_for_dialog(&mut window, "Log in to lab");

    // A folder dropped meanwhile asks its question after the login's.
    window.event(neno_platform::Event::FilesDropped {
        x: 200.0,
        y: 200.0,
        paths: vec![project],
        mods: neno_vt::Mods::empty(),
    });
    assert_eq!(
        window
            .host_window()
            .ui()
            .dialog()
            .map(|d| d.title().to_owned()),
        Some("Log in to lab".to_owned())
    );
    window.type_text("hunter2");
    enter(&mut window);
    let password = answer(&mut window, asked).expect("a password");
    assert_eq!(password.expose(), "hunter2");
    wait_for_dialog(&mut window, "Drop project?");
    key(&mut window, Key::Escape);
    assert!(window.host_window().ui().dialog().is_none());
    window.close();
}

/// A dialog the login pushed aside comes back after the login's answer,
/// and what it asked doesn't stick to the dialogs after it: renaming a
/// Tab still renames.
#[test]
fn a_dialog_pushed_aside_by_the_login_comes_back_and_later_dialogs_keep_their_purpose() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let mut window = Window::open(800, 500);
    window.configure(&neno::app::AppConfig::new(
        neno_client_core::config::LiveConfig::load_with_ssh_config(&path, None),
    ));
    connected(&mut window);
    window.key(common::keys::ctrl_shift('p'));
    window.type_text("Show config file location");
    enter(&mut window);
    wait_for_dialog(&mut window, "Config file");

    let asked = ask(&window, |prompter| {
        Box::pin(async move { prompter.password(&password_request(1)).await })
    });
    wait_for_dialog(&mut window, "Log in to lab");
    window.type_text("hunter2");
    enter(&mut window);
    assert_eq!(answer(&mut window, asked).unwrap().expose(), "hunter2");
    wait_for_dialog(&mut window, "Config file");
    key(&mut window, Key::Escape);
    assert!(window.host_window().ui().dialog().is_none());

    let tab = window.host_window().ui().title_bar().tabs()[0].id;
    window.double_click_title_bar(neno_render::ui::TitleBarHit::Tab(tab));
    wait_for_dialog(&mut window, "Rename session");
    window.type_text("renamed");
    enter(&mut window);
    window.wait_until("the new name", |w| {
        w.host_window().ui().title_bar().tabs()[0].title == "renamed"
    });
    window.close();
}
