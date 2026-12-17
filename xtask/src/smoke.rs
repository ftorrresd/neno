//! `cargo xtask smoke DIR`: the release's smoke runs on a stock AlmaLinux 9
//! display stack (`tools/images/desktop-almalinux-9`, `smoke.sh` there),
//! with every library each binary loads traced (spec: "runtime tracing for
//! any required dlopen").
//!
//! - The Client runs a window under Xvfb and one under headless Weston with
//!   glibc's loader tracing (`LD_DEBUG=files`). Every library it loads with
//!   `dlopen` is recorded, and it fails the run unless ADR 0010 allows it
//!   ([`CLIENT_DLOPEN`]); what those libraries need in turn, and what glibc
//!   loads for itself (NSS modules, gconv), is recorded too.
//! - `neno-server` runs a Session's life under `strace -f`. It is static,
//!   so it can't `dlopen`; any shared object a `neno-server` process opens
//!   fails the run. Programs it starts (the Session's shell) are left out.
//!
//! The record goes to `<DIR>.smoke/dlopen.txt`, with the runs' logs and raw
//! traces beside it.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use crate::package::{Image, Mount};
use crate::{run, workspace_root};

/// The libraries ADR 0010 lets the Client load, by file name (`*` matches
/// anything): the Wayland and X11 client libraries, xkbcommon, EGL/GL and
/// Vulkan.
pub const CLIENT_DLOPEN: &[&str] = &[
    "libwayland-client.so*",
    "libwayland-egl.so*",
    "libwayland-cursor.so*",
    "libxkbcommon.so*",
    "libxkbcommon-x11.so*",
    "libxcb.so*",
    "libxcb-*.so*",
    "libX11.so*",
    "libX11-xcb.so*",
    "libXcursor.so*",
    "libXi.so*",
    "libXfixes.so*",
    "libXrandr.so*",
    "libXrender.so*",
    "libXext.so*",
    "libEGL.so*",
    "libGL.so*",
    "libGLX.so*",
    "libvulkan.so*",
];

/// Where the smoke runs' container has the Client.
const CLIENT_PATH: &str = "/release/neno";

/// One library load that glibc's loader reported.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Load {
    /// What was loaded, as asked for (`libX11.so.6`).
    pub library: String,
    /// Who asked: the object that called `dlopen`, or that needs it.
    pub by: String,
    /// `dlopen` (true) or a `DT_NEEDED` dependency (false).
    pub dlopen: bool,
}

/// The loads in an `LD_DEBUG=files` trace:
/// `file=NAME [0];  dynamically loaded by OBJECT [0]` and
/// `file=NAME [0];  needed by OBJECT [0]`.
pub fn ld_debug_loads(trace: &str) -> Vec<Load> {
    let mut loads = Vec::new();
    for line in trace.lines() {
        let Some((_, rest)) = line.split_once("file=") else {
            continue;
        };
        let Some((library, rest)) = rest.split_once(" [") else {
            continue;
        };
        let rest = rest
            .split_once(';')
            .map_or("", |(_, rest)| rest.trim_start());
        let (dlopen, by) = if let Some(by) = rest.strip_prefix("dynamically loaded by ") {
            (true, by)
        } else if let Some(by) = rest.strip_prefix("needed by ") {
            (false, by)
        } else {
            continue;
        };
        let by = by.rsplit_once(" [").map_or(by, |(by, _)| by).trim();
        loads.push(Load {
            library: library.to_owned(),
            by: by.to_owned(),
            dlopen,
        });
    }
    loads
}

/// What's wrong with the Client's loads: a library it `dlopen`s that ADR
/// 0010 doesn't allow. `client` is the Client's path as the trace names
/// it. Libraries `dlopen`ed by glibc itself (NSS, gconv) and by the
/// allowed libraries are not the Client's doing.
pub fn client_problems(loads: &[Load], client: &str) -> Vec<String> {
    let mut problems = BTreeSet::new();
    for load in loads.iter().filter(|load| load.dlopen && load.by == client) {
        let name = Path::new(&load.library)
            .file_name()
            .map_or(load.library.clone(), |n| n.to_string_lossy().into_owned());
        if !CLIENT_DLOPEN.iter().any(|pattern| glob(pattern, &name)) {
            problems.insert(format!(
                "neno dlopens {}, which ADR 0010 doesn't allow",
                load.library
            ));
        }
    }
    problems.into_iter().collect()
}

