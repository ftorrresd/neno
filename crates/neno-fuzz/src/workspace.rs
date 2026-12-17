//! The Workspace state file (`neno_client_core::workspace`), damaged or
//! written by another neno. A Workspace that loads must save and load back
//! the same.
//!
//! Input: the file.

use neno_client_core::workspace::Workspace;

use crate::scratch::Scratch;

pub fn run(data: &[u8]) {
    let dir = Scratch::new();
    let path = dir.write("workspace.json", data);
    let Ok(workspace) = Workspace::load(&path) else {
        return;
    };
    let saved = dir.path().join("saved/workspace.json");
    workspace.save(&saved).expect("saving a Workspace");
    assert_eq!(
        Workspace::load(&saved).expect("loading a saved Workspace"),
        workspace,
        "a Workspace that changes when saved"
    );
}

pub fn seeds() -> Vec<Vec<u8>> {
    [
        r#"{"format":1,"connections":[{"host":"dev","tabs":[{"session":"0123456789abcdef0123456789abcdef"},{"session":"fedcba9876543210fedcba9876543210"}],"active_tab":1},{"host":"web","tabs":[],"active_tab":0}]}"#,
        r#"{"format":1}"#,
        r#"{"format":2,"connections":[]}"#,
        r#"{"format":1,"connections":[{"host":"dev","tabs":[{"session":"x","new":true}],"active_tab":9}],"recent":[]}"#,
        r#"{"connections":[]}"#,
        "[1, 2",
    ]
    .map(|text| text.as_bytes().to_vec())
    .into()
}
