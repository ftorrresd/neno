//! Why something doesn't work on a Host: `neno-server doctor`'s findings,
//! through the bridge (`Diagnose`, capability `doctor`).
//!
//! The case the Client meets on its own is a Session that didn't survive a
//! logout. Its worker started from the SSH login of the Client that created
//! it, and some Hosts end a user's processes when a login ends
//! (systemd-logind's `KillUserProcesses=yes`, or a PAM module). neno can't
//! prevent that, so it explains it: [`logout_report`] (also
//! [`Bridge::logout_report`] and `HostSessions::logout_report`) finds the
//! Sessions Interrupted while their Host kept running and brings the
//! doctor's findings along. Show [`LogoutReport::causes`] to the user, with
//! [`Finding::explanation`]; when there are none, the doctor found no host
//! policy that explains it (someone stopped the Session, or the Host ran
//! out of memory).

use crate::bridge::{Bridge, BridgeError, SessionState, SessionSummary};

/// How bad a [`Finding`] is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[non_exhaustive]
pub enum Severity {
    /// Checked, and fine.
    Ok,
    /// Something neno works around, or that may cause trouble.
    Warning,
    /// Something that stops neno from working as it should.
    Error,
    /// A severity this Client doesn't know (from a newer `neno-server`).
    Unknown,
}

/// One thing `neno-server doctor` found on the Host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    /// Which check found it: `home`, `install`, `storage`, `runtime-dir`,
    /// `logout`, `pam` or `sessions` (later Releases may add more).
    pub check: String,
    /// How bad it is.
    pub severity: Severity,
    /// One line saying what was found.
    pub summary: String,
    /// What it means for neno, and what to do about it.
    pub explanation: String,
}

impl From<neno_proto::Finding> for Finding {
    fn from(finding: neno_proto::Finding) -> Finding {
        let severity = match finding.severity() {
            neno_proto::FindingSeverity::Ok => Severity::Ok,
            neno_proto::FindingSeverity::Warning => Severity::Warning,
            neno_proto::FindingSeverity::Error => Severity::Error,
            neno_proto::FindingSeverity::Unspecified => Severity::Unknown,
        };
        Finding {
            check: finding.check,
            severity,
            summary: finding.summary,
            explanation: finding.explanation,
        }
    }
}

/// The checks that find host policies ending processes at logout.
const LOGOUT_CHECKS: [&str; 2] = ["logout", "pam"];

/// Sessions that didn't survive while their Host kept running, and what
/// the doctor found on the Host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogoutReport {
    /// The Sessions, oldest first: Interrupted, and not by a reboot
    /// ([`crate::bridge::Interruption::host_kept_running`]).
    pub sessions: Vec<SessionSummary>,
    /// Everything `neno-server doctor` found on the Host.
    pub findings: Vec<Finding>,
}

impl LogoutReport {
    /// The findings that explain why: host policies that end processes at
    /// logout (the `logout` and `pam` checks), worst first. Empty when the
    /// doctor found none.
    pub fn causes(&self) -> impl Iterator<Item = &Finding> {
        let mut causes: Vec<&Finding> = self
            .findings
            .iter()
            .filter(|finding| {
                LOGOUT_CHECKS.contains(&finding.check.as_str())
                    && matches!(finding.severity, Severity::Warning | Severity::Error)
            })
            .collect();
        causes.sort_by_key(|finding| std::cmp::Reverse(finding.severity));
        causes.into_iter()
    }
}

/// Lists the Host's Sessions through `bridge` and, if any was Interrupted
/// while the Host kept running, asks the bridge what `neno-server doctor`
/// finds there. `None` if no Session was.
pub async fn logout_report(bridge: &Bridge) -> Result<Option<LogoutReport>, BridgeError> {
    let sessions: Vec<SessionSummary> = bridge
        .list_sessions()
        .await?
        .into_iter()
        .filter(|session| {
            session.state == SessionState::Interrupted
                && session
                    .interruption
                    .is_some_and(|interruption| interruption.host_kept_running())
        })
        .collect();
    if sessions.is_empty() {
        return Ok(None);
    }
    let findings = bridge.diagnose().await?;
    Ok(Some(LogoutReport { sessions, findings }))
}
