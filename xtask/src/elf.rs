//! The ELF audits of the release binaries (spec: "CI checks on release
//! artifacts"; ADRs 0002, 0005, 0010, 0013, 0014).
//!
//! - The Client (`neno`) is a dynamic glibc executable. It may need only
//!   glibc's own libraries and `libgcc_s` ([`CLIENT_NEEDED`]); the display
//!   libraries that ADR 0010 allows are loaded with `dlopen`, so they must
//!   not be `DT_NEEDED` either. No symbol may need a glibc newer than 2.34
//!   (AlmaLinux 9).
//! - `neno-server` is fully static: no interpreter, no `DT_NEEDED`.
//! - Neither may run an instruction beyond the conservative x86-64 baseline
//!   (x86-64-v1: SSE2), except in code that checks the CPU first
//!   ([`DISPATCHED`]).
//! - Neither may contain a library that the ADRs forbid, linked statically
//!   ([`FORBIDDEN_SYMBOLS`]).
//!
//! Symbols come from the binary itself or, for a stripped binary, from its
//! separate debug file (`objcopy --only-keep-debug`), whose addresses are
//! the same.

use std::collections::{BTreeMap, BTreeSet};

use iced_x86::{CpuidFeature, Decoder, DecoderOptions, Instruction, Mnemonic};
use object::Endianness;
use object::elf::{self, FileHeader64};
use object::read::elf::{
    Dyn as _, FileHeader as _, ProgramHeader as _, SectionHeader as _, Sym as _,
};

/// The libraries the Client may name in `DT_NEEDED`: glibc's and
/// `libgcc_s` (ADR 0010). Display libraries are allowed too by the ADR, but
/// neno loads them with `dlopen` so that `neno --version` and `neno
/// --doctor` work without them.
pub const CLIENT_NEEDED: &[&str] = &[
    "libc.so.6",
    "libm.so.6",
    "libdl.so.2",
    "libpthread.so.0",
    "librt.so.1",
    "libutil.so.1",
    "ld-linux-x86-64.so.2",
    "libgcc_s.so.1",
];

/// The newest glibc the Client may need: AlmaLinux 9's.
pub const GLIBC_BASELINE: (u32, u32) = (2, 34);

/// Why a library is not allowed, by the start of its file name.
const FORBIDDEN_LIBRARIES: &[(&str, &str)] = &[
    ("libssl", "TLS and crypto libraries are bundled (ADR 0010)"),
    (
        "libcrypto",
        "TLS and crypto libraries are bundled (ADR 0010)",
    ),
    (
        "libgnutls",
        "TLS and crypto libraries are bundled (ADR 0010)",
    ),
    ("libsqlite", "neno uses no SQLite (ADRs 0005, 0013)"),
    (
        "libfontconfig",
        "fonts are found without fontconfig (ADRs 0010, 0014)",
    ),
    (
        "libfreetype",
        "fonts are drawn without FreeType (ADRs 0010, 0014)",
    ),
    ("libgtk", "neno draws its own widgets: no GTK (ADR 0014)"),
    ("libgdk", "neno draws its own widgets: no GTK (ADR 0014)"),
    ("libglib", "neno draws its own widgets: no GTK (ADR 0014)"),
    (
        "libgobject",
        "neno draws its own widgets: no GTK (ADR 0014)",
    ),
    ("libgio", "neno draws its own widgets: no GTK (ADR 0014)"),
    ("libQt", "neno draws its own widgets: no Qt (ADR 0014)"),
    (
        "libdbus",
        "D-Bus is spoken natively, without a library (ADR 0010)",
    ),
    (
        "libstdc++",
        "libstdc++ is not a runtime dependency (ADR 0010)",
    ),
    (
        "libwayland",
        "display libraries are loaded with dlopen, so neno starts without them (ADR 0010)",
    ),
    (
        "libxkbcommon",
        "display libraries are loaded with dlopen, so neno starts without them (ADR 0010)",
    ),
    (
        "libX",
        "display libraries are loaded with dlopen, so neno starts without them (ADR 0010)",
    ),
    (
        "libxcb",
        "display libraries are loaded with dlopen, so neno starts without them (ADR 0010)",
    ),
    (
        "libEGL",
        "display libraries are loaded with dlopen, so neno starts without them (ADR 0010)",
    ),
    (
        "libGL",
        "display libraries are loaded with dlopen, so neno starts without them (ADR 0010)",
    ),
    (
        "libvulkan",
        "display libraries are loaded with dlopen, so neno starts without them (ADR 0010)",
    ),
];

