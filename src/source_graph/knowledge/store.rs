use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::time::Duration;

use rusqlite::{
    Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior, params,
};

use super::Snapshot;

const EXTENSION_VERSION: &str = "1";
const META_KEY_VERSION: &str = "extension_version";
const BUSY_TIMEOUT: Duration = Duration::from_millis(5_000);
const MAX_PAYLOAD_BYTES: usize = 8 * 1024 * 1024;

const TABLE_META: &str = "graph_ext_meta";
const TABLE_SNAPSHOTS: &str = "graph_ext_snapshots";
const TABLE_HEADS: &str = "graph_ext_heads";
const TABLE_NODES: &str = "graph_ext_nodes";
const TABLE_EDGES: &str = "graph_ext_edges";

const SCHEMA_SQL: &str = "
CREATE TABLE IF NOT EXISTS graph_ext_meta (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS graph_ext_snapshots (
    scope TEXT NOT NULL,
    commit_id TEXT NOT NULL,
    revision TEXT NOT NULL,
    digest TEXT NOT NULL,
    payload BLOB NOT NULL,
    PRIMARY KEY (scope, commit_id, revision)
);

CREATE TABLE IF NOT EXISTS graph_ext_heads (
    scope TEXT NOT NULL,
    commit_id TEXT NOT NULL,
    revision TEXT NOT NULL,
    PRIMARY KEY (scope, commit_id)
);
CREATE TABLE IF NOT EXISTS graph_ext_nodes (
    scope TEXT NOT NULL,
    commit_id TEXT NOT NULL,
    revision TEXT NOT NULL,
    node_id TEXT NOT NULL,
    node_kind TEXT NOT NULL,
    payload TEXT NOT NULL,
    PRIMARY KEY (scope, commit_id, revision, node_id)
);
CREATE TABLE IF NOT EXISTS graph_ext_edges (
    scope TEXT NOT NULL,
    commit_id TEXT NOT NULL,
    revision TEXT NOT NULL,
    edge_id INTEGER NOT NULL,
    from_id TEXT NOT NULL,
    to_id TEXT NOT NULL,
    relation TEXT NOT NULL,
    payload TEXT NOT NULL,
    PRIMARY KEY (scope, commit_id, revision, edge_id)
);
CREATE INDEX IF NOT EXISTS graph_ext_edges_to ON graph_ext_edges(scope, commit_id, revision, to_id);
";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SchemaState {
    Missing,
    Partial,
    Present,
}

struct BoundedWriter {
    buf: Vec<u8>,
    limit: usize,
}

impl BoundedWriter {
    fn new(limit: usize) -> Self {
        Self {
            buf: Vec::new(),
            limit,
        }
    }

    fn into_inner(self) -> Vec<u8> {
        self.buf
    }
}

impl Write for BoundedWriter {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let remaining = self.limit.saturating_sub(self.buf.len());
        if data.len() > remaining {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "serialized snapshot exceeds maximum payload size of {} bytes",
                    self.limit
                ),
            ));
        }
        self.buf.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(super) fn read(db: &Path, scope: &str, commit: &str) -> Result<Option<Snapshot>, String> {
    if !validate_existing_db_path(db)? {
        return Ok(None);
    }

    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let conn = Connection::open_with_flags(db, flags)
        .map_err(|e| format!("failed to open sqlite database {}: {e}", db.display()))?;
    conn.busy_timeout(BUSY_TIMEOUT)
        .map_err(|e| format!("failed to set sqlite busy timeout: {e}"))?;

    match inspect_schema(&conn)? {
        SchemaState::Missing => return Ok(None),
        SchemaState::Partial => {
            return Err("incomplete graph extension schema in database".to_string());
        }
        SchemaState::Present => {}
    }

    verify_extension_version(&conn)?;
    read_head_snapshot(&conn, scope, commit)
}

