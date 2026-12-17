//! Just enough ELF reading to tell whether an executable is fully static.

/// Returns why `elf` is not a fully static x86-64 executable: an
/// interpreter, or any `DT_NEEDED` library. Empty means fully static.
pub fn static_problems(elf: &[u8]) -> Vec<String> {
    match read(elf) {
        Ok(problems) => problems,
        Err(message) => vec![message.to_owned()],
    }
}

const PT_DYNAMIC: u32 = 2;
const PT_INTERP: u32 = 3;
const DT_NULL: u64 = 0;
const DT_NEEDED: u64 = 1;
const DT_STRTAB: u64 = 5;
const EM_X86_64: u16 = 62;

fn read(elf: &[u8]) -> Result<Vec<String>, &'static str> {
    if elf.get(..4) != Some(b"\x7fELF") {
        return Err("not an ELF file");
    }
    if elf.get(4) != Some(&2) || elf.get(5) != Some(&1) {
        return Err("not a little-endian 64-bit ELF file");
    }
    if u16_at(elf, 18)? != EM_X86_64 {
        return Err("not an x86-64 ELF file");
    }
    let phoff = u64_at(elf, 32)? as usize;
    let phentsize = u16_at(elf, 54)? as usize;
    let phnum = u16_at(elf, 56)? as usize;

    let mut problems = Vec::new();
    let mut segments = Vec::new();
    let mut dynamic = None;
    for i in 0..phnum {
        let ph = phoff + i * phentsize;
        let kind = u32_at(elf, ph)?;
        let offset = u64_at(elf, ph + 8)?;
        let vaddr = u64_at(elf, ph + 16)?;
        let filesz = u64_at(elf, ph + 32)?;
        segments.push((vaddr, offset, filesz));
        match kind {
            PT_INTERP => problems.push("has a program interpreter (PT_INTERP)".to_owned()),
            PT_DYNAMIC => dynamic = Some((offset as usize, filesz as usize)),
            _ => {}
        }
    }

    // A static-pie executable has a dynamic section for its own relocations,
    // but must not need any library.
    if let Some((offset, size)) = dynamic {
        let mut needed = Vec::new();
        let mut strtab = None;
        for entry in (offset..offset + size).step_by(16) {
            let tag = u64_at(elf, entry)?;
            let value = u64_at(elf, entry + 8)?;
            match tag {
                DT_NULL => break,
                DT_NEEDED => needed.push(value),
                DT_STRTAB => strtab = Some(value),
                _ => {}
            }
        }
        for name_offset in needed {
            let name = strtab
                .and_then(|vaddr| file_offset(&segments, vaddr))
                .and_then(|table| c_string(elf, table + name_offset as usize))
                .unwrap_or("?");
            problems.push(format!("needs a shared library: {name}"));
        }
    }
    Ok(problems)
}

/// Maps a virtual address to a file offset through the loaded segments.
fn file_offset(segments: &[(u64, u64, u64)], vaddr: u64) -> Option<usize> {
    segments
        .iter()
        .find(|(start, _, size)| (*start..start + size).contains(&vaddr))
        .map(|(start, offset, _)| (vaddr - start + offset) as usize)
}

fn c_string(bytes: &[u8], at: usize) -> Option<&str> {
    let rest = bytes.get(at..)?;
    let end = rest.iter().position(|&b| b == 0)?;
    std::str::from_utf8(&rest[..end]).ok()
}

fn u16_at(bytes: &[u8], at: usize) -> Result<u16, &'static str> {
    Ok(u16::from_le_bytes(field(bytes, at)?))
}

fn u32_at(bytes: &[u8], at: usize) -> Result<u32, &'static str> {
    Ok(u32::from_le_bytes(field(bytes, at)?))
}

fn u64_at(bytes: &[u8], at: usize) -> Result<u64, &'static str> {
    Ok(u64::from_le_bytes(field(bytes, at)?))
}

fn field<const N: usize>(bytes: &[u8], at: usize) -> Result<[u8; N], &'static str> {
    bytes
        .get(at..at + N)
        .and_then(|slice| slice.try_into().ok())
        .ok_or("truncated ELF file")
}

#[cfg(test)]
mod tests {
    use super::static_problems;

    #[test]
    fn a_dynamically_linked_executable_is_reported_with_its_libraries() {
        // This test binary is linked against glibc dynamically.
        let elf = std::fs::read(std::env::current_exe().unwrap()).unwrap();

        let problems = static_problems(&elf);

        assert!(
            problems.iter().any(|p| p.contains("PT_INTERP")),
            "{problems:?}"
        );
        assert!(
            problems
                .iter()
                .any(|p| p.starts_with("needs a shared library: libc.so")),
            "{problems:?}"
        );
    }

    #[test]
    fn a_file_that_is_not_elf_is_reported() {
        assert_eq!(static_problems(b"#!/bin/sh\n"), ["not an ELF file"]);
    }
}
