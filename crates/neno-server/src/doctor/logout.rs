//! `logout` and `pam`: host policies that end a user's processes when a
//! login ends. A Session's worker is started from the SSH login of the
//! Client that created it, so such a policy ends the Session's programs
//! when that login ends. neno can't prevent it (spec, "Out of Scope"); it
//! says so.
//!
//! - `logout`: systemd-logind's `KillUserProcesses=`, `KillOnlyUsers=` and
//!   `KillExcludeUsers=` (logind.conf(5)), as `loginctl` reports them, or
//!   else as logind's configuration files set them. Only where systemd
//!   runs, and only for logins that go through `pam_systemd`.
//! - `pam`: session modules in sshd's PAM stack known to end processes:
//!   `pam_exec` running a program at the end of a login (some sites kill
//!   leftovers with it), and Slurm's `pam_slurm_adopt`.

use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use super::{Context, Finding};

/// How long `loginctl` may take to answer.
const LOGINCTL_TIMEOUT: Duration = Duration::from_secs(3);

pub(super) fn check(context: &Context) -> Vec<Finding> {
    let user = context
        .user
        .clone()
        .or_else(|| user_name(Path::new("/"), context.uid));
    check_at(Path::new("/"), user.as_deref(), loginctl)
}

/// The checks against the system files under `root` (`/` but in tests),
/// asking `query` for logind's settings first.
fn check_at(
    root: &Path,
    user: Option<&str>,
    query: impl FnOnce() -> Option<Settings>,
) -> Vec<Finding> {
    let pam = SessionModules::of_sshd(root);
    let mut findings = vec![logind(root, user, &pam, query)];
    findings.extend(pam_findings(&pam));
    findings
}

/// logind's settings about ending processes at logout.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Settings {
    /// `KillUserProcesses=`, if known.
    kill_user_processes: Option<bool>,
    /// `KillOnlyUsers=`.
    kill_only_users: Vec<String>,
    /// `KillExcludeUsers=`; `None` if never set (root is excluded then).
    kill_exclude_users: Option<Vec<String>>,
    /// Where the deciding `KillUserProcesses=` came from.
    source: String,
}

fn logind(
    root: &Path,
    user: Option<&str>,
    pam: &SessionModules,
    query: impl FnOnce() -> Option<Settings>,
) -> Finding {
    // sd_booted(): systemd is the init system.
    if !root.join("run/systemd/system").is_dir() {
        return Finding::ok(
            "logout",
            "systemd isn't running here, so logind doesn't end processes at logout",
        );
    }
    let settings = query().unwrap_or_else(|| from_files(root));
    let Some(user) = user else {
        return Finding::warning("logout", "can't tell who you are, so logind wasn't checked")
            .explained("Neither USER nor LOGNAME is set, and your user ID isn't in /etc/passwd.");
    };
    let excluded = match &settings.kill_exclude_users {
        Some(users) if !users.is_empty() => users.iter().any(|name| name == user),
        _ => user == "root",
    };
    let (killed, why) = if excluded {
        (false, "you're listed in KillExcludeUsers=".to_owned())
    } else if !settings.kill_only_users.is_empty() {
        let listed = settings.kill_only_users.iter().any(|name| name == user);
        let why = if listed {
            "you're listed in KillOnlyUsers="
        } else {
            "KillOnlyUsers= doesn't list you"
        };
        (listed, why.to_owned())
    } else {
        match settings.kill_user_processes {
            Some(kill) => (
                kill,
                format!(
                    "KillUserProcesses={}{}",
                    if kill { "yes" } else { "no" },
                    settings.source
                ),
            ),
            None => (
                false,
                "KillUserProcesses= isn't set; most distributions default it to no".to_owned(),
            ),
        }
    };
    if !killed {
        return Finding::ok(
            "logout",
            format!("systemd-logind leaves your processes running after logout ({why})"),
        );
    }
    let advice = "Ask the Host's administrator to set KillUserProcesses=no in \
                  /etc/systemd/logind.conf, or to add you to KillExcludeUsers=. Turning \
                  on lingering (loginctl enable-linger) doesn't prevent it.";
    if pam.read && !pam.has("pam_systemd.so") {
        return Finding::warning(
            "logout",
            format!("systemd-logind ends processes at logout ({why})"),
        )
        .explained(format!(
            "It ends the processes of logins that go through pam_systemd, and SSH logins \
             here don't (it isn't in sshd's PAM session stack), so it shouldn't touch \
             Sessions started over SSH. If Sessions still don't survive a logout, this is \
             a likely reason. {advice}"
        ));
    }
    Finding::error(
        "logout",
        format!("systemd-logind ends your processes when you log out ({why})"),
    )
    .explained(format!(
        "A Session's programs belong to the SSH login that started the Session, so when \
         that login ends (neno closes, or the network drops) logind stops them. neno \
         keeps the Session's screen and Recovers it in a fresh shell, but the programs \
         that were running are gone. {advice}"
    ))
}

