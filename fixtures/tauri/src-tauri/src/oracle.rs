#![allow(dead_code)]
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::Read;
use std::path::Path;

const MAX_ORACLE_STATE_BYTES: usize = 256 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct PersistedOrder {
    pub order_id: String,
    pub customer_name: String,
    pub department: String,
    pub amount_minor: i64,
    pub discount_minor: i64,
    pub saved_total_minor: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct PersistedTargetState {
    pub schema_version: u32,
    pub authenticated: bool,
    pub authenticated_user: Option<String>,
    pub last_broken_mode: Option<String>,
    pub orders: Vec<PersistedOrder>,
}

/// Narrow fixture-specific read-only oracle inspecting the persisted target MCP state file (bounded).
pub fn read_persisted_state_readonly(state_path: &Path) -> Result<PersistedTargetState, String> {
    let file = File::open(state_path)
        .map_err(|e| format!("oracle failed opening '{}': {e}", state_path.display()))?;
    let total_len = file
        .metadata()
        .map_err(|e| format!("oracle failed reading metadata: {e}"))?
        .len();
    if total_len > MAX_ORACLE_STATE_BYTES as u64 {
        return Err(format!(
            "oracle state file exceeded {MAX_ORACLE_STATE_BYTES} byte bound"
        ));
    }
    let mut buf = Vec::with_capacity(total_len as usize);
    file.take((MAX_ORACLE_STATE_BYTES + 1) as u64)
        .read_to_end(&mut buf)
        .map_err(|e| format!("oracle failed reading '{}': {e}", state_path.display()))?;
    if buf.len() > MAX_ORACLE_STATE_BYTES {
        return Err(format!(
            "oracle state file exceeded {MAX_ORACLE_STATE_BYTES} byte bound"
        ));
    }
    serde_json::from_slice::<PersistedTargetState>(&buf)
        .map_err(|e| format!("oracle failed parsing state JSON: {e}"))
}
