//! Container Hosts for tests: images of the distributions neno supports,
//! each running sshd for an unprivileged test account, with no outbound
//! internet.
//!
//! Image definitions live in `tests/hosts/<distro>/Containerfile`, plus the
//! shared files in `tests/hosts/common/`. An image is tagged
//! `localhost/neno-host-<distro>:<hash of its definition>`, so every
//! worktree on a machine reuses it, and editing a definition builds a new one.
//!
//! A running [`Host`] sits on the internal podman network `neno-hosts`, which
//! has no route out, and publishes its sshd port on `127.0.0.1`.
//!
//! Container tests run only when `NENO_CONTAINER_TESTS=1` (see [`enabled`]).

use std::fs;
use std::io::{self, Read};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::thread;
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

/// The unprivileged account on every Host. Its password equals its name.
pub const TEST_USER: &str = "neno-test";

/// The test account's password.
pub const TEST_PASSWORD: &str = "neno-test";

/// The internal podman network Hosts run on.
pub const NETWORK: &str = "neno-hosts";

/// Whether container tests should run (`NENO_CONTAINER_TESTS=1`).
pub fn enabled() -> bool {
    std::env::var("NENO_CONTAINER_TESTS").is_ok_and(|v| v == "1")
}

/// The static `neno-server` to install on Hosts, from `NENO_SERVER_BIN`.
/// `cargo xtask build-server` builds one; `cargo xtask ci hosts` sets this.
pub fn server_bin() -> PathBuf {
    match std::env::var_os("NENO_SERVER_BIN") {
        Some(path) => PathBuf::from(path),
        None => panic!("set NENO_SERVER_BIN to a static neno-server (cargo xtask build-server)"),
    }
}

/// An older `neno-server` Release, from `NENO_OLDER_SERVER_BIN`, for tests
/// of Releases side by side: this tree built as another Release (`cargo
/// xtask build-server --release-id 0.0.1-0.older`) or one built from a
/// release tag; `cargo xtask ci compat` sets it for each in its matrix.
pub fn older_server_bin() -> PathBuf {
    match std::env::var_os("NENO_OLDER_SERVER_BIN") {
        Some(path) => PathBuf::from(path),
        None => panic!(
            "set NENO_OLDER_SERVER_BIN to a static neno-server with an older Release ID \
             (cargo xtask build-server --release-id 0.0.1-0.older)"
        ),
    }
}

/// A distribution neno-server is tested on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Distro {
    /// AlmaLinux 8 (RHEL 8, glibc 2.28).
    AlmaLinux8,
    /// AlmaLinux 9 (RHEL 9, glibc 2.34).
    AlmaLinux9,
    /// Ubuntu 20.04 (glibc 2.31).
    Ubuntu2004,
    /// Ubuntu 24.04 (glibc 2.39).
    Ubuntu2404,
    /// Debian 11 (glibc 2.31).
    Debian11,
    /// CentOS 7 (glibc 2.17), best effort.
    CentOS7,
}

impl Distro {
    /// Every tested distribution.
    pub const ALL: [Distro; 6] = [
        Distro::AlmaLinux8,
        Distro::AlmaLinux9,
        Distro::Ubuntu2004,
        Distro::Ubuntu2404,
        Distro::Debian11,
        Distro::CentOS7,
    ];

    /// The name of its directory under `tests/hosts/`.
    pub fn name(self) -> &'static str {
        match self {
            Distro::AlmaLinux8 => "almalinux-8",
            Distro::AlmaLinux9 => "almalinux-9",
            Distro::Ubuntu2004 => "ubuntu-20.04",
            Distro::Ubuntu2404 => "ubuntu-24.04",
            Distro::Debian11 => "debian-11",
            Distro::CentOS7 => "centos-7",
        }
    }

    /// The distribution with this name.
    pub fn from_name(name: &str) -> Option<Distro> {
        Distro::ALL.into_iter().find(|d| d.name() == name)
    }
}

/// How many times a Host image build is tried.
const BUILD_TRIES: u64 = 3;