/// The shared objects that a `neno-server` process opened, from an
/// `strace -f -e trace=execve,open,openat,clone,clone3,fork,vfork` log. A
/// process runs `neno-server` from a successful `execve` of it until it
/// executes something else; a child runs what its parent ran.
pub fn server_shared_objects(strace: &str) -> Vec<String> {
    let mut is_server: BTreeMap<String, bool> = BTreeMap::new();
    let mut opened = BTreeSet::new();
    for (pid, call) in strace_calls(strace) {
        let pid = pid.as_str();
        let call = call.as_str();
        let result = call.rsplit_once(" = ").map(|(_, result)| result.trim());
        let server = is_server.get(pid).copied().unwrap_or(false);
        if let Some(rest) = call.strip_prefix("execve(\"") {
            if result == Some("0") {
                let path = rest.split_once('"').map_or("", |(path, _)| path);
                is_server.insert(pid.to_owned(), path.ends_with("/neno-server"));
            }
        } else if ["clone(", "clone3(", "fork(", "vfork("]
            .iter()
            .any(|call_name| call.starts_with(call_name))
        {
            if let Some(child) = result
                .and_then(|r| r.split_whitespace().next())
                .filter(|child| child.parse::<u32>().is_ok())
            {
                is_server.insert(child.to_owned(), server);
            }
        } else if server && (call.starts_with("open(\"") || call.starts_with("openat(")) {
            let Some((_, rest)) = call.split_once('"') else {
                continue;
            };
            let Some((path, _)) = rest.split_once('"') else {
                continue;
            };
            let name = Path::new(path)
                .file_name()
                .map_or(String::new(), |n| n.to_string_lossy().into_owned());
            let succeeded = result.is_some_and(|r| !r.starts_with('-'));
            if succeeded && (name.ends_with(".so") || name.contains(".so.")) {
                opened.insert(path.to_owned());
            }
        }
    }
    opened.into_iter().collect()
}

/// The calls of an `strace -f` log as (pid, call), with a call that
/// another process interrupted (`... <unfinished ...>`, later
/// `<... NAME resumed>...`) put back together.
fn strace_calls(strace: &str) -> Vec<(String, String)> {
    let mut unfinished: BTreeMap<&str, &str> = BTreeMap::new();
    let mut calls = Vec::new();
    for line in strace.lines() {
        let Some((pid, call)) = line.trim_start().split_once(char::is_whitespace) else {
            continue;
        };
        let call = call.trim_start();
        if let Some(start) = call.strip_suffix("<unfinished ...>") {
            unfinished.insert(pid, start.trim_end());
        } else if call.starts_with("<... ") {
            let rest = call.split_once("resumed>").map_or("", |(_, rest)| rest);
            let start = unfinished.remove(pid).unwrap_or_default();
            calls.push((pid.to_owned(), format!("{start}{rest}")));
        } else {
            calls.push((pid.to_owned(), call.to_owned()));
        }
    }
    calls
}

