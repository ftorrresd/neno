//! Toasts: short notices in the window's corner that go away by
//! themselves. The Client asks when the next one expires, so an idle
//! window only wakes when something changes.

use std::time::Duration;

use neno_render::ui::{Toast, Toasts};

fn secs(s: u64) -> Duration {
    Duration::from_secs(s)
}

#[test]
fn toasts_expire_at_their_deadline_and_say_when_the_next_one_is_due() {
    let mut toasts = Toasts::new();
    toasts.show(Toast::new(1, "Copied 12 lines").expires_at(secs(4)));
    toasts.show(Toast::new(2, "Uploaded notes.txt").expires_at(secs(6)));
    toasts.show(Toast::new(3, "Uploading big.iso").with_progress(0.25));
    assert_eq!(toasts.next_deadline(), Some(secs(4)));

    assert!(!toasts.expire(secs(3)));
    assert!(toasts.expire(secs(4)));
    let ids: Vec<u64> = toasts.iter().map(|t| t.id).collect();
    assert_eq!(ids, [2, 3]);
    assert_eq!(toasts.next_deadline(), Some(secs(6)));
    toasts.expire(secs(10));
    assert_eq!(toasts.next_deadline(), None, "a Transfer's toast stays");
    assert_eq!(toasts.len(), 1);
}

#[test]
fn showing_a_toast_with_the_same_id_updates_it_in_place() {
    let mut toasts = Toasts::new();
    toasts.show(Toast::new(7, "Uploading big.iso").with_progress(0.1));
    toasts.show(Toast::new(8, "Copied"));
    toasts.show(Toast::new(7, "Uploading big.iso").with_progress(0.5));
    let ids: Vec<u64> = toasts.iter().map(|t| t.id).collect();
    assert_eq!(ids, [7, 8]);
    assert_eq!(toasts.iter().next().unwrap().progress, Some(0.5));
    assert!(toasts.dismiss(7));
    assert!(!toasts.dismiss(7));
}

#[test]
fn only_the_newest_few_are_shown() {
    let mut toasts = Toasts::new();
    for id in 0..6 {
        toasts.show(Toast::new(id, format!("toast {id}")));
    }
    let shown: Vec<u64> = toasts.visible().map(|t| t.id).collect();
    assert_eq!(shown, [3, 4, 5]);
}