/// Returns the image reference for `distro`, building the image if this
/// machine doesn't have it yet.
pub fn ensure_image(distro: Distro) -> io::Result<String> {
    let hosts = hosts_dir();
    let reference = format!(
        "localhost/neno-host-{}:{}",
        distro.name(),
        definition_hash(&hosts, distro)?
    );
    if podman(&["image", "exists", &reference])?.status.success() {
        return Ok(reference);
    }
    let containerfile = hosts.join(distro.name()).join("Containerfile");
    // A build downloads packages and archives: a network hiccup (a TLS
    // handshake timeout on GitHub's runners, say) fails it. The layers
    // built so far are cached, so another try starts where it stopped.
    let mut tries = 0;
    loop {
        tries += 1;
        let status = Command::new("podman")
            .arg("build")
            .arg("--tag")
            .arg(&reference)
            .arg("--file")
            .arg(&containerfile)
            .arg(&hosts)
            .status()?;
        if status.success() {
            return Ok(reference);
        }
        if tries == BUILD_TRIES {
            return Err(io::Error::other(format!(
                "building {reference} failed {tries} times, last: {status}"
            )));
        }
        eprintln!("building {reference} failed ({status}); trying again");
        std::thread::sleep(std::time::Duration::from_secs(5 * tries));
    }
}

fn hosts_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/hosts")
}