/// Symbols that betray a forbidden library linked statically: (name, what
/// it is). OpenSSL's names don't clash with AWS-LC's, which are prefixed.
pub const FORBIDDEN_SYMBOLS: &[(&str, &str)] = &[
    ("sqlite3_open", "SQLite (ADRs 0005, 0013)"),
    ("sqlite3_open_v2", "SQLite (ADRs 0005, 0013)"),
    ("SSL_CTX_new", "OpenSSL (ADR 0010)"),
    ("OPENSSL_init_ssl", "OpenSSL (ADR 0010)"),
    ("OPENSSL_init_crypto", "OpenSSL (ADR 0010)"),
    ("FT_Init_FreeType", "FreeType (ADRs 0010, 0014)"),
    ("FcInit", "fontconfig (ADRs 0010, 0014)"),
    ("FcConfigCreate", "fontconfig (ADRs 0010, 0014)"),
    ("gtk_init", "GTK (ADR 0014)"),
    ("g_main_loop_new", "GLib (ADR 0014)"),
    ("dbus_bus_get", "libdbus (ADR 0010)"),
];

/// Code allowed to use instructions beyond the baseline because it runs
/// only after checking that the CPU has them. Each pattern matches the
/// start of a demangled symbol name; `*` matches anything.
pub const DISPATCHED: &[Dispatched] = &[
    // Rust's standard library.
    dispatched(
        "core::core_arch::",
        "Rust's intrinsics carry #[target_feature]: only code that checked the CPU calls them",
    ),
    dispatched(
        "std_detect::",
        "Rust's CPU detection (is_x86_feature_detected!)",
    ),
    // libghostty-vt and what it bundles (both binaries).
    dispatched(
        "simdutf::",
        "simdutf picks its implementation by CPUID at run time",
    ),
    dispatched(
        "ghostty::N_",
        "Highway's dynamic dispatch in libghostty-vt: one copy per CPU target",
    ),
    dispatched("ghostty_hwy_", "Highway's CPU detection in libghostty-vt"),
    dispatched(
        "wuffs_*_x86_sse42",
        "Wuffs checks the CPU (wuffs_base__cpu_arch__have_*) first",
    ),
    dispatched(
        "wuffs_*_x86_avx2",
        "Wuffs checks the CPU (wuffs_base__cpu_arch__have_*) first",
    ),
    dispatched(
        "wuffs_*_bmi2",
        "Wuffs checks the CPU (wuffs_base__cpu_arch__have_*) first",
    ),
    // AWS-LC, russh's crypto (Client only). Its assembly's local labels
    // have no prefix.
    dispatched(
        "aws_lc_",
        "AWS-LC dispatches on OPENSSL_ia32cap_P, set from CPUID",
    ),
    dispatched(
        "_aesni_",
        "AWS-LC dispatches on OPENSSL_ia32cap_P, set from CPUID",
    ),
    dispatched(
        "_vpaes_",
        "AWS-LC dispatches on OPENSSL_ia32cap_P, set from CPUID",
    ),
    // Rust crates that check the CPU (cpufeatures or is_x86_feature_detected!).
    dispatched("aes::backends::", "aes checks the CPU with cpufeatures"),
    dispatched("<aes::backends::", "aes checks the CPU with cpufeatures"),
    dispatched(
        "chacha20::backends::",
        "chacha20 checks the CPU with cpufeatures",
    ),
    dispatched(
        "poly1305::backend::",
        "poly1305 checks the CPU with cpufeatures",
    ),
    dispatched(
        "<poly1305::backend::",
        "poly1305 checks the CPU with cpufeatures",
    ),
    dispatched(
        "polyval::backend::",
        "polyval checks the CPU with cpufeatures",
    ),
    dispatched(
        "sha1::compress::x86",
        "sha1 checks the CPU with cpufeatures",
    ),
    dispatched("sha2::sha256::x86", "sha2 checks the CPU with cpufeatures"),
    dispatched("sha2::sha512::x86", "sha2 checks the CPU with cpufeatures"),
    dispatched(
        "keccak::backends::x86",
        "keccak checks the CPU with cpufeatures",
    ),
    dispatched(
        "*ml_kem::algebra::*avx2",
        "ml-kem checks the CPU with cpufeatures",
    ),
    dispatched(
        "<argon2::Argon2>::compress::compress_avx2",
        "argon2 checks the CPU with cpufeatures",
    ),
    dispatched(
        "*curve25519_dalek::backend::vector::",
        "curve25519-dalek picks its vector backend with cpufeatures",
    ),
    dispatched("memchr::arch::", "memchr checks the CPU at run time"),
    dispatched(
        "simd_adler32::imp::",
        "simd-adler32 checks the CPU at run time",
    ),
    dispatched(
        "crc32fast::specialized::",
        "crc32fast checks the CPU at run time",
    ),
];