/// Asks logind itself: `loginctl show-session` without a session shows
/// the manager's properties.
fn loginctl() -> Option<Settings> {
    let mut child = ["/usr/bin/loginctl", "/bin/loginctl"]
        .into_iter()
        .find(|path| Path::new(path).exists())
        .map(Command::new)?
        .args([
            "--no-pager",
            "--no-ask-password",
            "show-session",
            "--property=KillUserProcesses",
            "--property=KillOnlyUsers",
            "--property=KillExcludeUsers",
        ])
        .env("LC_ALL", "C")
        // Never the bridge's stdin: that carries the Client's frames.
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + LOGINCTL_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    let mut output = String::new();
    child.stdout.take()?.read_to_string(&mut output).ok()?;
    if !status.success() {
        return None;
    }
    let mut settings = Settings {
        source: ", as logind reports".to_owned(),
        ..Settings::default()
    };
    for line in output.lines() {
        match line.split_once('=') {
            Some(("KillUserProcesses", value)) => settings.kill_user_processes = boolean(value),
            Some(("KillOnlyUsers", value)) => settings.kill_only_users = words(value),
            Some(("KillExcludeUsers", value)) => {
                settings.kill_exclude_users = Some(words(value));
            }
            _ => {}
        }
    }
    settings.kill_user_processes.is_some().then_some(settings)
}

/// The main configuration files, best first: the first that exists is
/// read (systemd 254 and later fall back to the vendor's copy).
const MAIN_FILES: [&str; 4] = [
    "etc/systemd/logind.conf",
    "run/systemd/logind.conf",
    "usr/local/lib/systemd/logind.conf",
    "usr/lib/systemd/logind.conf",
];

/// Drop-in directories, best first: a file name in an earlier one hides
/// the same name in later ones.
const DROP_IN_DIRS: [&str; 4] = [
    "etc/systemd/logind.conf.d",
    "run/systemd/logind.conf.d",
    "usr/local/lib/systemd/logind.conf.d",
    "usr/lib/systemd/logind.conf.d",
];

/// logind's settings as its configuration files make them: the main file,
/// then drop-ins in file-name order. A commented-out
/// `#KillUserProcesses=` in the main file shows the built-in default.
fn from_files(root: &Path) -> Settings {
    let mut settings = Settings::default();
    let main = MAIN_FILES
        .iter()
        .map(|file| root.join(file))
        .find(|path| path.is_file());
    let mut drop_ins: BTreeMap<String, PathBuf> = BTreeMap::new();
    for dir in DROP_IN_DIRS.iter().rev() {
        let Ok(entries) = fs::read_dir(root.join(dir)) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.ends_with(".conf") {
                drop_ins.insert(name, entry.path());
            }
        }
    }
    if let Some(main) = &main {
        let text = fs::read_to_string(main).unwrap_or_default();
        for line in text.lines() {
            if let Some(("KillUserProcesses", value)) = line
                .trim()
                .strip_prefix('#')
                .and_then(|line| line.trim().split_once('='))
            {
                settings.kill_user_processes = boolean(value);
                settings.source = ", the default".to_owned();
            }
        }
    }
    for path in main.iter().chain(drop_ins.values()) {
        let text = fs::read_to_string(path).unwrap_or_default();
        let shown = Path::new("/").join(path.strip_prefix(root).unwrap_or(path));
        let mut in_login = false;
        for line in text.lines().map(str::trim) {
            if line.starts_with('[') {
                in_login = line == "[Login]";
                continue;
            }
            if !in_login || line.starts_with('#') || line.starts_with(';') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            match key.trim() {
                "KillUserProcesses" => {
                    if let Some(kill) = boolean(value) {
                        settings.kill_user_processes = Some(kill);
                        settings.source = format!(" in {}", shown.display());
                    }
                }
                // Lists grow with each assignment; an empty one empties them.
                "KillOnlyUsers" => extend(&mut settings.kill_only_users, value),
                "KillExcludeUsers" => {
                    extend(
                        settings.kill_exclude_users.get_or_insert_with(Vec::new),
                        value,
                    );
                }
                _ => {}
            }
        }
    }
    settings
}

