//! Which of two Releases is newer.
//!
//! A Host can have several `neno-server` Releases installed side by side
//! (ADR 0009). A Client compares their IDs with its own to decide whether
//! to offer an Update, whether a Release is below the oldest one it
//! supports, and whether a Session needs a newer neno; a bridge compares
//! them to find Releases old enough to delete. Both sides use this order.
//!
//! Release IDs are read as [semantic versions](https://semver.org):
//! `MAJOR.MINOR.PATCH`, then an optional `-pre.release` part and an
//! optional `+build` part. Numbers compare as numbers, a pre-release is
//! older than its release (`0.0.1-dev` < `0.0.1`), and pre-release parts
//! compare as semver says (numeric parts as numbers and before words, words
//! by ASCII, a longer list after its prefix). A leading `v` is allowed, and
//! missing minor or patch numbers count as 0. Build metadata doesn't change
//! precedence, but two different IDs are two different Releases, so IDs of
//! equal precedence are ordered by their text: the order is total, and
//! only an ID compares equal to itself. An ID that isn't a version at all
//! is older than every version.

use std::cmp::Ordering;

/// Whether `id` can be a Release ID, and so a directory name on a Host:
/// 1-64 characters from `[A-Za-z0-9._+-]`, not starting with `.` (the rule
/// `neno-server`'s build applies too).
pub fn is_release_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && !id.starts_with('.')
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
}

/// Compares two Release IDs: `Less` when `a` is the older Release.
pub fn compare(a: &str, b: &str) -> Ordering {
    match (Version::parse(a), Version::parse(b)) {
        (Some(va), Some(vb)) => va.precedence(&vb),
        (Some(_), None) => Ordering::Greater,
        (None, Some(_)) => Ordering::Less,
        (None, None) => Ordering::Equal,
    }
    .then_with(|| a.cmp(b))
}

/// The newest of some Release IDs.
pub fn newest<'a>(ids: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    ids.into_iter().max_by(|a, b| compare(a, b))
}

/// A Release ID read as a version.
struct Version<'a> {
    core: Vec<&'a str>,
    pre: Vec<&'a str>,
}

impl<'a> Version<'a> {
    fn parse(id: &'a str) -> Option<Version<'a>> {
        let id = id.strip_prefix('v').unwrap_or(id);
        let id = id.split_once('+').map_or(id, |(version, _build)| version);
        let (core, pre) = match id.split_once('-') {
            Some((core, pre)) => (core, pre.split('.').collect()),
            None => (id, Vec::new()),
        };
        let core: Vec<&str> = core.split('.').collect();
        let numeric = |part: &&str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
        if !core.iter().all(numeric) {
            return None;
        }
        Some(Version { core, pre })
    }

    fn precedence(&self, other: &Version) -> Ordering {
        let len = self.core.len().max(other.core.len());
        for i in 0..len {
            let a = self.core.get(i).copied().unwrap_or("0");
            let b = other.core.get(i).copied().unwrap_or("0");
            match compare_numbers(a, b) {
                Ordering::Equal => {}
                unequal => return unequal,
            }
        }
        match (self.pre.is_empty(), other.pre.is_empty()) {
            (true, true) => Ordering::Equal,
            (true, false) => Ordering::Greater,
            (false, true) => Ordering::Less,
            (false, false) => {
                for (a, b) in self.pre.iter().zip(&other.pre) {
                    match compare_identifiers(a, b) {
                        Ordering::Equal => {}
                        unequal => return unequal,
                    }
                }
                self.pre.len().cmp(&other.pre.len())
            }
        }
    }
}

/// Compares two strings of digits as numbers, however long.
fn compare_numbers(a: &str, b: &str) -> Ordering {
    let a = a.trim_start_matches('0');
    let b = b.trim_start_matches('0');
    a.len().cmp(&b.len()).then_with(|| a.cmp(b))
}

/// Compares two pre-release identifiers: numbers as numbers, numbers
/// before words, words by ASCII.
fn compare_identifiers(a: &str, b: &str) -> Ordering {
    let number = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    match (number(a), number(b)) {
        (true, true) => compare_numbers(a, b),
        (true, false) => Ordering::Less,
        (false, true) => Ordering::Greater,
        (false, false) => a.cmp(b),
    }
}