const fn dispatched(pattern: &'static str, why: &'static str) -> Dispatched {
    Dispatched { pattern, why }
}

/// Code that may use instructions beyond the baseline.
#[derive(Clone, Copy, Debug)]
pub struct Dispatched {
    /// Matches the start of a demangled symbol name; `*` matches anything.
    pub pattern: &'static str,
    /// What checks the CPU before this code runs.
    pub why: &'static str,
}

impl Dispatched {
    /// Whether `name` starts with something the pattern matches.
    pub fn matches(&self, name: &str) -> bool {
        let mut parts = self.pattern.split('*');
        let first = parts.next().unwrap_or_default();
        let Some(mut rest) = name.strip_prefix(first) else {
            return false;
        };
        for part in parts {
            match rest.find(part) {
                Some(at) => rest = &rest[at + part.len()..],
                None => return false,
            }
        }
        true
    }
}

/// The instruction-set features of x86-64-v1, the baseline every x86-64
/// CPU has (and instructions that need no feature at all).
const BASELINE: &[CpuidFeature] = &[
    CpuidFeature::INTEL8086,
    CpuidFeature::INTEL186,
    CpuidFeature::INTEL286,
    CpuidFeature::INTEL386,
    CpuidFeature::INTEL486,
    CpuidFeature::X64,
    CpuidFeature::CPUID,
    CpuidFeature::CMOV,
    CpuidFeature::CX8,
    CpuidFeature::FPU,
    CpuidFeature::FPU287,
    CpuidFeature::FPU387,
    CpuidFeature::FXSR,
    CpuidFeature::MMX,
    CpuidFeature::SSE,
    CpuidFeature::SSE2,
    CpuidFeature::SYSCALL,
    CpuidFeature::TSC,
    CpuidFeature::CLFSH,
    CpuidFeature::PAUSE,
    CpuidFeature::MULTIBYTENOP,
];

/// Which executable is audited.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    /// `neno`: dynamic glibc, [`CLIENT_NEEDED`] only, glibc 2.34.
    Client,
    /// `neno-server`: fully static.
    Server,
}

/// What the audit found wrong with one executable; empty means it passed.
/// `symbols` is the executable's debug file when it is stripped.
pub fn audit(
    role: Role,
    exe: &[u8],
    symbols: Option<&[u8]>,
    dispatched: &[Dispatched],
) -> Result<Vec<String>, String> {
    let elf = Elf::parse(exe)?;
    let symbol_file = match symbols {
        Some(bytes) => Elf::parse(bytes)?,
        None => Elf::parse(exe)?,
    };
    let mut problems = Vec::new();
    match role {
        Role::Client => {
            for library in elf.needed()? {
                if !CLIENT_NEEDED.contains(&library.as_str()) {
                    problems.push(format!(
                        "needs {library} (DT_NEEDED), which isn't on the Client's allowlist{}",
                        why_forbidden(&library)
                            .map(|why| format!(": {why}"))
                            .unwrap_or_default()
                    ));
                }
            }
            for requirement in elf.version_requirements()? {
                if let Some(problem) = requirement.problem() {
                    problems.push(problem);
                }
            }
        }
        Role::Server => problems.extend(elf.static_problems()?),
    }
    let names = symbol_file.function_symbols()?;
    if names.is_empty() {
        problems.push(
            "has no symbol table: audit it with its debug file, so code can be attributed"
                .to_owned(),
        );
    }
    for (name, what) in FORBIDDEN_SYMBOLS {
        if names.iter().any(|symbol| symbol.name == *name) {
            problems.push(format!("contains {what}: it defines {name}"));
        }
    }
    for finding in elf.instructions_beyond_baseline(&names)? {
        if !dispatched.iter().any(|d| d.matches(&finding.function)) {
            problems.push(finding.to_string());
        }
    }
    Ok(problems)
}