fn extend(list: &mut Vec<String>, value: &str) {
    let value = words(value);
    if value.is_empty() {
        list.clear();
    } else {
        list.extend(value);
    }
}

fn words(value: &str) -> Vec<String> {
    value.split_whitespace().map(str::to_owned).collect()
}

/// systemd's booleans.
fn boolean(value: &str) -> Option<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "yes" | "true" | "on" | "1" | "y" | "t" => Some(true),
        "no" | "false" | "off" | "0" | "n" | "f" => Some(false),
        _ => None,
    }
}

/// The name of user `uid` in `/etc/passwd` (users from a directory service
/// aren't there; `USER` names them).
fn user_name(root: &Path, uid: u32) -> Option<String> {
    let passwd = fs::read_to_string(root.join("etc/passwd")).ok()?;
    passwd.lines().find_map(|line| {
        let mut fields = line.split(':');
        let name = fields.next()?;
        (fields.nth(1)?.parse::<u32>().ok()? == uid).then(|| name.to_owned())
    })
}

/// One `session` line of a PAM stack.
#[derive(Clone, Debug, PartialEq, Eq)]
struct SessionModule {
    /// The file and line it is on, as `/etc/pam.d/sshd:12`.
    place: String,
    /// The module's file name, such as `pam_exec.so`.
    module: String,
    /// Its arguments.
    args: Vec<String>,
}

/// sshd's PAM session stack, includes followed.
#[derive(Debug, Default)]
struct SessionModules {
    /// Whether sshd's PAM configuration was found and read.
    read: bool,
    modules: Vec<SessionModule>,
}

impl SessionModules {
    fn of_sshd(root: &Path) -> SessionModules {
        let mut modules = SessionModules::default();
        modules.read = modules.add(root, "sshd", 0);
        modules
    }

    fn has(&self, module: &str) -> bool {
        self.modules.iter().any(|found| found.module == module)
    }

    /// Adds the session lines of service `name`, following `include`,
    /// `substack` and `@include`. Returns whether the file was found.
    fn add(&mut self, root: &Path, name: &str, depth: usize) -> bool {
        // Stop include loops; real stacks are a few levels deep.
        if depth > 8 || name.contains('/') {
            return false;
        }
        let file = ["etc/pam.d", "usr/lib/pam.d", "usr/etc/pam.d"]
            .iter()
            .map(|dir| root.join(dir).join(name))
            .find(|path| path.is_file());
        let Some(file) = file else {
            return false;
        };
        let text = fs::read_to_string(&file).unwrap_or_default();
        let shown = Path::new("/").join(file.strip_prefix(root).unwrap_or(&file));
        let mut logical = String::new();
        let mut first_line = None;
        for (number, line) in text.lines().enumerate() {
            let first = *first_line.get_or_insert(number + 1);
            // A backslash at the end continues the line.
            if let Some(start) = line.strip_suffix('\\') {
                logical.push_str(start);
                logical.push(' ');
                continue;
            }
            logical.push_str(line);
            first_line = None;
            let line = std::mem::take(&mut logical);
            let line = line.split('#').next().unwrap_or_default();
            let place = format!("{}:{first}", shown.display());
            self.add_line(root, line, place, depth);
        }
        true
    }

