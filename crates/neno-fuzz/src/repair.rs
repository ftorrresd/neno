//! Making damaged saved files pass their checksums again, so that the
//! fuzzer also reaches what the checksums guard. Random damage rarely keeps
//! a CRC-32 right; a writer's bug, or damage before the checksum was taken,
//! would.

use serde_json::Value;

/// Fixes the checksum of a saved file's header (see
/// `neno_server::saved::FileHeader`), whatever its magic. Returns where the
/// header ends, if the file holds a whole one.
fn header(bytes: &mut [u8]) -> Option<usize> {
    let len = u32::from_be_bytes(bytes.get(8..12)?.try_into().unwrap()) as usize;
    let end = 12 + len;
    let crc = crc32fast::hash(bytes.get(..end)?);
    bytes
        .get_mut(end..end + 4)?
        .copy_from_slice(&crc.to_be_bytes());
    Some(end + 4)
}

/// Fixes a journal's header checksum and the checksum of every record,
/// finding the records by their length fields.
pub fn journal(bytes: &mut [u8]) {
    let Some(mut at) = header(bytes) else {
        return;
    };
    while let Some(len) = bytes.get(at..at + 4) {
        let len = u32::from_be_bytes(len.try_into().unwrap()) as usize;
        let end = at + 8 + len;
        if end > bytes.len() {
            break;
        }
        let mut crc = crc32fast::Hasher::new();
        crc.update(&bytes[at..at + 4]);
        crc.update(&bytes[at + 8..end]);
        bytes[at + 4..at + 8].copy_from_slice(&crc.finalize().to_be_bytes());
        at = end;
    }
}

/// Makes a snapshot file's header describe the data after it (its
/// `compressed_len` and `crc32`), then fixes the header's checksum.
pub fn snapshot(bytes: &[u8]) -> Vec<u8> {
    let mut fixed = bytes.to_vec();
    let Some(end) = header(&mut fixed) else {
        return fixed;
    };
    let json = &bytes[12..end - 4];
    let Ok(Value::Object(mut fields)) = serde_json::from_slice::<Value>(json) else {
        return fixed;
    };
    let data = &bytes[end..];
    fields.insert("compressed_len".into(), data.len().into());
    fields.insert("crc32".into(), crc32fast::hash(data).into());
    let json = serde_json::to_vec(&fields).expect("JSON");
    let mut fixed = Vec::with_capacity(json.len() + 16 + data.len());
    fixed.extend_from_slice(&bytes[..8]);
    fixed.extend_from_slice(&(json.len() as u32).to_be_bytes());
    fixed.extend_from_slice(&json);
    fixed.extend_from_slice(&[0; 4]);
    fixed.extend_from_slice(data);
    header(&mut fixed);
    fixed
}