/// `cargo xtask smoke DIR`.
pub fn smoke(release: &Path) -> Result<(), String> {
    let release = release
        .canonicalize()
        .map_err(|e| format!("{}: {e}", release.display()))?;
    let traces = PathBuf::from(format!("{}.smoke", release.display()));
    if traces.exists() {
        std::fs::remove_dir_all(&traces).map_err(|e| format!("{}: {e}", traces.display()))?;
    }
    std::fs::create_dir_all(&traces).map_err(|e| format!("{}: {e}", traces.display()))?;
    let image = Image::build(crate::package::DESKTOP_IMAGE)?;
    let script = workspace_root()
        .join(crate::package::DESKTOP_IMAGE)
        .join("smoke.sh");
    let mounts = [
        Mount::at(&release, "/release", true),
        Mount::at(&traces, "/traces", false),
        Mount::at(&script, "/smoke.sh", true),
    ];
    run(&mut image.command(&mounts, &["sh", "/smoke.sh", "/release", "/traces"]))?;

    let mut record = String::new();
    let mut problems = Vec::new();
    for backend in ["x11", "wayland"] {
        let prefix = format!("client-{backend}.");
        let mut loads = BTreeSet::new();
        for entry in std::fs::read_dir(&traces)
            .map_err(|e| e.to_string())?
            .flatten()
        {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with(&prefix) && !name.ends_with(".log") {
                // `timeout` runs neno, and is traced too: keep neno's own.
                let text = std::fs::read_to_string(entry.path()).map_err(|e| e.to_string())?;
                let file_loads = ld_debug_loads(&text);
                if file_loads.iter().any(|load| load.by == CLIENT_PATH) {
                    loads.extend(file_loads);
                }
            }
        }
        let loads: Vec<Load> = loads.into_iter().collect();
        // What a window on each backend loads (a headless Weston has no
        // keyboard, so xkbcommon may wait for one).
        let expected: &[&str] = match backend {
            "x11" => &["libX11.so.6", "libxcb.so.1", "libxkbcommon-x11.so.0"],
            _ => &["libwayland-client.so.0"],
        };
        for library in expected {
            if !loads.iter().any(|load| load.library == *library) {
                problems.push(format!(
                    "neno on {backend} never loaded {library}: did its window open? (see {})",
                    traces.join(format!("client-{backend}.log")).display()
                ));
            }
        }
        problems.extend(client_problems(&loads, CLIENT_PATH));
        let _ = writeln!(record, "neno on {backend}:");
        for load in &loads {
            let how = if load.dlopen { "dlopen" } else { "needed" };
            let _ = writeln!(record, "  {how:6} {} (by {})", load.library, load.by);
        }
    }
    let strace =
        std::fs::read_to_string(traces.join("server.strace")).map_err(|e| e.to_string())?;
    let shared = server_shared_objects(&strace);
    let _ = writeln!(record, "neno-server (version, doctor, a Session's life):");
    if shared.is_empty() {
        let _ = writeln!(record, "  no shared objects opened");
    }
    for path in &shared {
        let _ = writeln!(record, "  opened {path}");
        problems.push(format!("neno-server opened the shared object {path}"));
    }
    let file = traces.join("dlopen.txt");
    std::fs::write(&file, &record).map_err(|e| format!("{}: {e}", file.display()))?;
    print!("{record}");
    if problems.is_empty() {
        eprintln!(
            "xtask: smoke runs passed; the trace is in {}",
            file.display()
        );
        Ok(())
    } else {
        Err(format!(
            "the smoke runs failed:\n  {}",
            problems.join("\n  ")
        ))
    }
}