    fn add_line(&mut self, root: &Path, line: &str, place: String, depth: usize) {
        let mut tokens = tokens(line).into_iter();
        let Some(kind) = tokens.next() else { return };
        if kind == "@include" {
            if let Some(name) = tokens.next() {
                self.add(root, &name, depth + 1);
            }
            return;
        }
        if !kind.trim_start_matches('-').eq_ignore_ascii_case("session") {
            return;
        }
        let Some(control) = tokens.next() else { return };
        let Some(module) = tokens.next() else { return };
        if matches!(control.as_str(), "include" | "substack") {
            self.add(root, &module, depth + 1);
            return;
        }
        let module = Path::new(&module)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or(module);
        self.modules.push(SessionModule {
            place,
            module,
            args: tokens.collect(),
        });
    }
}

/// A PAM line's tokens: whitespace separates them, except inside `[...]`.
fn tokens(line: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut token = String::new();
    let mut depth = 0usize;
    for c in line.chars() {
        match c {
            '[' => {
                depth += 1;
                token.push(c);
            }
            ']' => {
                depth = depth.saturating_sub(1);
                token.push(c);
            }
            c if c.is_whitespace() && depth == 0 => {
                if !token.is_empty() {
                    tokens.push(std::mem::take(&mut token));
                }
            }
            c => token.push(c),
        }
    }
    if !token.is_empty() {
        tokens.push(token);
    }
    tokens
}