pub(super) fn update(
    db: &Path,
    scope: &str,
    commit: &str,
    apply: impl FnOnce(Option<Snapshot>) -> Result<Snapshot, String>,
) -> Result<Snapshot, String> {
    let _ = validate_existing_db_path(db)?;

    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE
        | OpenFlags::SQLITE_OPEN_CREATE
        | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let mut conn = Connection::open_with_flags(db, flags)
        .map_err(|e| format!("failed to open sqlite database {}: {e}", db.display()))?;
    conn.busy_timeout(BUSY_TIMEOUT)
        .map_err(|e| format!("failed to set sqlite busy timeout: {e}"))?;

    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|e| format!("failed to start immediate transaction: {e}"))?;

    ensure_schema(&tx)?;
    let current = if let Some(current) = read_head_snapshot(&tx, scope, commit)? {
        Some(current)
    } else {
        let previous: Option<String> = tx.query_row(
            "SELECT commit_id FROM graph_ext_snapshots WHERE scope=?1 ORDER BY rowid DESC LIMIT 1",
            params![scope], |row| row.get(0),
        ).optional().map_err(|err| err.to_string())?;
        if let Some(previous) = previous {
            read_head_snapshot(&tx, scope, &previous)?
        } else {
            None
        }
    };
    let next = apply(current)?;

    validate_snapshot_identity(&next, scope, commit)?;

    let mut envelope = next.clone();
    envelope.nodes.clear();
    envelope.edges.clear();
    let payload = serialize_bounded(&envelope)?;
    let digest = super::digest(&payload);

    if persist_snapshot(&tx, scope, commit, &next.revision, &digest, &payload)? {
        write_graph(&tx, &next)?;
    } else if read_head_snapshot(&tx, scope, commit)?.as_ref() != Some(&next) {
        return Err("The existing immutable graph differs from the synced content.".into());
    }
    let db_size: i64 = tx.query_row("SELECT (SELECT page_count FROM pragma_page_count) * (SELECT page_size FROM pragma_page_size)", [], |row| row.get(0))
        .map_err(|err| err.to_string())?;
    if db_size > 128 * 1024 * 1024 {
        return Err("Knowledge graph storage exceeds its bound.".into());
    }

    tx.commit()
        .map_err(|e| format!("failed to commit graph snapshot transaction: {e}"))?;

    Ok(next)
}

/// Rejects symlinked or non-regular database paths to prevent redirected DB access.
/// Returns `Ok(false)` when the path does not exist yet.
fn validate_existing_db_path(db: &Path) -> Result<bool, String> {
    match fs::symlink_metadata(db) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(format!(
                    "refusing redirected symlinked database path: {}",
                    db.display()
                ));
            }
            if !meta.file_type().is_file() {
                return Err(format!(
                    "database path is not a regular file: {}",
                    db.display()
                ));
            }
            Ok(true)
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(err) => Err(format!(
            "failed to inspect database path {}: {err}",
            db.display()
        )),
    }
}

fn inspect_schema(conn: &Connection) -> Result<SchemaState, String> {
    let tables = [
        TABLE_META,
        TABLE_SNAPSHOTS,
        TABLE_HEADS,
        TABLE_NODES,
        TABLE_EDGES,
    ];
    let mut found = 0usize;

    for table in tables {
        let exists: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
                params![table],
                |row| row.get(0),
            )
            .map_err(|e| format!("failed to inspect sqlite_master for {table}: {e}"))?;
        if exists {
            found += 1;
        }
    }

    match found {
        0 => Ok(SchemaState::Missing),
        n if n == tables.len() => Ok(SchemaState::Present),
        _ => Ok(SchemaState::Partial),
    }
}

fn verify_extension_version(conn: &Connection) -> Result<(), String> {
    let version: Option<String> = conn
        .query_row(
            "SELECT value FROM graph_ext_meta WHERE key = ?1",
            params![META_KEY_VERSION],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| format!("failed to read graph extension version: {e}"))?;

    match version.as_deref() {
        Some(EXTENSION_VERSION) => Ok(()),
        Some(other) => Err(format!(
            "unsupported graph extension version {other:?}; expected {EXTENSION_VERSION:?}"
        )),
        None => Err("missing graph extension version metadata".to_string()),
    }
}