/// Code beyond the baseline, by function.
pub fn instructions_beyond_baseline(
    exe: &[u8],
    symbols: Option<&[u8]>,
) -> Result<Vec<Finding>, String> {
    let elf = Elf::parse(exe)?;
    let names = match symbols {
        Some(bytes) => Elf::parse(bytes)?.function_symbols()?,
        None => elf.function_symbols()?,
    };
    elf.instructions_beyond_baseline(&names)
}

fn why_forbidden(library: &str) -> Option<&'static str> {
    FORBIDDEN_LIBRARIES
        .iter()
        .find(|(prefix, _)| library.starts_with(prefix))
        .map(|(_, why)| *why)
}

/// One function that uses instructions beyond the baseline.
#[derive(Clone, Debug)]
pub struct Finding {
    /// Its demangled name, or `<address>` when no symbol covers it.
    pub function: String,
    /// The features it needs beyond the baseline.
    pub features: BTreeSet<String>,
    /// The first such instruction.
    pub example: String,
}

impl std::fmt::Display for Finding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "uses {} beyond the x86-64 baseline in {} (for example `{}`), and nothing checks the CPU first",
            self.features
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join(", "),
            self.function,
            self.example
        )
    }
}

/// A version of a library that an executable's symbols need.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VersionRequirement {
    pub library: String,
    pub version: String,
    /// The symbols that need it.
    pub symbols: Vec<String>,
}

impl VersionRequirement {
    /// Why the Client can't need this version: newer than glibc 2.34, or
    /// glibc's private interface.
    fn problem(&self) -> Option<String> {
        let too_new = |what: &str| {
            let symbols = if self.symbols.is_empty() {
                String::new()
            } else {
                format!(" for {}", self.symbols.join(", "))
            };
            Some(format!(
                "needs {} from {}{symbols}: {what}",
                self.version, self.library
            ))
        };
        if self.version == "GLIBC_PRIVATE" {
            return too_new("glibc's private interface changes with every glibc");
        }
        // Packed relative relocations (`-z pack-relative-relocs`) need 2.36.
        if self.version == "GLIBC_ABI_DT_RELR" {
            return too_new("packed relative relocations need glibc 2.36, newer than 2.34");
        }
        let numbers = self.version.strip_prefix("GLIBC_")?;
        let mut parts = numbers.split('.').map(|part| part.parse::<u32>().ok());
        let major = parts.next()??;
        let minor = parts.next().flatten().unwrap_or(0);
        if (major, minor) > GLIBC_BASELINE {
            return too_new(&format!(
                "newer than glibc {}.{} (AlmaLinux 9)",
                GLIBC_BASELINE.0, GLIBC_BASELINE.1
            ));
        }
        None
    }
}

/// A function symbol: where it is and its demangled name.
#[derive(Clone, Debug)]
pub struct FunctionSymbol {
    pub address: u64,
    pub size: u64,
    pub name: String,
    pub demangled: String,
}

struct Elf<'a> {
    data: &'a [u8],
    header: &'a FileHeader64<Endianness>,
    endian: Endianness,
}

type SectionTable<'a> = object::read::elf::SectionTable<'a, FileHeader64<Endianness>>;

fn err(error: object::read::Error) -> String {
    format!("reading the ELF file: {error}")
}

impl<'a> Elf<'a> {
    fn parse(data: &'a [u8]) -> Result<Elf<'a>, String> {
        if data.get(..4) != Some(b"\x7fELF") {
            return Err("not an ELF file".to_owned());
        }
        if data.get(4) != Some(&2) || data.get(5) != Some(&1) {
            return Err("not a little-endian 64-bit ELF file".to_owned());
        }
        let header = FileHeader64::<Endianness>::parse(data).map_err(err)?;
        let endian = header.endian().map_err(err)?;
        if header.e_machine(endian) != elf::EM_X86_64 {
            return Err("not an x86-64 ELF file".to_owned());
        }
        Ok(Elf {
            data,
            header,
            endian,
        })
    }

    fn sections(&self) -> Result<SectionTable<'a>, String> {
        self.header.sections(self.endian, self.data).map_err(err)
    }

