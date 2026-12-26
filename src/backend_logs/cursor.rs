use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// Maximum bytes read in a single incremental delta pass (256 KiB).
pub const MAX_DELTA_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogCursor {
    pub path: PathBuf,
    pub byte_offset: u64,
    pub generation: u64,
}

impl LogCursor {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            byte_offset: 0,
            generation: 0,
        }
    }
}

#[derive(Debug, Clone)]
pub struct DeltaChunk {
    pub text: String,
    pub bytes_read: usize,
    pub rotated: bool,
    pub truncated: bool,
    pub new_offset: u64,
}

pub fn validate_safe_log_path(path: &Path) -> Result<PathBuf, String> {
    if path.as_os_str().is_empty() {
        return Err("log path must not be empty".to_string());
    }
    let meta = fs::symlink_metadata(path)
        .map_err(|e| format!("cannot stat log file '{}': {e}", path.display()))?;
    if meta.file_type().is_symlink() {
        return Err(format!("refusing symlinked log file '{}'", path.display()));
    }
    if !meta.is_file() {
        return Err(format!(
            "log path '{}' is not a regular file",
            path.display()
        ));
    }
    fs::canonicalize(path)
        .map_err(|e| format!("cannot canonicalize log file '{}': {e}", path.display()))
}

/// Reads only the newly appended bytes since `cursor.byte_offset` (O(delta) I/O),
/// resetting cleanly on log rotation/truncation and capping reads at `max_bytes`.
pub fn read_delta(cursor: &mut LogCursor, max_bytes: usize) -> Result<DeltaChunk, String> {
    let canonical = validate_safe_log_path(&cursor.path)?;
    let mut file = File::open(&canonical)
        .map_err(|e| format!("failed opening log file '{}': {e}", canonical.display()))?;
    let total_len = file
        .metadata()
        .map_err(|e| format!("failed reading log metadata: {e}"))?
        .len();

    let mut rotated = false;
    if total_len < cursor.byte_offset {
        cursor.byte_offset = 0;
        cursor.generation = cursor.generation.saturating_add(1);
        rotated = true;
    }

    let available = total_len.saturating_sub(cursor.byte_offset);
    if available == 0 {
        return Ok(DeltaChunk {
            text: String::new(),
            bytes_read: 0,
            rotated,
            truncated: false,
            new_offset: cursor.byte_offset,
        });
    }

    let cap = max_bytes.min(MAX_DELTA_BYTES) as u64;
    let to_read = available.min(cap) as usize;
    let truncated = available > cap;

    file.seek(SeekFrom::Start(cursor.byte_offset))
        .map_err(|e| format!("failed seeking log file: {e}"))?;
    let mut buf = vec![0u8; to_read];
    let mut read_total = 0usize;
    while read_total < to_read {
        let n = file
            .read(&mut buf[read_total..])
            .map_err(|e| format!("failed reading log delta: {e}"))?;
        if n == 0 {
            break;
        }
        read_total += n;
    }
    buf.truncate(read_total);

    // Avoid splitting a partial trailing line unless the buffer itself is a single huge line.
    let usable_len = if truncated {
        buf.iter()
            .rposition(|&b| b == b'\n')
            .map(|idx| idx + 1)
            .unwrap_or(read_total)
    } else {
        read_total
    };

    cursor.byte_offset = cursor.byte_offset.saturating_add(usable_len as u64);
    let text = String::from_utf8_lossy(&buf[..usable_len]).into_owned();
    Ok(DeltaChunk {
        text,
        bytes_read: usable_len,
        rotated,
        truncated,
        new_offset: cursor.byte_offset,
    })
}
