//! Generates the bundled Theme catalogue from `catalogue/catalogue.toml` and
//! the upstream files vendored under `catalogue/upstream/` (see the comment
//! at the top of `catalogue.toml`).
//!
//! Each upstream file's SHA-256 is checked against the catalogue, so the
//! bundled colours always come from the recorded commit. The output is
//! `$OUT_DIR/catalogue.rs`, included by `src/catalogue.rs`.

#[allow(dead_code)]
#[path = "src/rgb.rs"]
mod rgb;

#[allow(dead_code)]
#[path = "src/colours.rs"]
mod colours;

#[allow(dead_code)]
#[path = "src/ghostty.rs"]
mod ghostty;

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use regex::Regex;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use colours::StatedColours;
use rgb::Rgb;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Catalogue {
    source: BTreeMap<String, Source>,
    #[serde(default)]
    mapping: BTreeMap<String, Mapping>,
    theme: Vec<ThemeEntry>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct Source {
    family: String,
    repository: String,
    commit: String,
    package: Option<String>,
    package_sha256: Option<String>,
    licence: String,
    licence_files: Vec<String>,
    files: BTreeMap<String, String>,
    #[serde(default)]
    patterns: Vec<String>,
}

/// Where each colour is: JSON pointers for "json", names for "named".
/// A list means the first that exists.
#[derive(Clone, Default, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct Mapping {
    background: Option<OneOrMore>,
    foreground: Option<OneOrMore>,
    cursor: Option<OneOrMore>,
    cursor_text: Option<OneOrMore>,
    selection_background: Option<OneOrMore>,
    selection_foreground: Option<OneOrMore>,
    #[serde(default)]
    palette: Vec<OneOrMore>,
}

#[derive(Clone, Deserialize)]
#[serde(untagged)]
enum OneOrMore {
    One(String),
    More(Vec<String>),
}

