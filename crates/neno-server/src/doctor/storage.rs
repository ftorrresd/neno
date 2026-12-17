//! `home`, `install` and `storage`: the filesystems neno keeps its files on
//! (ADR 0005).
//!
//! - `home`: `HOME` must name a directory; everything else defaults to
//!   folders in it.
//! - `install`: Releases live in `${XDG_DATA_HOME:-~/.local/share}/neno`
//!   and run from there, so its filesystem must allow running programs
//!   (no `noexec`).
//! - `storage`: one finding per filesystem holding the home, the Releases,
//!   Sessions' saved state or Drops: read-only, full (less room than a
//!   Release takes), nearly full (less than one Session's storage quota),
//!   out of inodes, or a folder neno can't write.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use rustix::fs::{Access, StatVfsMountFlags};

use super::{Context, Finding};
use crate::worker::DEFAULT_STORAGE_QUOTA;

/// Less room than this and neno-server can't even be installed: the
/// stripped binary's budget is 15 MiB.
const MIN_FREE: u64 = 16 * 1024 * 1024;

/// Less room than this is less than one Session's storage quota.
const LOW_FREE: u64 = DEFAULT_STORAGE_QUOTA;

/// A folder neno uses, and what for.
struct Place {
    role: &'static str,
    path: PathBuf,
}

pub(super) fn check(context: &Context) -> Vec<Finding> {
    let Some(home) = &context.home else {
        return vec![
            Finding::error("home", "HOME isn't set to an absolute path").explained(
                "neno-server keeps its Releases, Sessions' saved screens and Drops in \
                 folders under your home directory, and starts Sessions' shells there. \
                 Your login must set HOME, as SSH logins do.",
            ),
        ];
    };
    match fs::metadata(home) {
        Ok(meta) if meta.is_dir() => {}
        result => {
            let why = match result {
                Ok(_) => "isn't a directory".to_owned(),
                Err(error) => describe(&error),
            };
            return vec![
                Finding::error("home", format!("your home, {}, {why}", home.display())).explained(
                    "neno-server keeps its Releases, Sessions' saved screens and Drops \
                         in folders under your home directory. Ask the Host's \
                         administrator to create it.",
                ),
            ];
        }
    }
    let mut places = vec![Place {
        role: "your home",
        path: home.clone(),
    }];
    let neno = |dir: &Option<PathBuf>| dir.as_ref().map(|dir| dir.join("neno"));
    for (role, path) in [
        ("neno-server Releases", neno(&context.data_home)),
        ("Sessions' saved screens", neno(&context.state_home)),
        ("Drops", neno(&context.cache_home)),
    ] {
        if let Some(path) = path {
            places.push(Place { role, path });
        }
    }
    let mut findings = Vec::new();
    if let Some(releases) = neno(&context.data_home) {
        findings.push(install(&releases));
    }
    findings.extend(filesystems(&places));
    findings
}

/// `install`: can programs run from the Releases' folder?
fn install(releases: &Path) -> Finding {
    let existing = nearest_existing(releases);
    let noexec = rustix::fs::statvfs(&existing)
        .is_ok_and(|stat| stat.f_flag.contains(StatVfsMountFlags::NOEXEC));
    if !noexec {
        return Finding::ok(
            "install",
            format!("neno-server Releases go in {}", releases.display()),
        );
    }
    let mount = Mount::of(&existing);
    Finding::error(
        "install",
        format!("programs can't run from {}", releases.display()),
    )
    .explained(format!(
        "neno installs neno-server in {} and runs it from there, but {} is mounted \
         noexec, which doesn't let programs run. Ask the Host's administrator to \
         mount it without noexec, or set XDG_DATA_HOME to a folder on a filesystem \
         that allows programs, in a file your login shell reads even for commands \
         run over SSH (for bash, ~/.bashrc above its interactive check).",
        releases.display(),
        mount.describe(),
    ))
}

/// `storage`: one finding per filesystem among `places`.
fn filesystems(places: &[Place]) -> Vec<Finding> {
    // By device, in the order the places come.
    let mut groups: Vec<(u64, Vec<&Place>, PathBuf)> = Vec::new();
    for place in places {
        let existing = nearest_existing(&place.path);
        let Ok(meta) = fs::metadata(&existing) else {
            continue;
        };
        match groups.iter_mut().find(|(dev, _, _)| *dev == meta.dev()) {
            Some((_, members, _)) => members.push(place),
            None => groups.push((meta.dev(), vec![place], existing)),
        }
    }
    groups
        .into_iter()
        .map(|(_, members, existing)| filesystem(&members, &existing))
        .collect()
}