/// Whether `name` matches `pattern`, where `*` matches anything.
fn glob(pattern: &str, name: &str) -> bool {
    match pattern.split_once('*') {
        None => pattern == name,
        Some((head, tail)) => {
            let Some(rest) = name.strip_prefix(head) else {
                return false;
            };
            (0..=rest.len())
                .filter(|&i| rest.is_char_boundary(i))
                .any(|i| glob(tail, &rest[i..]))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // As glibc 2.34 prints them (AlmaLinux 9, LD_DEBUG=files).
    const LD_DEBUG: &str = "\
      4211:\t
      4211:\tfile=libgcc_s.so.1 [0];  needed by /release/neno [0]
      4211:\tfile=libgcc_s.so.1 [0];  generating link map
      4211:\t  dynamic: 0x00007f2c1a5e3d58  base: 0x00007f2c1a5c8000   size: 0x000000000001b2d0
      4211:\tfile=libX11.so.6 [0];  dynamically loaded by /release/neno [0]
      4211:\tfile=libxcb.so.1 [0];  needed by /lib64/libX11.so.6 [0]
      4211:\tfile=libXau.so.6 [0];  needed by /lib64/libxcb.so.1 [0]
      4211:\tfile=libnss_sss.so.2 [0];  dynamically loaded by /lib64/libc.so.6 [0]
      4211:\tfile=libX11.so.6 [0];  dynamically loaded by /release/neno [0]
";

    #[test]
    fn ld_debug_traces_give_each_load() {
        let loads = ld_debug_loads(LD_DEBUG);
        assert_eq!(loads.len(), 6);
        assert_eq!(
            loads[1],
            Load {
                library: "libX11.so.6".to_owned(),
                by: "/release/neno".to_owned(),
                dlopen: true,
            }
        );
        assert_eq!(loads[2].by, "/lib64/libX11.so.6");
        assert!(!loads[2].dlopen);
        assert!(client_problems(&loads, "/release/neno").is_empty());
    }

    #[test]
    fn a_library_outside_adr_0010_fails() {
        let trace = "  1:\tfile=libgtk-3.so.0 [0];  dynamically loaded by /release/neno [0]\n\
                     \x20 1:\tfile=libdbus-1.so.3 [0];  needed by /lib64/libgtk-3.so.0 [0]\n";
        let problems = client_problems(&ld_debug_loads(trace), "/release/neno");
        assert_eq!(
            problems,
            ["neno dlopens libgtk-3.so.0, which ADR 0010 doesn't allow"]
        );
    }

    #[test]
    fn the_servers_shared_objects_leave_out_the_shells() {
        let strace = r#"100 execve("/usr/bin/sh", ["sh", "run.sh"], 0x7ffd /* 9 vars */) = 0
100 openat(AT_FDCWD, "/lib64/libc.so.6", O_RDONLY|O_CLOEXEC) = 3
100 clone(child_stack=NULL, flags=CLONE_CHILD_CLEARTID|SIGCHLD) = 101
101 execve("/release/neno-server", ["/release/neno-server", "version"], 0x5 /* 9 vars */) = 0
101 openat(AT_FDCWD, "/etc/localtime", O_RDONLY|O_CLOEXEC) = 3
101 clone3({flags=CLONE_VM, exit_signal=0}, 88) = 102
102 openat(AT_FDCWD, "/tmp/x/libfake.so.1", O_RDONLY) = 4
102 openat(AT_FDCWD, "/tmp/x/libmissing.so", O_RDONLY) = -1 ENOENT (No such file or directory)
101 fork() = 103
103 execve("/bin/bash", ["-bash"], 0x5 /* 9 vars */) = 0
103 openat(AT_FDCWD, "/lib64/libtinfo.so.6", O_RDONLY|O_CLOEXEC) = 3
101 clone(child_stack=NULL, flags=SIGCHLD <unfinished ...>
104 openat(AT_FDCWD, "/lib64/libnot-yet-known.so.1", O_RDONLY) = 3
101 <... clone resumed>) = 105
105 execve("/release/neno-server", ["neno-server", "exec-shell"] <unfinished ...>
101 openat(AT_FDCWD, "/tmp/x/libfake2.so", O_RDONLY) = 5
105 <... execve resumed>) = 0
105 openat(AT_FDCWD, "/tmp/x/libfake3.so.2", O_RDONLY) = 6
105 execve("/bin/bash", ["-bash"], 0x5 /* 9 vars */) = 0
105 openat(AT_FDCWD, "/lib64/libtinfo.so.6", O_RDONLY|O_CLOEXEC) = 3
"#;
        assert_eq!(
            server_shared_objects(strace),
            [
                "/tmp/x/libfake.so.1",
                "/tmp/x/libfake2.so",
                "/tmp/x/libfake3.so.2"
            ]
        );
    }

    #[test]
    fn globs() {
        assert!(glob("libX11.so*", "libX11.so.6"));
        assert!(glob("libxcb-*.so*", "libxcb-shm.so.0"));
        assert!(!glob("libX11.so*", "libX11-xcb.so.1"));
        assert!(!glob("libGL.so*", "libGLESv2.so.2"));
    }
}
