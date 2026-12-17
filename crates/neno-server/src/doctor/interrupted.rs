//! `sessions`: Sessions on this machine that are Interrupted although the
//! Host kept running. A reboot Interrupts Sessions as designed; a worker
//! that stops while the Host runs on was stopped by someone, or by a
//! policy that ends processes at logout (see [`super::logout`]).

use super::Finding;
use crate::layout::Layout;
use crate::sessions::{self, Interruption, SessionSummary};

pub(super) fn check(layout: &Layout) -> Vec<Finding> {
    let sessions = match sessions::list_sessions(layout) {
        Ok(sessions) => sessions,
        Err(error) => {
            return vec![Finding::warning(
                "sessions",
                format!("can't list this machine's Sessions: {error}"),
            )];
        }
    };
    let findings: Vec<Finding> = sessions
        .iter()
        .filter_map(|session| match session.interruption? {
            Interruption::Reboot => None,
            Interruption::Stopped { at } => Some(
                Finding::warning(
                    "sessions",
                    format!(
                        "{} was stopped at {} while this Host kept running",
                        label(session),
                        utc(at)
                    ),
                )
                .explained(
                    "Its worker got SIGTERM, but the Host didn't reboot: something ended \
                     your processes. At a logout, that is systemd-logind's \
                     KillUserProcesses or a PAM module (see the logout and pam findings); \
                     otherwise someone stopped it. Attaching the Session Recovers its \
                     screen in a fresh shell; the programs that ran in it are gone.",
                ),
            ),
            Interruption::Killed => Some(
                Finding::warning(
                    "sessions",
                    format!(
                        "{}'s worker was killed while this Host kept running",
                        label(session)
                    ),
                )
                .explained(
                    "It ended without a word (SIGKILL, running out of memory, or a crash), \
                     and the Host didn't reboot. A policy that ends processes at logout \
                     can do this too (see the logout and pam findings). Attaching the \
                     Session Recovers its screen in a fresh shell; the programs that ran \
                     in it are gone.",
                ),
            ),
        })
        .collect();
    if findings.is_empty() {
        vec![Finding::ok(
            "sessions",
            "no Session stopped while this Host kept running",
        )]
    } else {
        findings
    }
}

/// `Session 0123…` or `Session "build" (0123…)`.
fn label(session: &SessionSummary) -> String {
    match &session.name {
        Some(name) => format!("Session {name:?} ({})", session.session_id),
        None => format!("Session {}", session.session_id),
    }
}

/// `2026-12-17 14:03 UTC`.
fn utc(epoch_seconds: u64) -> String {
    let days = (epoch_seconds / 86_400) as i64;
    let seconds = epoch_seconds % 86_400;
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02} UTC",
        seconds / 3600,
        seconds % 3600 / 60
    )
}

#[cfg(test)]
mod tests {
    use super::utc;

    #[test]
    fn times_are_shown_in_utc() {
        assert_eq!(utc(0), "1970-01-01 00:00 UTC");
        // `date -u -d @1797517380`.
        assert_eq!(utc(1_797_517_380), "2026-12-17 14:23 UTC");
        assert_eq!(utc(951_782_400), "2000-02-29 00:00 UTC");
    }
}
