//! What a release contains and under which licences: the `LICENSES` file
//! both binaries print, the SBOM, and the checks that `licenses/` covers
//! everything linked or bundled (ADR 0007).
//!
//! The contents are:
//! - every Rust crate either binary is built from (`cargo tree`, normal
//!   dependencies, for each binary's target), with the licence files the
//!   crate ships, or the standard text from `licenses/spdx/` when it ships
//!   none;
//! - the Rust standard library, whose notices come from the pinned
//!   toolchain (`share/doc/rust/COPYRIGHT-library.html`);
//! - the native code, fonts and Themes in `licenses/` (its README's table
//!   and every file under it).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::{cargo, workspace_root};

/// The Client's target.
pub const CLIENT_TARGET: &str = "x86_64-unknown-linux-gnu";
/// `neno-server`'s target.
pub const SERVER_TARGET: &str = crate::SERVER_TARGET;

/// Which `licenses/` entries cover each native library a build script
/// links (`cargo::rustc-link-lib`), by name (`*` matches anything). A
/// library that isn't here fails the release: add its licence to
/// `licenses/` and a line here.
pub const NATIVE_LIBRARIES: &[(&str, &[&str])] = &[
    (
        "static=ghostty-vt",
        &[
            "libghostty-vt",
            "highway",
            "simdutf",
            "translate-c",
            "uucode",
            "wuffs",
            "zig-compiler-rt",
        ],
    ),
    ("static=aws_lc_*_crypto", &["aws-lc"]),
    // libmimalloc-sys ships mimalloc's licence with the crate.
    ("static=mimalloc", &[]),
    // glibc's libdl (x11-dl): part of the desktop's glibc.
    ("dl", &[]),
];

/// The licences a crate in a release may be under (SPDX identifiers).
const ACCEPTED_LICENCES: &[&str] = &[
    "0BSD",
    "Apache-2.0",
    "BSD-2-Clause",
    "BSD-3-Clause",
    "BSL-1.0",
    "CC0-1.0",
    "ISC",
    "MIT",
    "MIT-0",
    // File-level copyleft: the notices say where each crate's source is.
    "MPL-2.0",
    "Unicode-3.0",
    "Unicode-DFS-2016",
    "Unlicense",
    "Zlib",
];

/// The licence exceptions that keep a licence acceptable.
const ACCEPTED_EXCEPTIONS: &[&str] = &["LLVM-exception"];

/// Which binaries contain something.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Binaries {
    pub client: bool,
    pub server: bool,
}

impl Binaries {
    fn describe(self) -> &'static str {
        match (self.client, self.server) {
            (true, true) => "neno and neno-server",
            (true, false) => "neno",
            (false, true) => "neno-server",
            (false, false) => "neither binary",
        }
    }
}

/// A Rust crate in the release.
#[derive(Clone, Debug)]
pub struct Crate {
    pub name: String,
    pub version: String,
    /// Its SPDX licence expression, with `/` read as `OR`.
    pub licence: String,
    pub repository: Option<String>,
    /// The SHA-256 of its `.crate` file, from `Cargo.lock`.
    pub checksum: Option<String>,
    pub binaries: Binaries,
    /// Its licence texts: (file name, text).
    pub texts: Vec<(String, String)>,
    /// Whether `texts` are standard texts from `licenses/spdx/`, because
    /// the crate ships none.
    pub standard_texts: bool,
}

/// A row of `licenses/README.md`'s table: native code, a font.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Component {
    /// Its directory under `licenses/`, without the slash.
    pub dir: String,
    pub project: String,
    pub version: String,
    pub licence: String,
    pub how: String,
}

/// Everything in a release and its licences.
#[derive(Clone, Debug)]
pub struct Inventory {
    pub crates: Vec<Crate>,
    pub components: Vec<Component>,
    /// The Rust toolchain's version (`rustc 1.100.1`), whose standard
    /// library both binaries link.
    pub rust_version: String,
    /// The standard library's notices, as text.
    pub rust_std_notices: String,
}