    fn has_interpreter(&self) -> Result<bool, String> {
        let segments = self
            .header
            .program_headers(self.endian, self.data)
            .map_err(err)?;
        Ok(segments
            .iter()
            .any(|segment| segment.p_type(self.endian) == elf::PT_INTERP))
    }

    /// The `DT_NEEDED` libraries, in order.
    fn needed(&self) -> Result<Vec<String>, String> {
        let sections = self.sections()?;
        let Some((entries, link)) = sections.dynamic(self.endian, self.data).map_err(err)? else {
            return Ok(Vec::new());
        };
        let strings = sections
            .strings(self.endian, self.data, link)
            .map_err(err)?;
        let mut needed = Vec::new();
        for entry in entries {
            if entry.d_tag(self.endian) == elf::DT_NEEDED {
                let name = entry.string(self.endian, strings).map_err(err)?;
                needed.push(String::from_utf8_lossy(name).into_owned());
            }
        }
        Ok(needed)
    }

    fn static_problems(&self) -> Result<Vec<String>, String> {
        let mut problems = Vec::new();
        if self.has_interpreter()? {
            problems.push("has a program interpreter (PT_INTERP)".to_owned());
        }
        // A static-pie executable has a dynamic section for its own
        // relocations, but must not need any library.
        for library in self.needed()? {
            problems.push(format!("needs a shared library: {library}"));
        }
        Ok(problems)
    }

    /// Every symbol version the executable needs, with the symbols that
    /// need it, from `.gnu.version_r` and `.gnu.version`.
    fn version_requirements(&self) -> Result<Vec<VersionRequirement>, String> {
        let sections = self.sections()?;
        let Some((mut needs, link)) = sections.gnu_verneed(self.endian, self.data).map_err(err)?
        else {
            return Ok(Vec::new());
        };
        let strings = sections
            .strings(self.endian, self.data, link)
            .map_err(err)?;
        // Version index -> requirement.
        let mut requirements: BTreeMap<u16, VersionRequirement> = BTreeMap::new();
        while let Some((need, mut auxes)) = needs.next().map_err(err)? {
            let library =
                String::from_utf8_lossy(need.file(self.endian, strings).map_err(err)?).into_owned();
            while let Some(aux) = auxes.next().map_err(err)? {
                let version = String::from_utf8_lossy(aux.name(self.endian, strings).map_err(err)?)
                    .into_owned();
                requirements.insert(
                    aux.vna_other(self.endian).index().0,
                    VersionRequirement {
                        library: library.clone(),
                        version,
                        symbols: Vec::new(),
                    },
                );
            }
        }
        if let Some(versions) = sections.versions(self.endian, self.data).map_err(err)? {
            let symbols = sections
                .symbols(self.endian, self.data, elf::SHT_DYNSYM)
                .map_err(err)?;
            for (index, symbol) in symbols.enumerate() {
                if !symbol.is_undefined(self.endian) {
                    continue;
                }
                let version = versions.version_index(self.endian, index).index().0;
                if let Some(requirement) = requirements.get_mut(&version) {
                    let name = symbol.name(self.endian, symbols.strings()).map_err(err)?;
                    requirement
                        .symbols
                        .push(String::from_utf8_lossy(name).into_owned());
                }
            }
        }
        Ok(requirements.into_values().collect())
    }

    /// The function symbols of `.symtab`, sorted by address.
    fn function_symbols(&self) -> Result<Vec<FunctionSymbol>, String> {
        let sections = self.sections()?;
        let symbols = sections
            .symbols(self.endian, self.data, elf::SHT_SYMTAB)
            .map_err(err)?;
        let mut functions = Vec::new();
        for symbol in symbols.iter() {
            if symbol.st_type() != elf::STT_FUNC || symbol.is_undefined(self.endian) {
                continue;
            }
            let name = symbol.name(self.endian, symbols.strings()).map_err(err)?;
            let name = String::from_utf8_lossy(name).into_owned();
            functions.push(FunctionSymbol {
                address: symbol.st_value(self.endian),
                size: symbol.st_size(self.endian),
                demangled: demangle(&name),
                name,
            });
        }
        functions.sort_by_key(|function| (function.address, std::cmp::Reverse(function.size)));
        Ok(functions)
    }