fn ensure_schema(tx: &Transaction<'_>) -> Result<(), String> {
    match inspect_schema(tx)? {
        SchemaState::Missing => {
            tx.execute_batch(SCHEMA_SQL)
                .map_err(|e| format!("failed to initialize graph extension schema: {e}"))?;
            tx.execute(
                "INSERT INTO graph_ext_meta (key, value) VALUES (?1, ?2)",
                params![META_KEY_VERSION, EXTENSION_VERSION],
            )
            .map_err(|e| format!("failed to write graph extension version metadata: {e}"))?;
            Ok(())
        }
        SchemaState::Partial => Err("incomplete graph extension schema in database".to_string()),
        SchemaState::Present => verify_extension_version(tx),
    }
}

fn read_head_snapshot(
    conn: &Connection,
    scope: &str,
    commit: &str,
) -> Result<Option<Snapshot>, String> {
    let head_rev: Option<String> = conn
        .query_row(
            "SELECT revision FROM graph_ext_heads WHERE scope = ?1 AND commit_id = ?2",
            params![scope, commit],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| format!("failed to query graph head pointer: {e}"))?;

    let Some(revision) = head_rev else {
        return Ok(None);
    };

    let payload_len: Option<i64> = conn
        .query_row(
            "SELECT length(CAST(payload AS BLOB)) FROM graph_ext_snapshots
             WHERE scope = ?1 AND commit_id = ?2 AND revision = ?3",
            params![scope, commit, revision],
            |row| row.get(0),
        )
        .optional()
        .map_err(|e| format!("failed to inspect snapshot payload length: {e}"))?;

    let Some(len) = payload_len else {
        return Err(format!(
            "missing immutable snapshot for head ({scope}, {commit}, {revision})"
        ));
    };

    if len < 0 || (len as usize) > MAX_PAYLOAD_BYTES {
        return Err(format!(
            "stored snapshot payload size {len} exceeds maximum allowed {MAX_PAYLOAD_BYTES} bytes"
        ));
    }

    let (payload, digest): (Vec<u8>, String) = conn
        .query_row(
            "SELECT payload, digest FROM graph_ext_snapshots
             WHERE scope = ?1 AND commit_id = ?2 AND revision = ?3 AND length(CAST(payload AS BLOB)) <= ?4",
            params![scope, commit, revision, MAX_PAYLOAD_BYTES as i64],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(|e| format!("failed to read snapshot payload: {e}"))?;

    if payload.len() > MAX_PAYLOAD_BYTES {
        return Err(format!(
            "stored snapshot payload size {} exceeds maximum allowed {MAX_PAYLOAD_BYTES} bytes",
            payload.len()
        ));
    }

    if super::digest(&payload) != digest {
        return Err("Knowledge graph envelope failed its digest check.".into());
    }
    let mut snapshot: Snapshot = serde_json::from_slice(&payload)
        .map_err(|e| format!("failed to deserialize snapshot payload: {e}"))?;

    if snapshot.scope != scope || snapshot.commit != commit || snapshot.revision != revision {
        return Err(format!(
            "stored snapshot identity mismatch: expected ({scope}, {commit}, {revision}), got ({}, {}, {})",
            snapshot.scope, snapshot.commit, snapshot.revision
        ));
    }

    read_graph(conn, &mut snapshot)?;
    super::validate_snapshot(&snapshot)?;
    Ok(Some(snapshot))
}

fn write_graph(tx: &Transaction<'_>, graph: &Snapshot) -> Result<(), String> {
    let mut nodes = tx
        .prepare("INSERT INTO graph_ext_nodes VALUES (?1,?2,?3,?4,?5,?6)")
        .map_err(|err| err.to_string())?;
    let mut edges = tx
        .prepare("INSERT INTO graph_ext_edges VALUES (?1,?2,?3,?4,?5,?6,?7,?8)")
        .map_err(|err| err.to_string())?;
    for (id, node) in &graph.nodes {
        let kind = serde_json::to_value(node.kind).map_err(|err| err.to_string())?;
        let kind = kind.as_str().ok_or("Invalid knowledge node kind.")?;
        let payload = serde_json::to_string(node).map_err(|err| err.to_string())?;
        nodes
            .execute(params![
                graph.scope,
                graph.commit,
                graph.revision,
                id,
                kind,
                payload
            ])
            .map_err(|err| err.to_string())?;
    }
    for (id, edge) in graph.edges.iter().enumerate() {
        let payload = serde_json::to_string(edge).map_err(|err| err.to_string())?;
        edges
            .execute(params![
                graph.scope,
                graph.commit,
                graph.revision,
                id as i64,
                edge.from,
                edge.to,
                edge.relation,
                payload
            ])
            .map_err(|err| err.to_string())?;
    }
    Ok(())
}

fn read_graph(conn: &Connection, graph: &mut Snapshot) -> Result<(), String> {
    if !graph.nodes.is_empty() || !graph.edges.is_empty() {
        return Err("Knowledge graph rows must be stored outside the envelope.".into());
    }
    let mut nodes = conn.prepare("SELECT node_id, node_kind, CASE WHEN length(payload) <= 4096 THEN payload END FROM graph_ext_nodes WHERE scope=?1 AND commit_id=?2 AND revision=?3 LIMIT 20001").map_err(|err| err.to_string())?;
    let mut rows = nodes
        .query(params![graph.scope, graph.commit, graph.revision])
        .map_err(|err| err.to_string())?;
    while let Some(row) = rows.next().map_err(|err| err.to_string())? {
        if graph.nodes.len() >= 20_000 {
            return Err("Knowledge graph node limit exceeded.".into());
        }
        let id: String = row.get(0).map_err(|err| err.to_string())?;
        let kind: String = row.get(1).map_err(|err| err.to_string())?;
        let raw: String = row.get(2).map_err(|err| err.to_string())?;
        let node: super::GraphNode = serde_json::from_str(&raw).map_err(|err| err.to_string())?;
        if serde_json::to_value(node.kind)
            .ok()
            .and_then(|value| value.as_str().map(str::to_owned))
            .as_deref()
            != Some(&kind)
        {
            return Err("Knowledge graph node kind disagrees with its payload.".into());
        }
        graph.nodes.insert(id, node);
    }
    let mut edges = conn.prepare("SELECT from_id, to_id, relation, CASE WHEN length(payload) <= 4096 THEN payload END FROM graph_ext_edges WHERE scope=?1 AND commit_id=?2 AND revision=?3 LIMIT 25001").map_err(|err| err.to_string())?;
    let mut rows = edges
        .query(params![graph.scope, graph.commit, graph.revision])
        .map_err(|err| err.to_string())?;
    while let Some(row) = rows.next().map_err(|err| err.to_string())? {
        if graph.edges.len() >= 25_000 {
            return Err("Knowledge graph edge limit exceeded.".into());
        }
        let from: String = row.get(0).map_err(|err| err.to_string())?;
        let to: String = row.get(1).map_err(|err| err.to_string())?;
        let relation: String = row.get(2).map_err(|err| err.to_string())?;
        let raw: String = row.get(3).map_err(|err| err.to_string())?;
        let edge: super::Edge = serde_json::from_str(&raw).map_err(|err| err.to_string())?;
        if edge.from != from
            || edge.to != to
            || edge.relation != relation
            || edge.commit != graph.commit
            || !graph.nodes.contains_key(&from)
            || !graph.nodes.contains_key(&to)
            || !graph.edges.insert(edge)
        {
            return Err("Knowledge graph contains an invalid or duplicate relationship.".into());
        }
    }
    Ok(())
}

fn validate_snapshot_identity(
    snapshot: &Snapshot,
    expected_scope: &str,
    expected_commit: &str,
) -> Result<(), String> {
    if snapshot.scope != expected_scope {
        return Err(format!(
            "snapshot scope mismatch: expected {expected_scope:?}, got {:?}",
            snapshot.scope
        ));
    }
    if snapshot.commit != expected_commit {
        return Err(format!(
            "snapshot commit mismatch: expected {expected_commit:?}, got {:?}",
            snapshot.commit
        ));
    }
    if snapshot.revision.is_empty() {
        return Err("snapshot revision must not be empty".to_string());
    }
    Ok(())
}

fn serialize_bounded(snapshot: &Snapshot) -> Result<Vec<u8>, String> {
    let mut writer = BoundedWriter::new(MAX_PAYLOAD_BYTES);
    serde_json::to_writer(&mut writer, snapshot)
        .map_err(|e| format!("failed to serialize snapshot: {e}"))?;
    Ok(writer.into_inner())
}

fn persist_snapshot(
    tx: &Transaction<'_>,
    scope: &str,
    commit: &str,
    revision: &str,
    digest: &str,
    payload: &[u8],
) -> Result<bool, String> {
    let existing: Option<(String, i64)> = tx
        .query_row(
            "SELECT digest, length(CAST(payload AS BLOB)) FROM graph_ext_snapshots
             WHERE scope = ?1 AND commit_id = ?2 AND revision = ?3",
            params![scope, commit, revision],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(|e| format!("failed to check existing immutable snapshot: {e}"))?;

    let inserted = existing.is_none();
    if let Some((existing_digest, existing_len)) = existing {
        if existing_digest != digest || existing_len < 0 || (existing_len as usize) != payload.len()
        {
            return Err(format!(
                "immutable snapshot key collision for ({scope}, {commit}, {revision}) with different payload"
            ));
        }

        let existing_payload: Vec<u8> = tx
            .query_row(
                "SELECT payload FROM graph_ext_snapshots
                 WHERE scope = ?1 AND commit_id = ?2 AND revision = ?3",
                params![scope, commit, revision],
                |row| row.get(0),
            )
            .map_err(|e| format!("failed to verify existing snapshot payload: {e}"))?;

        if existing_payload != payload {
            return Err(format!(
                "immutable snapshot key collision for ({scope}, {commit}, {revision}) with different payload"
            ));
        }
    } else {
        tx.execute(
            "INSERT INTO graph_ext_snapshots (scope, commit_id, revision, digest, payload)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![scope, commit, revision, digest, payload],
        )
        .map_err(|e| format!("failed to insert immutable snapshot: {e}"))?;
    }

    tx.execute(
        "INSERT INTO graph_ext_heads (scope, commit_id, revision)
         VALUES (?1, ?2, ?3)
         ON CONFLICT(scope, commit_id) DO UPDATE SET revision = excluded.revision",
        params![scope, commit, revision],
    )
    .map_err(|e| format!("failed to update graph head pointer: {e}"))?;

    Ok(inserted)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounded_writer_enforces_limit_before_allocation() {
        let mut writer = BoundedWriter::new(4);
        assert!(writer.write_all(b"ab").is_ok());
        assert!(writer.write_all(b"cd").is_ok());
        assert!(writer.write_all(b"e").is_err());
        assert_eq!(writer.into_inner(), b"abcd");
    }

    #[test]
    fn schema_inspection_and_user_version_isolation() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "PRAGMA user_version = 42;
             CREATE TABLE existing_component (id INTEGER PRIMARY KEY);",
        )
        .unwrap();

        assert_eq!(inspect_schema(&conn).unwrap(), SchemaState::Missing);

        let mut conn = conn;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        ensure_schema(&tx).unwrap();
        tx.commit().unwrap();

        assert_eq!(inspect_schema(&conn).unwrap(), SchemaState::Present);
        verify_extension_version(&conn).unwrap();

        let user_version: i64 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(user_version, 42);
    }

    #[test]
    fn unsupported_extension_version_errors() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(SCHEMA_SQL).unwrap();
        conn.execute(
            "INSERT INTO graph_ext_meta (key, value) VALUES (?1, ?2)",
            params![META_KEY_VERSION, "999"],
        )
        .unwrap();

        assert!(verify_extension_version(&conn).is_err());
    }
}
