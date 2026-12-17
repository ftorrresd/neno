//! `neno-server session list` shows every Session on this machine with its
//! name, state, Release, last known working directory and number of
//! attachers. Names are set through the Session's worker, which stores them
//! in the Session's metadata and tells every attacher.

mod common;

use common::Sandbox;

#[test]
fn a_new_session_is_listed_as_running_in_the_home_directory_with_no_attachers() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();

    let listed = sandbox.list();

    assert_eq!(listed.len(), 1, "{listed:?}");
    let entry = &listed[0];
    assert_eq!(entry["session_id"], session.as_str());
    assert_eq!(entry["state"], "running");
    assert!(
        entry["release_id"].as_str().unwrap().starts_with("0.1.0"),
        "{entry}"
    );
    assert_eq!(entry["cwd"], sandbox.home.to_str().unwrap());
    assert_eq!(entry["attachers"], 0);
    assert_eq!(entry["name"], serde_json::Value::Null);
}

#[test]
fn the_listing_counts_attachers_and_follows_the_shells_working_directory() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();
    let mut first = sandbox.attach(&session);
    first.shell_pid();
    let mut second = sandbox.attach(&session);
    second.shell_pid();
    assert_eq!(sandbox.listed(&session).unwrap()["attachers"], 2);

    let elsewhere = sandbox.root.join("elsewhere");
    std::fs::create_dir(&elsewhere).unwrap();
    first.type_bytes(format!("cd {}\n", elsewhere.display()).as_bytes());
    common::wait_for("the listing to show the new directory", || {
        let entry = sandbox.listed(&session).unwrap();
        (entry["cwd"] == elsewhere.to_str().unwrap()).then_some(())
    });

    assert!(second.detach().success());
    assert_eq!(sandbox.listed(&session).unwrap()["attachers"], 1);
}

#[test]
fn the_listing_is_a_table_by_default() {
    let sandbox = Sandbox::new();
    let session = sandbox.create_session();

    let output = sandbox.run(&["session", "list"]);

    assert!(output.status.success(), "{output:?}");
    let text = String::from_utf8(output.stdout).unwrap();
    let lines: Vec<Vec<&str>> = text
        .lines()
        .map(|line| line.split_whitespace().collect())
        .collect();
    assert_eq!(
        lines[0],
        ["ID", "NAME", "STATE", "RELEASE", "ATTACHERS", "DIRECTORY"],
        "{text}"
    );
    assert_eq!(lines.len(), 2, "{text}");
    let row = &lines[1];
    assert_eq!(row[0], session);
    assert_eq!(row[1], "-", "no name");
    assert_eq!(row[2], "running");
    assert!(row[3].starts_with("0.1.0"), "{text}");
    assert_eq!(row[4], "0");
    assert_eq!(row[5], sandbox.home.to_str().unwrap());
}

#[test]
fn a_machine_with_no_sessions_lists_none() {
    let sandbox = Sandbox::new();

    assert!(sandbox.list().is_empty());
}
