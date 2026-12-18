# 17: Update neno-server while Sessions keep their Release

**Spec:** `.scratch/neno-mvp/spec.md`

**What to build:** A newer Client works with the older `neno-server` already on a Host, and offers to Update it. Updating installs the new Release beside the old one: running Sessions stay on their Release, and new ones use the new Release (ADR 0009).

**Blocked by:** 15 (Attach to a Session through the bridge (headless))

**Status:** resolved

- [x] Each Client release declares the oldest `neno-server` Release it supports. Features are enabled from the capabilities the server announces.
- [x] When a Host's newest Release is older than the Client's own, the client core reports an Update decision: asked once per Host per Client release, with a stored 'don't ask again for this Host'. An Update can also be requested at any time.
- [x] Updating installs the new Release beside the old. Running Sessions stay on their own Release and new Sessions use the new one. Declining keeps everything, new Sessions included, on the old Release.
- [x] Each Session is served by the bridge of its own Release, so one Host can have several bridges running.
- [x] A Host below the Client's floor must be Updated. Its older Sessions are listed but can't be attached.
- [x] An older Client uses its own Release for its new Sessions and labels newer Sessions as needing a newer neno.
- [x] A Release that no Session uses any more is deleted.
- [x] Tests use two Releases built from the current tree with different identities. The tag-based matrix is ticket 38.

## Comments

- Built on branch `ticket/M17`: `neno_client_core::releases` (`ClientRelease` + `OLDEST_SUPPORTED_SERVER = "0.1.0-0"`, `plan`/`UpdateDecision`, `Availability`, the `UpdateAnswers` state file `$XDG_STATE_HOME/neno/updates.json`, and `HostSessions`, which routes each Session to its own Release's bridge), Release ordering in `neno_proto::release`, and on the server `RemoveUnusedReleases`=110/`ReleasesRemoved`=111, `ErrorCode::OtherRelease`=110 and the `releases` capability. Tests: `neno-proto/tests/release.rs`, `neno-client-core/tests/update_decisions.rs`, `neno-server/tests/releases.rs`, and the container test `neno-client-core/tests/releases.rs` (Update, decline, Update on request, two Releases' bridges at once, OtherRelease refusal, clean-up on all six distros; older Client and below-floor on AlmaLinux 9). `cargo xtask ci hosts` builds the second Release (`0.1.0-0.older`, `NENO_OLDER_SERVER_BIN`).
- Capabilities: the Client gates `remove_unused_releases` on `releases` (and M15 gates on `sessions`/`attach`/`storage`). Both test Releases come from one tree, so the branch for a server *without* a capability isn't exercised by a test.
- Below the floor, nothing can be listed before the Update (`ReleaseError::UpdateRequired`: the Client doesn't talk to a Release it doesn't support). After the Update the older Sessions are listed and labelled `BelowFloor`, can't be attached, and can still be terminated.
- Releases are deleted when a Client cleans up: on opening a Host, after an Update, and after terminating a Session of another Release (`HostSessions::remove_unused_releases`; the GUI should call it when such a Session Ends). Nothing deletes a Release while no Client is connected. Only Releases older than the cleaning bridge's are deleted, and one is kept while any Session record on any machine sharing the home names it or any program of the user runs from it. Left open: an older Client that has just installed its Release can lose it to another Client's clean-up before its bridge starts (its bridge launch then fails; reconnecting reinstalls).
- `bridge::connect` (M15) is unchanged and still installs and uses only the Client's own Release; the GUI and M16's connection state machine should use `HostSessions::open` instead. Interrupted Sessions are Recovered by their own Release's bridge until M18 routes them to the newest.
- `crates/neno-server/tests/bridge_client.rs` `login_scripts_that_print_are_explained` (M15) failed once in a full `cargo test --workspace` with "Text file busy" (exec of a script just written while another test thread forked); it passed in three re-runs. Not related to this ticket.
- Resolved: merged into integration/all-specs in 0dc8ddb (branch ticket/M17); acceptance criteria traced in .scratch/validation/trace-mvp-15-28.md.
- Validation (be133f2, f6d4ac4): `bridge_client::features_a_bridge_leaves_out_of_its_hello_are_skipped`, with the test-only `NENO_TEST_HIDE_CAPABILITIES`; the Ping check is not covered.
