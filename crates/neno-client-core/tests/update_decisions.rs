//! What a Client does with the Releases it finds on a Host (ADR 0009): the
//! Update decision, which Release new Sessions use, which Sessions it can
//! attach, and the remembered answers. No Host needed; the same decisions
//! run against real Hosts in `tests/releases.rs`.

use neno_client_core::install::ServerRelease;
use neno_client_core::releases::{
    Availability, ClientRelease, HostAnswer, OLDEST_SUPPORTED_SERVER, UpdateAnswers, UpdateDecision,
};

/// A Client of Release `own` that supports servers from `oldest` on.
fn client(own: &str, oldest: &str) -> ClientRelease {
    let server = ServerRelease::from_binary(own, b"not really a binary".to_vec()).unwrap();
    ClientRelease::new(server, oldest).unwrap()
}

fn ids(ids: &[&str]) -> Vec<String> {
    ids.iter().map(|id| id.to_string()).collect()
}

#[test]
fn a_host_without_neno_server_gets_the_clients_release() {
    let plan = client("0.3.0", "0.2.0").plan(&[], None);
    assert_eq!(plan.decision, UpdateDecision::UpToDate);
    assert!(plan.install_own);
    assert_eq!(plan.release_for_new_sessions.as_deref(), Some("0.3.0"));
}

#[test]
fn a_host_with_the_clients_release_needs_nothing() {
    let plan = client("0.3.0", "0.2.0").plan(&ids(&["0.2.0", "0.3.0"]), None);
    assert_eq!(plan.decision, UpdateDecision::UpToDate);
    assert!(plan.install_own);
    assert_eq!(plan.release_for_new_sessions.as_deref(), Some("0.3.0"));
}

#[test]
fn an_older_host_is_offered_an_update_and_stays_old_until_it_is_accepted() {
    let plan = client("0.3.0", "0.2.0").plan(&ids(&["0.2.0", "0.2.5"]), None);
    assert_eq!(
        plan.decision,
        UpdateDecision::Ask {
            installed: "0.2.5".into(),
            update_to: "0.3.0".into(),
        }
    );
    assert!(
        !plan.install_own,
        "nothing changes on the Host before the user says so"
    );
    assert_eq!(plan.release_for_new_sessions.as_deref(), Some("0.2.5"));
}

#[test]
fn a_declined_update_is_asked_once_per_client_release() {
    let mut answers = UpdateAnswers::default();
    answers.decline("lab", "0.3.0", false);
    let installed = ids(&["0.2.0"]);

    let plan = client("0.3.0", "0.2.0").plan(&installed, answers.get("lab"));
    assert_eq!(
        plan.decision,
        UpdateDecision::Declined {
            installed: "0.2.0".into(),
            update_to: "0.3.0".into(),
            never_ask: false,
        }
    );
    assert!(!plan.install_own);
    assert_eq!(plan.release_for_new_sessions.as_deref(), Some("0.2.0"));

    // Another Host, or the next Client release: asked again.
    assert!(matches!(
        client("0.3.0", "0.2.0")
            .plan(&installed, answers.get("other"))
            .decision,
        UpdateDecision::Ask { .. }
    ));
    assert!(matches!(
        client("0.4.0", "0.2.0")
            .plan(&installed, answers.get("lab"))
            .decision,
        UpdateDecision::Ask { .. }
    ));
}

#[test]
fn dont_ask_again_holds_for_every_client_release() {
    let mut answers = UpdateAnswers::default();
    answers.decline("lab", "0.3.0", true);
    let plan = client("0.4.0", "0.2.0").plan(&ids(&["0.2.0"]), answers.get("lab"));
    assert_eq!(
        plan.decision,
        UpdateDecision::Declined {
            installed: "0.2.0".into(),
            update_to: "0.4.0".into(),
            never_ask: true,
        }
    );
    assert_eq!(plan.release_for_new_sessions.as_deref(), Some("0.2.0"));
}

#[test]
fn a_host_below_the_floor_must_be_updated_even_if_told_not_to_ask() {
    let mut answers = UpdateAnswers::default();
    answers.decline("lab", "0.3.0", true);
    let plan = client("0.3.0", "0.2.0").plan(&ids(&["0.1.0"]), answers.get("lab"));
    assert_eq!(
        plan.decision,
        UpdateDecision::Required {
            installed: "0.1.0".into(),
            update_to: "0.3.0".into(),
            oldest_supported: "0.2.0".into(),
        }
    );
    assert!(!plan.install_own);
    assert_eq!(plan.release_for_new_sessions, None, "no usable Release yet");
}

#[test]
fn an_older_client_installs_and_uses_its_own_release() {
    let plan = client("0.2.0", "0.1.0").plan(&ids(&["0.3.0"]), None);
    assert_eq!(plan.decision, UpdateDecision::UpToDate);
    assert!(plan.install_own);
    assert_eq!(plan.release_for_new_sessions.as_deref(), Some("0.2.0"));
}

#[test]
fn sessions_are_attachable_on_the_releases_the_client_supports() {
    let client = client("0.3.0", "0.2.0");
    assert_eq!(client.availability("0.3.0"), Availability::Attachable);
    assert_eq!(client.availability("0.2.0"), Availability::Attachable);
    let newer = client.availability("0.4.0");
    assert_eq!(
        newer,
        Availability::NeedsNewerClient {
            release: "0.4.0".into()
        }
    );
    assert_eq!(newer.to_string(), "needs neno 0.4.0 or newer");
    let older = client.availability("0.1.0");
    assert_eq!(
        older,
        Availability::BelowFloor {
            release: "0.1.0".into(),
            oldest_supported: "0.2.0".into(),
        }
    );
    assert!(older.to_string().contains("0.1.0"), "{older}");
    assert!(!older.is_attachable() && !newer.is_attachable());
}

#[test]
fn a_client_supports_its_own_release() {
    let server = ServerRelease::from_binary("0.3.0", b"x".to_vec()).unwrap();
    assert!(ClientRelease::new(server.clone(), "0.4.0").is_err());
    assert!(ClientRelease::new(server, "not/a release").is_err());
    // This tree's floor covers its own development builds.
    let dev = ServerRelease::from_binary("0.1.0-dev", b"x".to_vec()).unwrap();
    let current = ClientRelease::new(dev, OLDEST_SUPPORTED_SERVER).unwrap();
    assert_eq!(current.oldest_supported(), OLDEST_SUPPORTED_SERVER);
    assert_eq!(current.availability("0.1.0-dev"), Availability::Attachable);
}

#[test]
fn answers_are_kept_in_a_private_state_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("neno/updates.json");
    assert_eq!(
        UpdateAnswers::load(&path).unwrap(),
        UpdateAnswers::default()
    );
    let mut answers = UpdateAnswers::default();
    answers.decline("lab", "0.3.0", false);
    answers.decline("build box", "0.3.0", true);
    answers.save(&path).unwrap();
    let loaded = UpdateAnswers::load(&path).unwrap();
    assert_eq!(
        loaded.get("lab"),
        Some(&HostAnswer {
            declined: Some("0.3.0".into()),
            never_ask: false,
        })
    );
    assert!(loaded.get("build box").unwrap().never_ask);
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(&path).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);

    let mut loaded = loaded;
    loaded.forget("lab");
    assert_eq!(loaded.get("lab"), None);
    std::fs::write(&path, "{\"format\": 99}").unwrap();
    assert!(UpdateAnswers::load(&path).is_err());
}