/// Reads the inventory of the release built from this workspace.
pub fn inventory() -> Result<Inventory, String> {
    let client = crates_in("neno", CLIENT_TARGET)?;
    let server = crates_in("neno-server", SERVER_TARGET)?;
    let metadata = metadata()?;
    let checksums = lock_checksums()?;
    let mut crates = Vec::new();
    let mut problems = Vec::new();
    for package in metadata["packages"].as_array().into_iter().flatten() {
        let (Some(name), Some(version)) = (package["name"].as_str(), package["version"].as_str())
        else {
            continue;
        };
        // Workspace crates are neno itself.
        if package["source"].is_null() {
            continue;
        }
        let key = (name.to_owned(), version.to_owned());
        let binaries = Binaries {
            client: client.contains(&key),
            server: server.contains(&key),
        };
        if binaries == Binaries::default() {
            continue;
        }
        let licence = package["license"]
            .as_str()
            .map(normalise_expression)
            .unwrap_or_default();
        if licence.is_empty() {
            problems.push(format!("{name} {version} declares no licence"));
            continue;
        }
        if !acceptable(&licence) {
            problems.push(format!(
                "{name} {version} is under {licence}, which a release can't include"
            ));
        }
        let dir = Path::new(package["manifest_path"].as_str().unwrap_or_default())
            .parent()
            .unwrap_or(Path::new("/"))
            .to_owned();
        let mut texts = licence_files(&dir, package["license_file"].as_str())?;
        let standard_texts = texts.is_empty();
        if standard_texts {
            match standard_texts_for(&licence) {
                Ok(standard) => texts = standard,
                Err(message) => problems.push(format!("{name} {version}: {message}")),
            }
        }
        crates.push(Crate {
            name: name.to_owned(),
            version: version.to_owned(),
            licence,
            repository: package["repository"].as_str().map(str::to_owned),
            checksum: checksums.get(&key).cloned(),
            binaries,
            texts,
            standard_texts,
        });
    }
    if !problems.is_empty() {
        return Err(format!(
            "the release's crates can't be shipped as they are:\n  {}",
            problems.join("\n  ")
        ));
    }
    crates.sort_by(|a, b| (&a.name, &a.version).cmp(&(&b.name, &b.version)));
    let (rust_version, rust_std_notices) = rust_std_notices()?;
    Ok(Inventory {
        crates,
        components: components()?,
        rust_version,
        rust_std_notices,
    })
}

/// The (name, version) of every crate `package`'s binary is built from
/// for `target`: normal dependencies only, as `cargo tree` resolves them
/// (features and target-specific dependencies included).
fn crates_in(package: &str, target: &str) -> Result<BTreeSet<(String, String)>, String> {
    let output = cargo()
        .args([
            "tree",
            "--locked",
            "--package",
            package,
            "--target",
            target,
            "--edges",
            "normal",
            "--prefix",
            "none",
            "--format",
            "{p}",
        ])
        .output()
        .map_err(|e| format!("running cargo tree: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "cargo tree --package {package} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let name = words.next()?;
            let version = words.next()?.strip_prefix('v')?;
            Some((name.to_owned(), version.to_owned()))
        })
        .collect())
}