    /// Decodes every function in the executable sections and reports those
    /// with instructions beyond [`BASELINE`]. Code that no function symbol
    /// covers is decoded too, attributed to the nearest symbol before it.
    fn instructions_beyond_baseline(
        &self,
        functions: &[FunctionSymbol],
    ) -> Result<Vec<Finding>, String> {
        let sections = self.sections()?;
        let mut findings: BTreeMap<String, Finding> = BTreeMap::new();
        for section in sections.iter() {
            if section.sh_type(self.endian) != elf::SHT_PROGBITS
                || !section.sh_flags(self.endian).contains(elf::SHF_EXECINSTR)
            {
                continue;
            }
            let start = section.sh_addr(self.endian);
            let code = section.data(self.endian, self.data).map_err(err)?;
            scan(start, code, functions, &mut findings);
        }
        Ok(findings.into_values().collect())
    }
}

/// Decodes `code` (loaded at `start`) and adds every function that uses a
/// feature beyond the baseline to `findings`.
fn scan(
    start: u64,
    code: &[u8],
    functions: &[FunctionSymbol],
    findings: &mut BTreeMap<String, Finding>,
) {
    let end = start + code.len() as u64;
    // Decode function by function, so data between functions (constants
    // in hand-written assembly) is not read as code; then the gaps.
    let mut ranges: Vec<(u64, u64, String)> = Vec::new();
    let mut covered = start;
    let mut last_name = String::new();
    for function in functions {
        let (from, to) = (function.address, function.address + function.size.max(1));
        if to <= start || from >= end {
            continue;
        }
        if from > covered {
            ranges.push((
                covered,
                from,
                format!("code after {}", or_start(&last_name)),
            ));
        }
        let from = from.max(covered);
        if to > from {
            ranges.push((from, to.min(end), function.demangled.clone()));
            covered = to.min(end);
        }
        last_name = function.demangled.clone();
    }
    if covered < end {
        ranges.push((covered, end, format!("code after {}", or_start(&last_name))));
    }
    let mut instruction = Instruction::default();
    for (from, to, name) in ranges {
        let bytes = &code[(from - start) as usize..(to - start) as usize];
        let mut decoder = Decoder::with_ip(64, bytes, from, DecoderOptions::NONE);
        while decoder.can_decode() {
            decoder.decode_out(&mut instruction);
            if instruction.is_invalid() || runs_on_the_baseline(&instruction) {
                continue;
            }
            let extra: Vec<&CpuidFeature> = instruction
                .cpuid_features()
                .iter()
                .filter(|feature| !BASELINE.contains(feature))
                .collect();
            if extra.is_empty() {
                continue;
            }
            let finding = findings.entry(name.clone()).or_insert_with(|| Finding {
                function: name.clone(),
                features: BTreeSet::new(),
                example: format!("{instruction}"),
            });
            for feature in extra {
                finding.features.insert(format!("{feature:?}"));
            }
        }
    }
}

/// Instructions with a feature of their own that every x86-64 CPU still
/// runs: `tzcnt` is encoded as `rep bsf`, which CPUs without BMI1 run as
/// `bsf` (compilers emit it for the baseline where the two agree, a
/// non-zero input), and `endbr64` is a NOP without CET.
fn runs_on_the_baseline(instruction: &Instruction) -> bool {
    matches!(
        instruction.mnemonic(),
        Mnemonic::Tzcnt | Mnemonic::Endbr64 | Mnemonic::Endbr32
    )
}

fn or_start(name: &str) -> &str {
    if name.is_empty() {
        "the section start"
    } else {
        name
    }
}

/// A readable name: Rust symbols demangled (without the hash), C++ nested
/// names as `a::b::c`, others as they are.
pub fn demangle(name: &str) -> String {
    if let Ok(demangled) = rustc_demangle::try_demangle(name) {
        return format!("{demangled:#}");
    }
    if let Some(nested) = name.strip_prefix("_ZN") {
        let mut parts = Vec::new();
        let mut rest = nested.trim_start_matches(['K', 'V', 'r']);
        loop {
            let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
            if digits == 0 {
                break;
            }
            let Ok(length) = rest[..digits].parse::<usize>() else {
                break;
            };
            let Some(part) = rest.get(digits..digits + length) else {
                break;
            };
            parts.push(part);
            rest = &rest[digits + length..];
        }
        if !parts.is_empty() {
            return parts.join("::");
        }
    }
    if let Some(plain) = name.strip_prefix("_Z") {
        let digits = plain.bytes().take_while(u8::is_ascii_digit).count();
        if let Ok(length) = plain[..digits].parse::<usize>()
            && let Some(part) = plain.get(digits..digits + length)
        {
            return part.to_owned();
        }
    }
    name.to_owned()
}