impl OneOrMore {
    fn candidates(&self) -> Vec<&str> {
        match self {
            OneOrMore::One(one) => vec![one],
            OneOrMore::More(more) => more.iter().map(String::as_str).collect(),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct ThemeEntry {
    name: String,
    source: String,
    file: String,
    format: Format,
    root: Option<String>,
    mapping: Option<String>,
    colours: Option<Mapping>,
    #[serde(default)]
    lines: Vec<[usize; 2]>,
    #[serde(default)]
    expect: BTreeMap<String, String>,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
enum Format {
    Ghostty,
    Json,
    Named,
}

fn main() {
    let crate_dir = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let catalogue_dir = crate_dir.join("catalogue");
    println!("cargo::rerun-if-changed=catalogue");
    println!("cargo::rerun-if-changed=src/rgb.rs");
    println!("cargo::rerun-if-changed=src/colours.rs");
    println!("cargo::rerun-if-changed=src/ghostty.rs");

    let text = read(&catalogue_dir.join("catalogue.toml"));
    let catalogue: Catalogue =
        toml::from_str(&text).unwrap_or_else(|e| fail(format!("catalogue.toml: {e}")));

    let upstream = catalogue_dir.join("upstream");
    check_hashes(&catalogue, &upstream);

    let mut names = HashMap::new();
    let mut themes = Vec::new();
    for entry in &catalogue.theme {
        if let Some(previous) = names.insert(entry.name.to_lowercase(), &entry.name) {
            fail(format!(
                "Theme `{}` is listed twice ({previous})",
                entry.name
            ));
        }
        let source = catalogue
            .source
            .get(&entry.source)
            .unwrap_or_else(|| fail(format!("{}: unknown source `{}`", entry.name, entry.source)));
        if !source.files.contains_key(&entry.file) {
            fail(format!(
                "{}: `{}` is not among source `{}`'s files",
                entry.name, entry.file, entry.source
            ));
        }
        let path = upstream.join(&entry.source).join(&entry.file);
        let contents = read(&path);
        let stated = match entry.format {
            Format::Ghostty => from_ghostty(entry, &contents),
            Format::Json => from_json(entry, &catalogue, &contents),
            Format::Named => from_named(entry, source, &contents),
        };
        if stated.background.is_none() || stated.foreground.is_none() {
            fail(format!("{}: no background or foreground", entry.name));
        }
        themes.push(stated);
    }

    let out = PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("catalogue.rs");
    std::fs::write(&out, generate(&catalogue, &themes))
        .unwrap_or_else(|e| fail(format!("{}: {e}", out.display())));
}

fn fail(message: String) -> ! {
    panic!("bundled Theme catalogue: {message}");
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|e| fail(format!("{}: {e}", path.display())))
}

fn check_hashes(catalogue: &Catalogue, upstream: &Path) {
    for (id, source) in &catalogue.source {
        if !source.repository.starts_with("https://github.com/") {
            fail(format!("source `{id}`: repository must be a GitHub URL"));
        }
        if source.commit.len() != 40 || !source.commit.bytes().all(|b| b.is_ascii_hexdigit()) {
            fail(format!("source `{id}`: commit must be a full commit hash"));
        }
        if source.package.is_some() != source.package_sha256.is_some() {
            fail(format!("source `{id}`: a package needs its SHA-256"));
        }
        for (file, expected) in &source.files {
            let bytes = std::fs::read(upstream.join(id).join(file))
                .unwrap_or_else(|e| fail(format!("source `{id}`, {file}: {e}")));
            let actual = hex(&Sha256::digest(&bytes));
            if &actual != expected {
                fail(format!(
                    "source `{id}`, {file}: SHA-256 is {actual}, catalogue.toml says {expected}"
                ));
            }
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

// ------------------------------------------------------------- formats --

fn from_ghostty(entry: &ThemeEntry, contents: &str) -> StatedColours {
    let file = ghostty::parse(contents);
    if let Some(error) = file.errors.first() {
        fail(format!(
            "{}: {} line {}: {}",
            entry.name, entry.file, error.line, error.message
        ));
    }
    file.colours
}

fn from_json(entry: &ThemeEntry, catalogue: &Catalogue, contents: &str) -> StatedColours {
    let document: serde_json::Value = serde_json::from_str(&strip_jsonc(contents))
        .unwrap_or_else(|e| fail(format!("{}: {}: {e}", entry.name, entry.file)));
    for (pointer, expected) in &entry.expect {
        let actual = document.pointer(pointer).and_then(|v| v.as_str());
        if actual != Some(expected) {
            fail(format!(
                "{}: expected {pointer} to be {expected:?}, found {actual:?}",
                entry.name
            ));
        }
    }
    let mapping = mapping(entry, catalogue);
    let root = entry.root.as_deref().unwrap_or("");
    // Colours with alpha are composited over the background, so it comes
    // first and must be opaque.
    let lookup = |field: &Option<OneOrMore>| -> Option<(Rgb, u8)> {
        let field = field.as_ref()?;
        field.candidates().iter().find_map(|pointer| {
            let value = document.pointer(&format!("{root}{pointer}"))?;
            let text = value
                .as_str()
                .unwrap_or_else(|| fail(format!("{}: {pointer} is not a string", entry.name)));
            Some(css_hex(text).unwrap_or_else(|| {
                fail(format!(
                    "{}: {pointer} = {text:?} is not a colour",
                    entry.name
                ))
            }))
        })
    };
    let background = match lookup(&mapping.background) {
        Some((colour, 0xff)) => colour,
        Some(_) => fail(format!("{}: the background is not opaque", entry.name)),
        None => fail(format!("{}: no background", entry.name)),
    };
    let over_background = |found: Option<(Rgb, u8)>| {
        found.map(|(colour, alpha)| background.mix(colour, f64::from(alpha) / 255.0))
    };
    let mut stated = StatedColours {
        background: Some(background),
        foreground: over_background(lookup(&mapping.foreground)),
        cursor: over_background(lookup(&mapping.cursor)),
        cursor_text: over_background(lookup(&mapping.cursor_text)),
        selection_background: over_background(lookup(&mapping.selection_background)),
        selection_foreground: over_background(lookup(&mapping.selection_foreground)).map(Some),
        palette: Vec::new(),
    };
    for (index, field) in mapping.palette.iter().enumerate() {
        let colour = over_background(lookup(&Some(field.clone()))).unwrap_or_else(|| {
            fail(format!(
                "{}: terminal colour {index} is missing",
                entry.name
            ))
        });
        stated.set_palette(index as u8, colour);
    }
    stated
}

fn mapping(entry: &ThemeEntry, catalogue: &Catalogue) -> Mapping {
    match (&entry.mapping, &entry.colours) {
        (Some(id), None) => catalogue
            .mapping
            .get(id)
            .cloned()
            .unwrap_or_else(|| fail(format!("{}: unknown mapping `{id}`", entry.name))),
        (None, Some(colours)) => colours.clone(),
        _ => fail(format!(
            "{}: give either `mapping` or [theme.colours]",
            entry.name
        )),
    }
}

/// `#rgb`, `#rgba`, `#rrggbb` or `#rrggbbaa`, as colour and alpha.
fn css_hex(text: &str) -> Option<(Rgb, u8)> {
    let digits = text.strip_prefix('#')?;
    if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let channel = |i: usize, width: usize| {
        let value = u8::from_str_radix(&digits[i * width..(i + 1) * width], 16).ok()?;
        Some(if width == 1 { value * 17 } else { value })
    };
    let (width, alpha) = match digits.len() {
        3 => (1, false),
        4 => (1, true),
        6 => (2, false),
        8 => (2, true),
        _ => return None,
    };
    let colour = Rgb::new(channel(0, width)?, channel(1, width)?, channel(2, width)?);
    Some((colour, if alpha { channel(3, width)? } else { 0xff }))
}

/// JSON with comments and trailing commas (VS Code's "JSONC") as plain JSON.
fn strip_jsonc(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut in_string = false;
    while let Some(c) = chars.next() {
        if in_string {
            out.push(c);
            match c {
                '\\' => out.extend(chars.next()),
                '"' => in_string = false,
                _ => {}
            }
            continue;
        }
        match (c, chars.peek()) {
            ('"', _) => {
                in_string = true;
                out.push(c);
            }
            ('/', Some('/')) => {
                for c in chars.by_ref() {
                    if c == '\n' {
                        out.push('\n');
                        break;
                    }
                }
            }
            ('/', Some('*')) => {
                chars.next();
                let mut previous = ' ';
                for c in chars.by_ref() {
                    if previous == '*' && c == '/' {
                        break;
                    }
                    previous = c;
                }
            }
            (',', _) => {
                // Drop the comma if only whitespace or comments lead to the
                // closing bracket: look ahead on a copy.
                let rest: String = chars.clone().collect();
                let next = strip_leading_space_and_comments(&rest);
                if !(next.starts_with('}') || next.starts_with(']')) {
                    out.push(c);
                }
            }
            _ => out.push(c),
        }
    }
    out
}

fn strip_leading_space_and_comments(mut text: &str) -> &str {
    loop {
        text = text.trim_start();
        if let Some(rest) = text.strip_prefix("//") {
            text = rest.split_once('\n').map_or("", |(_, after)| after);
        } else if let Some(rest) = text.strip_prefix("/*") {
            text = rest.split_once("*/").map_or("", |(_, after)| after);
        } else {
            return text;
        }
    }
}

fn from_named(entry: &ThemeEntry, source: &Source, contents: &str) -> StatedColours {
    let patterns: Vec<Regex> = source
        .patterns
        .iter()
        .map(|p| {
            Regex::new(p).unwrap_or_else(|e| fail(format!("{}: pattern {p:?}: {e}", entry.name)))
        })
        .collect();
    if patterns.is_empty() {
        fail(format!(
            "{}: source `{}` has no patterns",
            entry.name, entry.source
        ));
    }
    let wanted = |line: usize| {
        entry.lines.is_empty()
            || entry
                .lines
                .iter()
                .any(|&[first, last]| (first..=last).contains(&line))
    };
    let mut names: HashMap<String, (usize, String)> = HashMap::new();
    for (index, line) in contents.lines().enumerate() {
        let number = index + 1;
        if !wanted(number) {
            continue;
        }
        for pattern in &patterns {
            if let Some(found) = pattern.captures(line) {
                let (Some(name), Some(value)) = (found.get(1), found.get(2)) else {
                    fail(format!("{}: patterns need two groups", entry.name));
                };
                if let Some((previous, _)) = names.insert(
                    name.as_str().to_owned(),
                    (number, value.as_str().to_owned()),
                ) {
                    fail(format!(
                        "{}: `{}` is defined on lines {previous} and {number} of {}; narrow `lines`",
                        entry.name,
                        name.as_str(),
                        entry.file
                    ));
                }
            }
        }
    }
    let resolve = |field: &Option<OneOrMore>| -> Option<Rgb> {
        let field = field.as_ref()?;
        let name = match field {
            OneOrMore::One(name) => name.as_str(),
            OneOrMore::More(_) => fail(format!("{}: named colours take one name", entry.name)),
        };
        Some(resolve_name(entry, &names, name, 0))
    };
    let colours = entry
        .colours
        .clone()
        .unwrap_or_else(|| fail(format!("{}: [theme.colours] is missing", entry.name)));
    let mut stated = StatedColours {
        background: resolve(&colours.background),
        foreground: resolve(&colours.foreground),
        cursor: resolve(&colours.cursor),
        cursor_text: resolve(&colours.cursor_text),
        selection_background: resolve(&colours.selection_background),
        selection_foreground: resolve(&colours.selection_foreground).map(Some),
        palette: Vec::new(),
    };
    for (index, field) in colours.palette.iter().enumerate() {
        let colour = resolve(&Some(field.clone())).expect("a palette entry names a colour");
        stated.set_palette(index as u8, colour);
    }
    stated
}

fn resolve_name(
    entry: &ThemeEntry,
    names: &HashMap<String, (usize, String)>,
    name: &str,
    depth: usize,
) -> Rgb {
    if depth > 8 {
        fail(format!("{}: `{name}` refers to itself", entry.name));
    }
    let Some((_, value)) = names.get(name) else {
        fail(format!(
            "{}: `{name}` is not defined in {}",
            entry.name, entry.file
        ));
    };
    let hex = value.strip_prefix('#').unwrap_or(value);
    match css_hex(&format!("#{hex}")) {
        Some((colour, 0xff)) if hex.len() == 6 => colour,
        _ => resolve_name(entry, names, value, depth + 1),
    }
}

// ---------------------------------------------------------- generation --

fn generate(catalogue: &Catalogue, themes: &[StatedColours]) -> String {
    let ids: Vec<&String> = catalogue.source.keys().collect();
    let mut out = String::from("// Generated by build.rs from catalogue/catalogue.toml.\n\n");
    let _ = writeln!(out, "pub static SOURCES: [ThemeSource; {}] = [", ids.len());
    for (id, source) in &catalogue.source {
        let _ = writeln!(
            out,
            "    ThemeSource {{ id: {id:?}, family: {:?}, repository: {:?}, commit: {:?}, \
             package: {:?}, licence: {:?}, licence_files: &{:?} }},",
            source.family,
            source.repository,
            source.commit,
            source.package,
            source.licence,
            source.licence_files,
        );
    }
    out.push_str("];\n\n");

    let _ = writeln!(
        out,
        "pub(crate) static THEMES: [BundledData; {}] = [",
        themes.len()
    );
    for (entry, stated) in catalogue.theme.iter().zip(themes) {
        let source = ids.iter().position(|id| **id == entry.source).unwrap();
        let _ = writeln!(
            out,
            "    BundledData {{ name: {:?}, source: {source}, file: {:?}, stated: StatedData {{ \
             background: {}, foreground: {}, cursor: {}, cursor_text: {}, \
             selection_background: {}, selection_foreground: {}, palette: &[{}] }} }},",
            entry.name,
            entry.file,
            option(stated.background),
            option(stated.foreground),
            option(stated.cursor),
            option(stated.cursor_text),
            option(stated.selection_background),
            match stated.selection_foreground {
                None => "None".to_owned(),
                Some(inner) => format!("Some({})", option(inner)),
            },
            stated
                .palette
                .iter()
                .map(|(i, c)| format!("({i}, {})", colour(*c)))
                .collect::<Vec<_>>()
                .join(", "),
        );
    }
    out.push_str("];\n");
    out
}

fn colour(c: Rgb) -> String {
    format!("Rgb::new(0x{:02x}, 0x{:02x}, 0x{:02x})", c.r, c.g, c.b)
}

fn option(c: Option<Rgb>) -> String {
    match c {
        Some(c) => format!("Some({})", colour(c)),
        None => "None".to_owned(),
    }
}