fn metadata() -> Result<Value, String> {
    let output = cargo()
        .args(["metadata", "--locked", "--format-version", "1"])
        .output()
        .map_err(|e| format!("running cargo metadata: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "cargo metadata failed: {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    serde_json::from_slice(&output.stdout).map_err(|e| format!("cargo metadata: {e}"))
}

/// (name, version) -> checksum, from `Cargo.lock`.
fn lock_checksums() -> Result<BTreeMap<(String, String), String>, String> {
    let path = workspace_root().join("Cargo.lock");
    let lock = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut checksums = BTreeMap::new();
    for package in lock.split("[[package]]").skip(1) {
        let field = |key: &str| {
            package.lines().find_map(|line| {
                line.strip_prefix(&format!("{key} = \""))
                    .and_then(|rest| rest.strip_suffix('"'))
                    .map(str::to_owned)
            })
        };
        if let (Some(name), Some(version), Some(checksum)) =
            (field("name"), field("version"), field("checksum"))
        {
            checksums.insert((name, version), checksum);
        }
    }
    Ok(checksums)
}

/// `MIT/Apache-2.0` (the old Cargo form) as `MIT OR Apache-2.0`.
fn normalise_expression(expression: &str) -> String {
    expression
        .split('/')
        .map(str::trim)
        .collect::<Vec<_>>()
        .join(" OR ")
}

/// Whether a release can include code under `expression`: an `OR` needs
/// one acceptable side, an `AND` both, `X WITH E` an acceptable `X` and
/// `E`.
pub fn acceptable(expression: &str) -> bool {
    let spaced = expression.replace('(', " ( ").replace(')', " ) ");
    let tokens: Vec<&str> = spaced.split_whitespace().collect();
    let mut at = 0;
    let result = or_expression(&tokens, &mut at);
    result == Some(true) && at == tokens.len()
}

fn or_expression(tokens: &[&str], at: &mut usize) -> Option<bool> {
    let mut result = and_expression(tokens, at)?;
    while tokens.get(*at) == Some(&"OR") {
        *at += 1;
        result |= and_expression(tokens, at)?;
    }
    Some(result)
}

fn and_expression(tokens: &[&str], at: &mut usize) -> Option<bool> {
    let mut result = licence_term(tokens, at)?;
    while tokens.get(*at) == Some(&"AND") {
        *at += 1;
        result &= licence_term(tokens, at)?;
    }
    Some(result)
}

fn licence_term(tokens: &[&str], at: &mut usize) -> Option<bool> {
    let token = *tokens.get(*at)?;
    *at += 1;
    let accepted = if token == "(" {
        let inner = or_expression(tokens, at)?;
        if tokens.get(*at) != Some(&")") {
            return None;
        }
        *at += 1;
        inner
    } else {
        ACCEPTED_LICENCES.contains(&token)
    };
    if tokens.get(*at) == Some(&"WITH") {
        let exception = *tokens.get(*at + 1)?;
        *at += 2;
        return Some(accepted && ACCEPTED_EXCEPTIONS.contains(&exception));
    }
    Some(accepted)
}

/// The licence files a crate ships: `LICENSE*`, `LICENCE*`, `COPYING*`,
/// `NOTICE*`, `COPYRIGHT*`, `UNLICENSE*` at its root, files in a root
/// `LICENSES/` directory, and its `license-file`.
fn licence_files(dir: &Path, license_file: Option<&str>) -> Result<Vec<(String, String)>, String> {
    let mut paths = BTreeSet::new();
    let is_licence = |name: &str| {
        let lower = name.to_ascii_lowercase();
        [
            "license",
            "licence",
            "copying",
            "notice",
            "copyright",
            "unlicense",
        ]
        .iter()
        .any(|prefix| lower.starts_with(prefix))
    };
    let entries = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if path.is_file() && is_licence(&name) {
            paths.insert(path);
        } else if path.is_dir() && name.eq_ignore_ascii_case("licenses") {
            for inner in std::fs::read_dir(&path).into_iter().flatten().flatten() {
                if inner.path().is_file() {
                    paths.insert(inner.path());
                }
            }
        }
    }
    if let Some(file) = license_file {
        let path = dir.join(file);
        if path.is_file() {
            paths.insert(path);
        }
    }
    let mut texts = Vec::new();
    for path in paths {
        let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let name = path
            .strip_prefix(dir)
            .unwrap_or(&path)
            .display()
            .to_string();
        texts.push((name, String::from_utf8_lossy(&bytes).replace("\r\n", "\n")));
    }
    Ok(texts)
}

/// The standard texts (`licenses/spdx/<ID>.txt`) of the licences an
/// expression names.
fn standard_texts_for(expression: &str) -> Result<Vec<(String, String)>, String> {
    let mut texts = Vec::new();
    let spaced = expression.replace(['(', ')'], " ");
    for id in spaced.split_whitespace() {
        if ["OR", "AND", "WITH"].contains(&id) || texts.iter().any(|(name, _)| name == id) {
            continue;
        }
        let path = workspace_root()
            .join("licenses/spdx")
            .join(format!("{id}.txt"));
        let text = std::fs::read_to_string(&path).map_err(|_| {
            format!(
                "it ships no licence text, and licenses/spdx/{id}.txt (the standard {id} text) \
                 isn't there"
            )
        })?;
        texts.push((id.to_owned(), text));
    }
    Ok(texts)
}

/// The rows of `licenses/README.md`'s first table.
pub fn components() -> Result<Vec<Component>, String> {
    let path = workspace_root().join("licenses/README.md");
    let readme = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut rows = Vec::new();
    let mut in_table = false;
    for line in readme.lines() {
        if line.starts_with("| Directory |") {
            in_table = true;
            continue;
        }
        if !in_table || line.starts_with("| ---") {
            continue;
        }
        if !line.starts_with('|') {
            break;
        }
        let cells: Vec<&str> = line.trim_matches('|').split(" | ").map(str::trim).collect();
        let [dir, project, version, licence, how] = cells[..] else {
            return Err(format!("licenses/README.md: a row without 5 cells: {line}"));
        };
        rows.push(Component {
            dir: dir.trim_matches('`').trim_end_matches('/').to_owned(),
            project: project.to_owned(),
            version: version.to_owned(),
            licence: licence.to_owned(),
            how: how.to_owned(),
        });
    }
    Ok(rows)
}

/// The Rust toolchain's version and its standard library's notices as
/// text, from the pinned toolchain's `COPYRIGHT-library.html`.
fn rust_std_notices() -> Result<(String, String), String> {
    let sysroot = crate::toolchains::rust_sysroot()?;
    let path = sysroot.join("share/doc/rust/COPYRIGHT-library.html");
    let html = std::fs::read_to_string(&path).map_err(|e| {
        format!(
            "{}: {e} (the Rust standard library's notices come with the toolchain)",
            path.display()
        )
    })?;
    Ok((crate::toolchains::rust_version()?, html_to_text(&html)))
}

/// Plain text from an HTML file: tags dropped, entities decoded, runs of
/// blank lines folded, each line's trailing spaces trimmed.
pub fn html_to_text(html: &str) -> String {
    let body = html.find("<body").map_or(html, |at| &html[at..]);
    let mut text = String::new();
    let mut rest = body;
    while let Some(open) = rest.find('<') {
        text.push_str(&rest[..open]);
        let tag = &rest[open..];
        let close = tag.find('>').map_or(tag.len(), |at| at + 1);
        let name = tag[1..close.saturating_sub(1)]
            .trim_start_matches('/')
            .split(|c: char| c.is_whitespace() || c == '>')
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        if ["p", "br", "div", "h1", "h2", "h3", "li", "pre", "tr"].contains(&name.as_str()) {
            text.push('\n');
        }
        rest = &tag[close..];
    }
    text.push_str(rest);
    let decoded = decode_entities(&text);
    let mut out = String::new();
    let mut blank = 0;
    for line in decoded.lines() {
        let line = line.trim_end();
        if line.trim().is_empty() {
            blank += 1;
            continue;
        }
        if blank > 0 && !out.is_empty() {
            out.push('\n');
        }
        blank = 0;
        out.push_str(
            line.trim_start_matches([' ', '\t'])
                .strip_prefix("")
                .unwrap_or(line),
        );
        out.push('\n');
    }
    out
}

fn decode_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        let candidate = &rest[at..];
        let end = candidate.find(';').filter(|&end| end <= 10);
        let decoded = end.and_then(|end| {
            let entity = &candidate[1..end];
            let c = match entity {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some(' '),
                _ => entity
                    .strip_prefix("#x")
                    .and_then(|hex| u32::from_str_radix(hex, 16).ok())
                    .or_else(|| entity.strip_prefix('#').and_then(|dec| dec.parse().ok()))
                    .and_then(char::from_u32),
            }?;
            Some((c, end + 1))
        });
        match decoded {
            Some((c, length)) => {
                out.push(c);
                rest = &candidate[length..];
            }
            None => {
                out.push('&');
                rest = &candidate[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Fails unless every directory under `licenses/` is in the README's table
/// (or is `spdx/` or `themes/`, which have their own rules) and every row's
/// directory exists.
pub fn check_licenses_dir(components: &[Component]) -> Result<(), String> {
    let root = workspace_root().join("licenses");
    let mut problems = Vec::new();
    let listed: BTreeSet<&str> = components.iter().map(|c| c.dir.as_str()).collect();
    for entry in std::fs::read_dir(&root).map_err(|e| format!("{}: {e}", root.display()))? {
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if entry.path().is_dir()
            && !["spdx", "themes"].contains(&name.as_str())
            && !listed.contains(name.as_str())
        {
            problems.push(format!(
                "licenses/{name}/ isn't in licenses/README.md's table"
            ));
        }
    }
    for dir in listed {
        if !root.join(dir).is_dir() {
            problems.push(format!(
                "licenses/README.md lists {dir}/, which doesn't exist"
            ));
        }
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems.join("\n"))
    }
}

/// Fails unless every native library in `linked` (as build scripts print
/// them: `static=NAME`, `NAME`) has a line in [`NATIVE_LIBRARIES`] whose
/// `licenses/` entries exist in the README's table.
pub fn check_native_libraries(
    linked: &BTreeSet<String>,
    components: &[Component],
) -> Result<(), String> {
    let mut problems = Vec::new();
    for library in linked {
        let Some((_, dirs)) = NATIVE_LIBRARIES
            .iter()
            .find(|(pattern, _)| glob(pattern, library))
        else {
            problems.push(format!(
                "{library} is linked, but no licenses/ entry covers it: add its licence to \
                 licenses/ (and licenses/README.md) and a line to NATIVE_LIBRARIES in \
                 xtask/src/licenses.rs"
            ));
            continue;
        };
        for dir in *dirs {
            if !components.iter().any(|c| c.dir == *dir) {
                problems.push(format!(
                    "{library} is covered by licenses/{dir}/, which licenses/README.md doesn't list"
                ));
            }
        }
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems.join("\n"))
    }
}

/// Whether `name` matches `pattern`, where `*` matches anything.
fn glob(pattern: &str, name: &str) -> bool {
    let mut parts = pattern.split('*');
    let Some(rest) = name.strip_prefix(parts.next().unwrap_or_default()) else {
        return false;
    };
    let parts: Vec<&str> = parts.collect();
    let Some((last, middle)) = parts.split_last() else {
        return rest.is_empty();
    };
    let mut rest = rest;
    for part in middle {
        match rest.find(part) {
            Some(at) => rest = &rest[at + part.len()..],
            None => return false,
        }
    }
    rest.ends_with(last)
}

/// The `LICENSES` file of release `release_id`.
pub fn notices(inventory: &Inventory, release_id: &str) -> Result<String, String> {
    let root = workspace_root();
    let read =
        |path: &Path| std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()));
    let mut out = String::new();
    let title = format!("Licence notices for neno {release_id}");
    let _ = writeln!(out, "{title}\n{}\n", "=".repeat(title.chars().count()));
    out.push_str(
        "A neno release is the Client, `neno`, and the server it installs on\n\
         Hosts, `neno-server`. Both print this file: `neno licenses` and\n\
         `neno-server licenses`.\n\n",
    );
    section(&mut out, "neno");
    out.push_str(
        "neno is licensed under the MIT License or the Apache License, Version\n\
         2.0, at your option.\n\n",
    );
    for file in ["LICENSE-MIT", "LICENSE-APACHE"] {
        quote(&mut out, file, &read(&root.join(file))?);
    }

    section(&mut out, "Native code, fonts and Themes");
    out.push_str(
        "These are compiled into the binaries or embedded in the Client. The\n\
         table below says which binary has each, and the files after it are\n\
         their licences, from the licenses/ directory of neno's source.\n\n",
    );
    let licenses = root.join("licenses");
    quote(
        &mut out,
        "licenses/README.md",
        &read(&licenses.join("README.md"))?,
    );
    let mut files = Vec::new();
    collect_files(&licenses, &mut files)?;
    files.sort();
    for path in files {
        let relative = path.strip_prefix(&root).unwrap_or(&path);
        let skip = relative == Path::new("licenses/README.md")
            || relative.starts_with("licenses/spdx")
            || relative.starts_with("licenses/rust");
        if !skip {
            quote(&mut out, &relative.display().to_string(), &read(&path)?);
        }
    }

    section(&mut out, "The Rust standard library");
    let _ = writeln!(
        out,
        "neno and neno-server link the Rust standard library\n({}). Its notices, from the toolchain's\nCOPYRIGHT-library.html:\n",
        inventory.rust_version
    );
    out.push_str(&inventory.rust_std_notices);
    out.push('\n');

    section(&mut out, "Rust crates");
    let _ = writeln!(
        out,
        "neno and neno-server are built from these {} crates. Each one's source\n\
         is at https://crates.io/crates/<name>/<version>. Crates that ship the\n\
         same licence texts are listed together, before the texts.\n",
        inventory.crates.len()
    );
    // Group crates by their texts, in the order of their first crate.
    type Texts = [(String, String)];
    let mut groups: Vec<(&Texts, Vec<&Crate>)> = Vec::new();
    for krate in &inventory.crates {
        match groups
            .iter_mut()
            .find(|(texts, _)| *texts == krate.texts.as_slice())
        {
            Some((_, crates)) => crates.push(krate),
            None => groups.push((&krate.texts, vec![krate])),
        }
    }
    for (texts, crates) in groups {
        for krate in &crates {
            let _ = writeln!(
                out,
                "- {} {} ({}), in {}{}",
                krate.name,
                krate.version,
                krate.licence,
                krate.binaries.describe(),
                if krate.standard_texts {
                    "; it ships no licence text, so the standard text of its licence follows"
                } else {
                    ""
                }
            );
        }
        out.push('\n');
        for (name, text) in texts {
            quote(&mut out, name, text);
        }
    }
    Ok(out)
}

fn section(out: &mut String, title: &str) {
    let _ = writeln!(out, "{title}\n{}\n", "-".repeat(title.chars().count()));
}

fn quote(out: &mut String, name: &str, text: &str) {
    let _ = writeln!(out, "--- {name} ---\n");
    out.push_str(text.trim_end());
    out.push_str("\n\n");
}

fn collect_files(dir: &Path, files: &mut Vec<PathBuf>) -> Result<(), String> {
    for entry in std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))? {
        let path = entry.map_err(|e| e.to_string())?.path();
        if path.is_dir() {
            collect_files(&path, files)?;
        } else {
            files.push(path);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn licence_expressions_are_accepted_by_their_permissive_side() {
        for expression in [
            "MIT",
            "MIT OR Apache-2.0",
            "Apache-2.0 OR GPL-2.0-only",
            "ISC AND (Apache-2.0 OR ISC)",
            "(MIT OR Apache-2.0) AND Unicode-3.0",
            "Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT",
            "MPL-2.0",
        ] {
            assert!(acceptable(expression), "{expression}");
        }
        for expression in [
            "GPL-3.0-only",
            "LGPL-2.1-or-later",
            "MIT AND GPL-2.0-only",
            "GPL-2.0-only WITH LLVM-exception",
            "Apache-2.0 WITH Classpath-exception-2.0",
            "MIT OR",
            "(MIT",
            "",
        ] {
            assert!(!acceptable(expression), "{expression}");
        }
        assert!(acceptable(&normalise_expression("MIT/Apache-2.0")));
    }

    #[test]
    fn every_crate_in_the_release_can_be_shipped_and_has_its_licence_text() {
        let inventory = inventory().unwrap();

        let find = |name: &str| {
            inventory
                .crates
                .iter()
                .find(|krate| krate.name == name)
                .unwrap_or_else(|| panic!("{name} isn't in the inventory"))
        };
        // Spot checks of which binary has what.
        let both = Binaries {
            client: true,
            server: true,
        };
        assert_eq!(find("tokio").binaries, both);
        assert_eq!(
            find("winit").binaries,
            Binaries {
                client: true,
                server: false
            }
        );
        assert_eq!(
            find("mimalloc").binaries,
            Binaries {
                client: false,
                server: true
            }
        );
        assert!(
            !inventory.crates.iter().any(|krate| krate.name == "objc2"),
            "macOS-only crates aren't in a Linux release"
        );
        assert!(
            !inventory
                .crates
                .iter()
                .any(|krate| krate.name == "tempfile"),
            "dev-dependencies aren't in the release"
        );
        for krate in &inventory.crates {
            assert!(
                !krate.texts.is_empty(),
                "{} has no licence text",
                krate.name
            );
            assert!(krate.checksum.is_some(), "{} has no checksum", krate.name);
        }
        assert!(inventory.rust_std_notices.contains("Rust Standard Library"));
    }

    #[test]
    fn the_notices_quote_neno_every_licences_file_the_standard_library_and_the_crates() {
        let inventory = inventory().unwrap();

        let notices = notices(&inventory, "1.2.3").unwrap();

        assert!(notices.starts_with("Licence notices for neno 1.2.3\n"));
        assert!(notices.contains("Copyright (c) The neno contributors"));
        for file in [
            "licenses/musl/COPYRIGHT",
            "licenses/aws-lc/LICENSE",
            "licenses/jetbrains-mono-nerd-font/OFL.txt",
            "licenses/themes/dracula/LICENSE",
            "licenses/llvm-runtime/libunwind-LICENSE.TXT",
        ] {
            assert!(notices.contains(&format!("--- {file} ---")), "{file}");
        }
        assert!(notices.contains(
            "Copyrights in the Rust Standard Library are retained by their contributors."
        ));
        let tokio = inventory
            .crates
            .iter()
            .find(|krate| krate.name == "tokio")
            .unwrap();
        assert!(notices.contains(&format!(
            "- tokio {} (MIT), in neno and neno-server",
            tokio.version
        )));
        assert!(notices.contains("Copyright (c) Tokio Contributors"));
        assert!(!notices.contains("<p>"), "HTML is rendered as text");
    }

    #[test]
    fn every_licenses_directory_is_in_the_readme_table_and_the_other_way_round() {
        check_licenses_dir(&components().unwrap()).unwrap();
    }

    #[test]
    fn native_libraries_need_a_licenses_entry() {
        let components = components().unwrap();
        let linked = |names: &[&str]| names.iter().map(|name| name.to_string()).collect();

        check_native_libraries(
            &linked(&[
                "static=ghostty-vt",
                "static=aws_lc_0_48_0_crypto",
                "static=mimalloc",
                "dl",
            ]),
            &components,
        )
        .unwrap();
        let error = check_native_libraries(&linked(&["static=sqlite3"]), &components).unwrap_err();
        assert!(
            error.starts_with("static=sqlite3 is linked, but no licenses/ entry covers it"),
            "{error}"
        );
    }

    #[test]
    fn html_becomes_text() {
        assert_eq!(
            html_to_text(
                "<html><head><title>x</title></head><body><h1>A &amp; B</h1>\n<p>one<br>two &#x2014; &lt;3</p></body></html>"
            ),
            "A & B\n\none\ntwo \u{2014} <3\n"
        );
    }
}
