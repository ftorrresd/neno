//! Which of two Releases is newer: the order Update decisions, floors and
//! clean-up rely on (ADR 0009).

use std::cmp::Ordering;

use neno_proto::release::{compare, newest};

/// Asserts that every ID is older than the next.
fn ascending(ids: &[&str]) {
    for pair in ids.windows(2) {
        assert_eq!(
            compare(pair[0], pair[1]),
            Ordering::Less,
            "{} should be older than {}",
            pair[0],
            pair[1]
        );
        assert_eq!(compare(pair[1], pair[0]), Ordering::Greater);
    }
}

#[test]
fn versions_compare_by_number_not_by_text() {
    ascending(&[
        "0.1.0", "0.1.1", "0.2.0", "0.9.0", "0.10.0", "1.0.0", "10.0.0",
    ]);
}

#[test]
fn pre_releases_follow_semantic_versioning() {
    // The example from semver.org, section 11.
    ascending(&[
        "1.0.0-alpha",
        "1.0.0-alpha.1",
        "1.0.0-alpha.beta",
        "1.0.0-beta",
        "1.0.0-beta.2",
        "1.0.0-beta.11",
        "1.0.0-rc.1",
        "1.0.0",
    ]);
}

#[test]
fn development_builds_come_before_their_release() {
    // `0.0.1-0` is the oldest build of 0.0.1 (the Client's floor); the compatibility
    // matrix's test Releases sit between it and the default development build.
    ascending(&[
        "0.0.0",
        "0.0.1-0",
        "0.0.1-0.older",
        "0.0.1-0.tagged",
        "0.0.1-dev",
        "0.0.1",
        "0.0.2-dev",
        "0.1.0-0",
    ]);
}

#[test]
fn different_releases_are_never_equal() {
    // Build metadata doesn't count for precedence, but two IDs that differ
    // are two Releases, so the order is still total.
    assert_ne!(compare("0.1.0+a", "0.1.0+b"), Ordering::Equal);
    assert_eq!(
        compare("0.1.0+a", "0.1.0+b"),
        compare("0.1.0+b", "0.1.0+a").reverse()
    );
    ascending(&["0.1.0-dev", "0.1.0+a", "0.1.1"]);
    ascending(&["0.1.0-dev", "0.1.0+b", "0.1.1"]);
    assert_eq!(compare("0.1.0", "0.1.0"), Ordering::Equal);
}

#[test]
fn a_leading_v_and_short_versions_are_read_as_versions() {
    ascending(&["v0.1.0", "0.2", "v1"]);
}

#[test]
fn ids_that_are_not_versions_are_older_than_every_version() {
    ascending(&["custom", "nightly", "0.0.0-0"]);
}

#[test]
fn newest_picks_the_greatest() {
    assert_eq!(
        newest(["0.9.0", "0.10.0", "0.1.0-dev", "0.10.0-rc.1"]),
        Some("0.10.0")
    );
    assert_eq!(newest(std::iter::empty::<&str>()), None);
}