#[cfg(test)]
mod tests {
    //! Each test builds a small executable with the pinned Zig, the way the
    //! release's C code is built, and audits it.

    use super::{DISPATCHED, Dispatched, Elf, Role, audit};
    use crate::toolchains;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    const GLIBC: &str = "x86_64-linux-gnu.2.34";
    const MUSL: &str = "x86_64-linux-musl";

    /// Compiles `source` (C) for `target` with `args`, returns the ELF file.
    fn build(dir: &Path, target: &str, source: &str, args: &[&str]) -> Vec<u8> {
        let c = dir.join("main.c");
        let out = dir.join("main");
        std::fs::write(&c, source).unwrap();
        run(Command::new(toolchains::zig().unwrap())
            .args(["cc", "-target", target, "-mcpu=baseline", "-O1", "-o"])
            .arg(&out)
            .arg(&c)
            .args(args));
        std::fs::read(&out).unwrap()
    }

    /// A shared library with the given soname that defines `function`.
    fn shared_library(dir: &Path, soname: &str, function: &str) -> PathBuf {
        let c = dir.join("library.c");
        let out = dir.join("libstub.so");
        std::fs::write(&c, format!("int {function}(void) {{ return 0; }}\n")).unwrap();
        run(Command::new(toolchains::zig().unwrap())
            .args(["cc", "-target", GLIBC, "-shared", "-fPIC", "-o"])
            .arg(&out)
            .arg(format!("-Wl,-soname,{soname}"))
            .arg(&c));
        out
    }