/// Hashes the files that define an image: its own directory and `common/`.
fn definition_hash(hosts: &Path, distro: Distro) -> io::Result<String> {
    let mut files = Vec::new();
    for dir in [distro.name(), "common"] {
        for entry in fs::read_dir(hosts.join(dir))? {
            let path = entry?.path();
            if path.is_file() {
                files.push(path);
            }
        }
    }
    files.sort();
    let mut hasher = Sha256::new();
    for file in files {
        let relative = file.strip_prefix(hosts).unwrap_or(&file);
        hasher.update(relative.to_string_lossy().as_bytes());
        hasher.update([0]);
        hasher.update(fs::read(&file)?);
        hasher.update([0]);
    }
    Ok(hasher.finalize()[..8]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

/// How to start a [`Host`] differently from its image's defaults.
#[derive(Clone, Debug, Default)]
pub struct HostOptions {
    /// Extra `podman run` arguments, such as
    /// `["--tmpfs", "/home/neno-test:rw,noexec"]`.
    pub podman_args: Vec<String>,
    /// Shell commands run as root inside the container before sshd starts,
    /// such as editing `/etc/ssh/sshd_config`.
    pub root_setup: Option<String>,
    /// Extra sshd arguments, such as `["-o", "KbdInteractiveAuthentication=yes"]`.
    /// Options on sshd's command line override its configuration files.
    pub sshd_args: Vec<String>,
}

/// A running container Host. Dropping it removes the container.
pub struct Host {
    distro: Distro,
    id: String,
    ssh_addr: SocketAddr,
}

impl Host {
    /// Starts a Host of `distro`, building its image first if needed, and
    /// waits until its sshd answers.
    pub fn start(distro: Distro) -> io::Result<Host> {
        Host::start_with(distro, &HostOptions::default())
    }

    /// Like [`Host::start`], with extra container arguments, root setup
    /// commands and sshd arguments.
    pub fn start_with(distro: Distro, options: &HostOptions) -> io::Result<Host> {
        let image = ensure_image(distro)?;
        ensure_network()?;
        let mut args: Vec<&str> = vec![
            "run",
            "--detach",
            "--network",
            NETWORK,
            "--publish",
            "127.0.0.1::22",
            "--label",
            "neno-test-host",
        ];
        args.extend(options.podman_args.iter().map(String::as_str));
        args.push(&image);
        let script;
        if options.root_setup.is_some() || !options.sshd_args.is_empty() {
            // The image's own entry point, after the setup, with the options.
            script = format!(
                "{}\nmkdir -p /run/sshd && exec /usr/sbin/sshd -D -e -o LogLevel=VERBOSE \"$@\"",
                options.root_setup.as_deref().unwrap_or(":")
            );
            args.extend(["sh", "-c", &script, "sshd"]);
            args.extend(options.sshd_args.iter().map(String::as_str));
        }
        let id = run_publishing_a_port(&args)?;
        let mut host = Host {
            distro,
            id,
            ssh_addr: SocketAddr::from(([127, 0, 0, 1], 0)),
        };
        let port = checked_stdout(podman(&["port", &host.id, "22/tcp"])?, "podman port")?;
        host.ssh_addr = port
            .lines()
            .next()
            .and_then(|line| line.parse().ok())
            .ok_or_else(|| io::Error::other(format!("unexpected podman port output {port:?}")))?;
        host.catch_syslog();
        host.wait_for_sshd(Duration::from_secs(30))?;
        Ok(host)
    }

    /// Keeps what programs send to `/dev/log` (PAM modules log their reasons
    /// there, not to sshd's stderr) in `/run/neno-syslog`, for
    /// [`Host::diagnosis`]. Only where the image has a Python to listen with;
    /// nothing reads the file otherwise.
    fn catch_syslog(&self) {
        const LISTENER: &str = r#"import os, socket
try:
    os.unlink("/dev/log")
except OSError:
    pass
s = socket.socket(socket.AF_UNIX, socket.SOCK_DGRAM)
s.bind("/dev/log")
os.chmod("/dev/log", 0o666)
with open("/run/neno-syslog", "ab", 0) as f:
    while True:
        f.write(s.recv(65536).rstrip(b"\0\n") + b"\n")
"#;
        let script = "for py in python3 /usr/libexec/platform-python; do \
                if command -v \"$py\" >/dev/null; then exec \"$py\" -c \"$1\"; fi; done";
        let _ = podman(&[
            "exec", "--detach", "--user", "root", &self.id, "sh", "-c", script, "sh", LISTENER,
        ]);
    }

    /// The distribution it runs.
    pub fn distro(&self) -> Distro {
        self.distro
    }

    /// Where its sshd listens, on `127.0.0.1`.
    pub fn ssh_addr(&self) -> SocketAddr {
        self.ssh_addr
    }

    /// Its IP address on the Hosts' network ([`NETWORK`]), where other
    /// Hosts reach its sshd on port 22. This computer can't: the network
    /// is internal, so a Host there is reachable only through another
    /// Host, as a gateway.
    pub fn network_ip(&self) -> io::Result<String> {
        let format = format!("{{{{(index .NetworkSettings.Networks \"{NETWORK}\").IPAddress}}}}");
        let ip = checked_stdout(
            podman(&["inspect", "--format", &format, &self.id])?,
            "podman inspect",
        )?;
        match ip.trim() {
            "" => Err(io::Error::other("the Host has no address on its network")),
            ip => Ok(ip.to_owned()),
        }
    }

    /// Connects to sshd and returns the identification line it sends first,
    /// such as `SSH-2.0-OpenSSH_9.6p1 Ubuntu-3ubuntu13`.
    pub fn ssh_banner(&self) -> io::Result<String> {
        let mut stream = TcpStream::connect_timeout(&self.ssh_addr, Duration::from_secs(5))?;
        stream.set_read_timeout(Some(Duration::from_secs(5)))?;
        let mut banner = Vec::new();
        let mut byte = [0];
        while banner.len() < 255 {
            if stream.read(&mut byte)? == 0 {
                break;
            }
            if byte[0] == b'\n' {
                break;
            }
            banner.push(byte[0]);
        }
        Ok(String::from_utf8_lossy(&banner).trim_end().to_owned())
    }

    /// Runs `argv` in the container as `user`, from that user's home.
    pub fn exec(&self, user: &str, argv: &[&str]) -> io::Result<Output> {
        let home = if user == "root" {
            "/root".to_owned()
        } else {
            format!("/home/{user}")
        };
        let mut args = vec!["exec", "--user", user, "--workdir", &home, &self.id];
        args.extend_from_slice(argv);
        podman(&args)
    }

    /// Adds an OpenSSH public key line to `user`'s `~/.ssh/authorized_keys`.
    pub fn authorize_key(&self, user: &str, public_key: &str) -> io::Result<()> {
        let script = r#"set -e
home=$(getent passwd "$1" | cut -d: -f6)
mkdir -p "$home/.ssh"
printf '%s\n' "$2" >> "$home/.ssh/authorized_keys"
chown -R "$1:" "$home/.ssh"
chmod 700 "$home/.ssh"
chmod 600 "$home/.ssh/authorized_keys""#;
        let output = self.exec("root", &["sh", "-c", script, "sh", user, public_key])?;
        checked_stdout(output, "authorize_key")?;
        Ok(())
    }

    /// Copies a local file into the container at `path`, owned by `owner`
    /// with mode 0700.
    pub fn copy_in(&self, local: &Path, path: &str, owner: &str) -> io::Result<()> {
        let local = local
            .to_str()
            .ok_or_else(|| io::Error::other("non-UTF-8 path"))?;
        checked_stdout(
            podman(&["cp", local, &format!("{}:{path}", self.id)])?,
            "podman cp",
        )?;
        let setup = self.exec(
            "root",
            &[
                "sh",
                "-c",
                "chown \"$1:\" \"$2\" && chmod 0700 \"$2\"",
                "sh",
                owner,
                path,
            ],
        )?;
        checked_stdout(setup, "chown")?;
        Ok(())
    }

    /// Cuts the Host off the network, as a dropped link does: established
    /// connections go silent, and new ones are accepted on `ssh_addr` and
    /// closed at once. [`Host::restore_network`] undoes it.
    pub fn cut_network(&self) -> io::Result<()> {
        checked_stdout(
            podman(&["network", "disconnect", NETWORK, &self.id])?,
            "podman network disconnect",
        )
        .map(drop)
    }

    /// Puts the Host back on the network; `ssh_addr` stays the same.
    pub fn restore_network(&self) -> io::Result<()> {
        checked_stdout(
            podman(&["network", "connect", NETWORK, &self.id])?,
            "podman network connect",
        )
        .map(drop)
    }

    /// Freezes every process of the Host: connections go silent, and new
    /// ones are accepted but never answered. [`Host::unpause`] undoes it.
    pub fn pause(&self) -> io::Result<()> {
        checked_stdout(podman(&["pause", &self.id])?, "podman pause").map(drop)
    }

    /// Lets a paused Host run again.
    pub fn unpause(&self) -> io::Result<()> {
        checked_stdout(podman(&["unpause", &self.id])?, "podman unpause").map(drop)
    }

    /// The container's output so far: sshd's log (`sshd -D -e`, at
    /// `LogLevel VERBOSE`).
    pub fn logs(&self) -> io::Result<String> {
        let output = podman(&["logs", &self.id])?;
        Ok(format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ))
    }

    /// What decides whether sshd lets the test account in, as root in the
    /// Host sees it: sshd's capabilities, the user namespace, the account's
    /// shadow entry and the files PAM's account checks read.
    pub fn diagnosis(&self) -> io::Result<String> {
        const SCRIPT: &str = r#"
echo "sshd (pid 1):"; grep -E '^(Cap|NoNewPrivs|Seccomp)' /proc/1/status
echo "uid_map:"; cat /proc/self/uid_map
echo "today: $(( $(date +%s) / 86400 )) days since 1970 ($(date -u))"
echo "shadow entry (no hash):"; getent shadow neno-test | cut -d: -f1,3-
head -c0 /etc/shadow && echo "/etc/shadow: root reads it"
ls -ln /etc/shadow /etc/passwd /usr/sbin/unix_chkpwd /etc/nologin /run/nologin /var/run/nologin 2>&1
echo "selinux: $(ls -d /sys/fs/selinux 2>&1) $(grep -c selinux /proc/filesystems) in /proc/filesystems"
grep -E '^(passwd|shadow)' /etc/nsswitch.conf 2>&1
echo "account stack:"; grep -h '^account' /etc/pam.d/sshd /etc/pam.d/password-auth /etc/pam.d/common-account 2>/dev/null
echo "kernel: $(uname -r)"
echo "LSM label: pid 1 $(tr -d '\0' </proc/1/attr/current 2>&1), this shell $(tr -d '\0' </proc/self/attr/current 2>&1)"
# sshd's own account stack, as root but outside sshd, through su: its PAM
# file stands in for su's for a moment (su's own lets root through first).
cp /etc/pam.d/su /tmp/neno-su.pam 2>/dev/null
{ printf '#%%PAM-1.0\nauth sufficient pam_rootok.so\nsession required pam_permit.so\n'
  grep '^account' /etc/pam.d/sshd; } >/etc/pam.d/su
echo "sshd's account stack as root outside sshd: $(su -s /bin/sh -c 'echo ok' neno-test 2>&1)"
cp /tmp/neno-su.pam /etc/pam.d/su 2>/dev/null
echo "syslog (PAM's reasons):"; tail -n 40 /run/neno-syslog 2>&1
# sshd's processes while a connection waits after the banner exchange: the
# per-connection one (sshd-session on OpenSSH 9.8 and later) runs PAM.
if command -v bash >/dev/null; then
    bash -c '
exec 3<>/dev/tcp/127.0.0.1/22 || exit
printf "SSH-2.0-neno-diagnosis\r\n" >&3
sleep 2
for dir in /proc/[0-9]*; do
    case "$(cat "$dir/comm" 2>/dev/null)" in
    sshd*)
        echo "${dir#/proc/} $(tr "\0" " " <"$dir/cmdline") [$(tr -d "\0" <"$dir/attr/current" 2>&1)]"
        grep -E "^(Uid|Gid|CapEff|CapBnd|NoNewPrivs|Seccomp)" "$dir/status" | tr "\n\t" "  "
        echo
        ;;
    esac
done
exec 3>&-
' 2>&1
fi
"#;
        let output = podman(&["exec", "--user", "root", &self.id, "sh", "-c", SCRIPT])?;
        Ok(format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ))
    }

    fn wait_for_sshd(&self, timeout: Duration) -> io::Result<()> {
        let deadline = Instant::now() + timeout;
        loop {
            match self.ssh_banner() {
                Ok(banner) if banner.starts_with("SSH-") => return Ok(()),
                result if Instant::now() >= deadline => {
                    let logs = podman(&["logs", &self.id])
                        .map(|o| String::from_utf8_lossy(&o.stderr).into_owned());
                    return Err(io::Error::other(format!(
                        "sshd on {} did not answer: {result:?}; logs: {logs:?}",
                        self.distro.name()
                    )));
                }
                _ => thread::sleep(Duration::from_millis(200)),
            }
        }
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        // A failing test shows what sshd said (it logs to the container's
        // stderr) and how the Host looks to root, next to the panic: why a
        // login was refused, say.
        if thread::panicking() {
            let name = self.distro.name();
            if let Ok(logs) = self.logs() {
                eprintln!(
                    "--- {name} Host's log (sshd) ---\n{}",
                    sshd_log_summary(&logs)
                );
            }
            if let Ok(diagnosis) = self.diagnosis() {
                eprintln!("--- {name} Host, as root sees it ---\n{diagnosis}");
            }
        }
        let _ = podman(&["rm", "--force", "--time", "0", &self.id]);
    }
}