fn filesystem(places: &[&Place], existing: &Path) -> Finding {
    let mount = Mount::of(existing);
    let roles = roles(places);
    let stat = match rustix::fs::statvfs(existing) {
        Ok(stat) => stat,
        Err(error) => {
            return Finding::warning(
                "storage",
                format!(
                    "can't check {}: {}",
                    mount.describe(),
                    describe(&io::Error::from(error))
                ),
            );
        }
    };
    if stat.f_flag.contains(StatVfsMountFlags::RDONLY) {
        return Finding::error("storage", format!("{} is read-only", mount.describe())).explained(
            format!(
                "neno keeps {roles} there, so it can't install neno-server, start \
                 Sessions or save their screens. Ask the Host's administrator to make it \
                 writable, or set the XDG_DATA_HOME, XDG_STATE_HOME and XDG_CACHE_HOME \
                 folders elsewhere."
            ),
        );
    }
    for place in places {
        let existing = nearest_existing(&place.path);
        if rustix::fs::access(&existing, Access::WRITE_OK).is_err() {
            let what = if existing == place.path {
                format!("{} isn't writable", place.path.display())
            } else {
                format!(
                    "{} can't be made: {} isn't writable",
                    place.path.display(),
                    existing.display()
                )
            };
            return Finding::error("storage", what).explained(format!(
                "neno keeps {} in {}, and needs to write there. Change the folder's \
                 permissions, or point the XDG variable for it at a folder of yours.",
                place.role,
                place.path.display()
            ));
        }
    }
    let free = stat.f_bavail.saturating_mul(stat.f_frsize);
    let room = format!(
        "neno keeps {roles} there. It needs about 16 MiB to install neno-server, and \
         each Session may save up to {} of screens and scrollback: when the disk is full, \
         Sessions stop saving, and Recovering them after a reboot loses what wasn't saved. \
         Free up space, or ask the Host's administrator for more (a disk quota may \
         apply too).",
        size(DEFAULT_STORAGE_QUOTA)
    );
    if free < MIN_FREE {
        return Finding::error(
            "storage",
            format!("{} is full: {} free", mount.describe(), size(free)),
        )
        .explained(room);
    }
    if stat.f_files > 0 && stat.f_favail == 0 {
        return Finding::error(
            "storage",
            format!("{} has no free inodes left", mount.describe()),
        )
        .explained(room);
    }
    if free < LOW_FREE {
        return Finding::warning(
            "storage",
            format!("{} is nearly full: {} free", mount.describe(), size(free)),
        )
        .explained(room);
    }
    Finding::ok(
        "storage",
        format!("{} has {} free for {roles}", mount.describe(), size(free)),
    )
}

/// "your home, Sessions' saved screens and Drops".
fn roles(places: &[&Place]) -> String {
    let roles: Vec<&str> = places.iter().map(|place| place.role).collect();
    match roles.split_last() {
        None => String::new(),
        Some((last, [])) => (*last).to_owned(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
    }
}

/// `path`, or its closest ancestor that exists.
fn nearest_existing(path: &Path) -> PathBuf {
    let mut path = path;
    loop {
        if fs::symlink_metadata(path).is_ok() {
            return fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
        }
        match path.parent() {
            Some(parent) => path = parent,
            None => return PathBuf::from("/"),
        }
    }
}

/// "1.5 GiB".
fn size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["bytes", "KiB", "MiB", "GiB", "TiB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} bytes")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

fn describe(error: &io::Error) -> String {
    match error.kind() {
        io::ErrorKind::NotFound => "doesn't exist".to_owned(),
        io::ErrorKind::PermissionDenied => "can't be read".to_owned(),
        _ => error.to_string(),
    }
}

/// Where a filesystem is mounted, from `/proc/self/mountinfo`.
struct Mount {
    point: Option<PathBuf>,
    fs_type: Option<String>,
    path: PathBuf,
}

impl Mount {
    /// The mount holding `path` (which exists): the one at the longest
    /// mount point above it, the last mounted if several share it.
    fn of(path: &Path) -> Mount {
        let mounts = fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
        let mut best: BTreeMap<usize, (PathBuf, String)> = BTreeMap::new();
        for line in mounts.lines() {
            let Some((point, fs_type)) = parse_mountinfo(line) else {
                continue;
            };
            if path.starts_with(&point) {
                best.insert(point.as_os_str().len(), (point, fs_type));
            }
        }
        let found = best.pop_last().map(|(_, found)| found);
        Mount {
            fs_type: found.as_ref().map(|(_, fs_type)| fs_type.clone()),
            point: found.map(|(point, _)| point),
            path: path.to_owned(),
        }
    }

    /// "the tmpfs filesystem at /home/u", or "the filesystem holding P".
    fn describe(&self) -> String {
        match (&self.point, &self.fs_type) {
            (Some(point), Some(fs_type)) => {
                format!("the {fs_type} filesystem at {}", point.display())
            }
            _ => format!("the filesystem holding {}", self.path.display()),
        }
    }
}

/// A mountinfo line's mount point and filesystem type: `36 35 98:0 /root
/// /mnt opts [optional...] - type source superopts`.
fn parse_mountinfo(line: &str) -> Option<(PathBuf, String)> {
    let mut fields = line.split(' ');
    let point = fields.nth(4)?;
    let fs_type = fields.skip_while(|field| *field != "-").nth(1)?;
    Some((PathBuf::from(unescape(point)), fs_type.to_owned()))
}

/// Undoes mountinfo's octal escapes (`\040` is a space).
fn unescape(field: &str) -> String {
    let bytes = field.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let octal = bytes.get(i + 1..i + 4).and_then(|digits| {
            std::str::from_utf8(digits)
                .ok()
                .and_then(|digits| u8::from_str_radix(digits, 8).ok())
        });
        match (bytes[i], octal) {
            (b'\\', Some(byte)) => {
                out.push(byte);
                i += 4;
            }
            (byte, _) => {
                out.push(byte);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mountinfo_lines_give_the_mount_point_and_type() {
        let line =
            "36 35 98:0 / /home/a\\040b rw,noexec shared:1 master:2 - tmpfs tmpfs rw,size=1024k";
        assert_eq!(
            parse_mountinfo(line),
            Some((PathBuf::from("/home/a b"), "tmpfs".to_owned()))
        );
    }

    #[test]
    fn sizes_are_given_in_binary_units() {
        assert_eq!(size(512), "512 bytes");
        assert_eq!(size(1024 * 1024), "1.0 MiB");
        assert_eq!(size(3 * 1024 * 1024 * 1024 / 2), "1.5 GiB");
    }
}