    fn run(command: &mut Command) {
        let output = command.output().unwrap();
        assert!(
            output.status.success(),
            "{command:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn client(elf: &[u8]) -> Vec<String> {
        audit(Role::Client, elf, None, DISPATCHED).unwrap()
    }

    fn server(elf: &[u8]) -> Vec<String> {
        audit(Role::Server, elf, None, DISPATCHED).unwrap()
    }

    const HELLO: &str = "#include <stdio.h>\nint main(void) { puts(\"hi\"); return 0; }\n";

    #[test]
    fn a_client_that_needs_only_glibc_2_34_passes() {
        let dir = tempfile::tempdir().unwrap();

        let elf = build(dir.path(), GLIBC, HELLO, &[]);

        assert_eq!(client(&elf), Vec::<String>::new());
    }

    #[test]
    fn a_client_that_needs_a_forbidden_library_fails_and_says_why() {
        for (soname, function, why) in [
            ("libsqlite3.so.0", "sqlite3_libversion_number", "no SQLite"),
            ("libssl.so.3", "SSL_is_server", "TLS and crypto"),
            ("libfontconfig.so.1", "FcGetVersion", "without fontconfig"),
            ("libgtk-3.so.0", "gtk_get_major_version", "no GTK"),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let library = shared_library(dir.path(), soname, function);
            let source =
                format!("int {function}(void);\nint main(void) {{ return {function}(); }}\n");

            let elf = build(dir.path(), GLIBC, &source, &[library.to_str().unwrap()]);

            let problems = client(&elf);
            assert_eq!(problems.len(), 1, "{problems:?}");
            assert!(
                problems[0].starts_with(&format!("needs {soname} (DT_NEEDED)")),
                "{problems:?}"
            );
            assert!(problems[0].contains(why), "{problems:?}");
        }
    }

    #[test]
    fn a_client_must_load_display_libraries_with_dlopen() {
        let dir = tempfile::tempdir().unwrap();
        let library = shared_library(dir.path(), "libwayland-client.so.0", "wl_display_connect");
        let source =
            "int wl_display_connect(void);\nint main(void) { return wl_display_connect(); }\n";

        let elf = build(dir.path(), GLIBC, source, &[library.to_str().unwrap()]);

        let problems = client(&elf);
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].contains("loaded with dlopen"), "{problems:?}");
    }

    #[test]
    fn a_client_that_needs_a_glibc_newer_than_2_34_fails_naming_the_symbol() {
        let dir = tempfile::tempdir().unwrap();
        // arc4random came with glibc 2.36.
        let source = "#include <stdlib.h>\nint main(void) { return (int)arc4random(); }\n";

        let elf = build(dir.path(), "x86_64-linux-gnu.2.36", source, &[]);

        assert_eq!(
            client(&elf),
            ["needs GLIBC_2.36 from libc.so.6 for arc4random: newer than glibc 2.34 (AlmaLinux 9)"]
        );
    }

    const AVX2: &str = "\
#include <immintrin.h>
__attribute__((target(\"avx2\"), noinline))
void add_avx2(int *out, const int *a, const int *b) {
    __m256i x = _mm256_loadu_si256((const __m256i *)a);
    __m256i y = _mm256_loadu_si256((const __m256i *)b);
    _mm256_storeu_si256((__m256i *)out, _mm256_add_epi32(x, y));
}
int main(int argc, char **argv) {
    int a[8] = {argc}, b[8] = {argc}, out[8];
    add_avx2(out, a, b);
    return out[0];
}
";

    #[test]
    fn instructions_beyond_the_baseline_fail_naming_the_function() {
        let dir = tempfile::tempdir().unwrap();

        let elf = build(dir.path(), MUSL, AVX2, &["-static"]);

        let problems = server(&elf);
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(
            problems[0].starts_with(
                "uses AVX, AVX2 beyond the x86-64 baseline in add_avx2 (for example `v"
            ),
            "{problems:?}"
        );
    }

    #[test]
    fn instructions_beyond_the_baseline_pass_in_code_that_checks_the_cpu() {
        let dir = tempfile::tempdir().unwrap();
        let elf = build(dir.path(), MUSL, AVX2, &["-static"]);
        let dispatched = [Dispatched {
            pattern: "add_*2",
            why: "the test says so",
        }];

        let problems = audit(Role::Server, &elf, None, &dispatched).unwrap();

        assert_eq!(problems, Vec::<String>::new());
    }

    #[test]
    fn a_static_musl_server_passes() {
        let dir = tempfile::tempdir().unwrap();

        let elf = build(dir.path(), MUSL, HELLO, &["-static"]);

        assert_eq!(server(&elf), Vec::<String>::new());
    }

    #[test]
    fn a_dynamic_server_fails_with_its_interpreter_and_libraries() {
        let dir = tempfile::tempdir().unwrap();

        let elf = build(dir.path(), GLIBC, HELLO, &[]);

        let problems = server(&elf);
        assert!(
            problems.contains(&"has a program interpreter (PT_INTERP)".to_owned()),
            "{problems:?}"
        );
        assert!(
            problems.contains(&"needs a shared library: libc.so.6".to_owned()),
            "{problems:?}"
        );
        assert_eq!(
            Elf::parse(&elf).unwrap().static_problems().unwrap(),
            problems
        );
    }

    #[test]
    fn a_forbidden_library_linked_statically_fails() {
        let dir = tempfile::tempdir().unwrap();
        let source = "int FT_Init_FreeType(void *library) { return library != 0; }\n\
                      int main(void) { return FT_Init_FreeType(0); }\n";

        let elf = build(dir.path(), MUSL, source, &["-static"]);

        assert_eq!(
            server(&elf),
            ["contains FreeType (ADRs 0010, 0014): it defines FT_Init_FreeType"]
        );
    }

    #[test]
    fn a_stripped_executable_needs_its_debug_file() {
        let dir = tempfile::tempdir().unwrap();

        let elf = build(dir.path(), MUSL, HELLO, &["-static", "-s"]);

        assert_eq!(
            server(&elf),
            ["has no symbol table: audit it with its debug file, so code can be attributed"]
        );
    }

    #[test]
    fn a_file_that_is_not_elf_is_reported() {
        assert_eq!(
            audit(Role::Client, b"#!/bin/sh\n", None, DISPATCHED).unwrap_err(),
            "not an ELF file"
        );
    }

    #[test]
    fn dispatched_patterns_match_the_start_of_names_with_wildcards() {
        let wuffs = Dispatched {
            pattern: "wuffs_*_x86_avx2",
            why: "",
        };
        assert!(wuffs.matches("wuffs_jpeg__decoder__decode_idct_x86_avx2"));
        assert!(!wuffs.matches("wuffs_jpeg__decoder__decode_idct"));
        assert!(!wuffs.matches("my_wuffs_x86_avx2"));
    }
}