/// Creates the internal network if it doesn't exist. An internal network
/// has no default route, so containers on it cannot reach the internet, but
/// ports published on 127.0.0.1 still reach them.
fn ensure_network() -> io::Result<()> {
    if podman(&["network", "exists", NETWORK])?.status.success() {
        return Ok(());
    }
    let created = podman(&["network", "create", "--internal", NETWORK])?;
    // Another test may have created it meanwhile.
    if created.status.success() || podman(&["network", "exists", NETWORK])?.status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "podman network create failed: {created:?}"
        )))
    }
}

fn podman(args: &[&str]) -> io::Result<Output> {
    Command::new("podman").args(args).output()
}

/// `podman run` of a container that publishes a port podman chooses, which
/// rootless podman picks and only then binds: a container started at the
/// same moment can take it in between ("rootlessport listen tcp
/// 127.0.0.1:…: bind: address already in use"). Another try picks another
/// port, after removing the container that failed, if podman named it.
fn run_publishing_a_port(args: &[&str]) -> io::Result<String> {
    const TRIES: usize = 5;
    for _ in 1..TRIES {
        let output = podman(args)?;
        let stderr = String::from_utf8_lossy(&output.stderr);
        if output.status.success() || !stderr.contains("address already in use") {
            return checked_stdout(output, "podman run");
        }
        let id = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        if !id.is_empty() {
            let _ = podman(&["rm", "--force", &id]);
        }
    }
    checked_stdout(podman(args)?, "podman run")
}

fn checked_stdout(output: Output, what: &str) -> io::Result<String> {
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    } else {
        Err(io::Error::other(format!(
            "{what} failed: {}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        )))
    }
}

/// sshd's log without debug noise (a Host started with more `LogLevel`
/// says more): every line that isn't a debug line, and the debug lines
/// about PAM, authentication and fatal errors; at most the last 300.
fn sshd_log_summary(log: &str) -> String {
    const KEEP: [&str; 6] = ["PAM", "auth", "fatal", "denied", "refused", "error"];
    let lines = log
        .lines()
        .filter(|line| !line.starts_with("debug") || KEEP.iter().any(|k| line.contains(k)))
        .collect::<Vec<_>>();
    // The end of a long log: the failure is usually last.
    lines[lines.len().saturating_sub(300)..].join("\n")
}