fn pam_findings(pam: &SessionModules) -> Vec<Finding> {
    let mut findings = Vec::new();
    for module in &pam.modules {
        match module.module.as_str() {
            "pam_exec.so" => {
                // `type=open_session` runs it only when a login starts.
                let at_open_only = module.args.iter().any(|arg| arg == "type=open_session");
                if at_open_only {
                    continue;
                }
                let program = module
                    .args
                    .iter()
                    .find(|arg| arg.starts_with('/'))
                    .map_or("a program", String::as_str);
                findings.push(
                    Finding::warning(
                        "pam",
                        format!("PAM runs {program} when SSH logins end ({})", module.place),
                    )
                    .explained(
                        "pam_exec runs a program as logins start and end. Some Hosts use it \
                         to end a user's leftover processes; if this one does, a Session's \
                         programs end when the SSH login that started the Session ends. Ask \
                         the Host's administrator what it does.",
                    ),
                );
            }
            "pam_slurm_adopt.so" => findings.push(
                Finding::warning(
                    "pam",
                    format!(
                        "SSH logins here join one of your Slurm jobs ({})",
                        module.place
                    ),
                )
                .explained(
                    "On this cluster node, whatever an SSH login starts belongs to a running \
                     Slurm job and ends with it, Sessions included. Use neno on a machine \
                     outside Slurm, or keep the job running for as long as you need its \
                     Sessions.",
                ),
            ),
            _ => {}
        }
    }
    if findings.is_empty() {
        findings.push(Finding::ok(
            "pam",
            if pam.read {
                "sshd's PAM session modules don't end processes at logout"
            } else {
                "no PAM configuration for sshd here"
            },
        ));
    }
    findings
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doctor::Severity;

    /// A fake system root under the temporary directory.
    struct Root(PathBuf);

    impl Root {
        fn new(name: &str) -> Root {
            let root =
                std::env::temp_dir().join(format!("neno-doctor-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            fs::create_dir_all(root.join("run/systemd/system")).unwrap();
            Root(root)
        }

        fn write(&self, path: &str, text: &str) -> &Root {
            let path = self.0.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
            self
        }

        fn check(&self, user: &str) -> Vec<Finding> {
            check_at(&self.0, Some(user), || None)
        }
    }

    impl Drop for Root {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn logout(findings: &[Finding]) -> &Finding {
        findings.iter().find(|f| f.check == "logout").unwrap()
    }

    const SSHD_WITH_SYSTEMD: &str = "session include system-auth\n";
    const SYSTEM_AUTH: &str = "-session optional pam_systemd.so\nsession required pam_unix.so\n";

    #[test]
    fn a_drop_in_that_kills_user_processes_wins_over_the_main_file() {
        let root = Root::new("drop-in");
        root.write("etc/pam.d/sshd", SSHD_WITH_SYSTEMD)
            .write("etc/pam.d/system-auth", SYSTEM_AUTH)
            .write(
                "etc/systemd/logind.conf",
                "[Login]\n#KillUserProcesses=no\n",
            )
            .write(
                "usr/lib/systemd/logind.conf.d/10-site.conf",
                "[Login]\nKillUserProcesses=yes\n",
            );

        let findings = root.check("alice");

        let logout = logout(&findings);
        assert_eq!(logout.severity, Severity::Error, "{logout:?}");
        assert!(
            logout
                .summary
                .contains("KillUserProcesses=yes in /usr/lib/systemd/logind.conf.d/10-site.conf"),
            "{logout:?}"
        );
    }

    #[test]
    fn a_drop_in_in_etc_hides_the_vendors_file_of_the_same_name() {
        let root = Root::new("hide");
        root.write("etc/pam.d/sshd", SSHD_WITH_SYSTEMD)
            .write("etc/pam.d/system-auth", SYSTEM_AUTH)
            .write(
                "usr/lib/systemd/logind.conf.d/10-site.conf",
                "[Login]\nKillUserProcesses=yes\n",
            )
            .write("etc/systemd/logind.conf.d/10-site.conf", "[Login]\n");

        let findings = root.check("alice");

        assert_eq!(logout(&findings).severity, Severity::Ok);
    }

    #[test]
    fn excluded_users_and_users_not_in_kill_only_users_keep_their_processes() {
        let root = Root::new("lists");
        root.write("etc/pam.d/sshd", SSHD_WITH_SYSTEMD)
            .write("etc/pam.d/system-auth", SYSTEM_AUTH)
            .write(
                "etc/systemd/logind.conf",
                "[Login]\nKillUserProcesses=yes\nKillExcludeUsers=root bob\nKillOnlyUsers=carol\n",
            );

        assert_eq!(logout(&root.check("bob")).severity, Severity::Ok);
        assert_eq!(logout(&root.check("alice")).severity, Severity::Ok);
        assert_eq!(logout(&root.check("carol")).severity, Severity::Error);
    }

    #[test]
    fn without_systemd_nothing_is_killed() {
        let root = Root::new("no-systemd");
        fs::remove_dir_all(root.0.join("run/systemd")).unwrap();
        root.write(
            "etc/systemd/logind.conf",
            "[Login]\nKillUserProcesses=yes\n",
        );

        let logout = logout(&root.check("alice")).clone();

        assert_eq!(logout.severity, Severity::Ok);
        assert!(logout.summary.contains("systemd isn't running"));
    }

    #[test]
    fn ssh_logins_without_pam_systemd_make_it_a_warning() {
        let root = Root::new("no-pam-systemd");
        root.write("etc/pam.d/sshd", "session required pam_unix.so\n")
            .write(
                "etc/systemd/logind.conf",
                "[Login]\nKillUserProcesses=yes\n",
            );

        assert_eq!(logout(&root.check("alice")).severity, Severity::Warning);
    }

    #[test]
    fn pam_exec_at_logout_is_found_through_debian_includes() {
        let root = Root::new("pam-exec");
        root.write(
            "etc/pam.d/sshd",
            "@include common-session\nsession [success=ok default=bad] pam_selinux.so open\n",
        )
        .write(
            "etc/pam.d/common-session",
            "session optional pam_exec.so type=open_session /usr/bin/log-login\n\
             session optional pam_exec.so quiet /usr/local/sbin/reap \\\n  --all # cleanup\n",
        );

        let findings = root.check("alice");

        let pam: Vec<_> = findings.iter().filter(|f| f.check == "pam").collect();
        assert_eq!(pam.len(), 1, "{pam:?}");
        assert_eq!(pam[0].severity, Severity::Warning);
        assert!(
            pam[0]
                .summary
                .contains("/usr/local/sbin/reap when SSH logins end (/etc/pam.d/common-session:2)"),
            "{:?}",
            pam[0]
        );
    }
}
