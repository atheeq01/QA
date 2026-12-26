use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

use super::RunContext;

const SCHEMA_VERSION: i64 = 1;
const BUSY_TIMEOUT: Duration = Duration::from_millis(5_000);
const MAX_PAYLOAD_BYTES: usize = 1024 * 1024;

pub(super) struct Store {
    db: Connection,
}

impl Store {
    pub(super) fn open(path: &Path) -> Result<Self, String> {
        let mut db = Connection::open(path)
            .map_err(|err| format!("failed to open SQLite store {}: {err}", path.display()))?;

        db.busy_timeout(BUSY_TIMEOUT)
            .map_err(|err| format!("failed to configure SQLite busy timeout: {err}"))?;
        db.execute_batch("PRAGMA max_page_count = 8192; PRAGMA trusted_schema = OFF;")
            .map_err(|err| format!("failed to bound SQLite store: {err}"))?;

        Self::init_schema(&mut db)?;

        Ok(Self { db })
    }

    fn init_schema(db: &mut Connection) -> Result<(), String> {
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|err| format!("failed to start schema check transaction: {err}"))?;

        let user_version: i64 = tx
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .map_err(|err| format!("failed to read SQLite user_version: {err}"))?;

        match user_version {
            0 => {
                let existing_tables: i64 = tx
                    .query_row(
                        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
                        [],
                        |row| row.get(0),
                    )
                    .map_err(|err| format!("failed to inspect SQLite schema: {err}"))?;

                if existing_tables > 0 {
                    return Err(
                        "unsupported SQLite schema version: 0 with existing tables".to_string()
                    );
                }

                tx.execute_batch(
                    "CREATE TABLE runs (
                        run_id TEXT PRIMARY KEY NOT NULL,
                        revision INTEGER NOT NULL CHECK (revision >= 0),
                        payload TEXT NOT NULL
                    );
                    PRAGMA user_version = 1;",
                )
                .map_err(|err| format!("failed to initialize SQLite schema: {err}"))?;
            }
            SCHEMA_VERSION => {
                let has_runs_table: bool = tx
                    .query_row(
                        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'runs'",
                        [],
                        |_| Ok(()),
                    )
                    .optional()
                    .map_err(|err| format!("failed to verify SQLite schema: {err}"))?
                    .is_some();

                if !has_runs_table {
                    return Err(
                        "corrupt SQLite schema: user_version=1 but runs table is missing"
                            .to_string(),
                    );
                }
            }
            other => {
                return Err(format!("unsupported SQLite schema version: {other}"));
            }
        }

        tx.commit()
            .map_err(|err| format!("failed to commit schema initialization: {err}"))?;

        Ok(())
    }

    pub(super) fn insert(&mut self, ctx: &RunContext) -> Result<(), String> {
        crate::runtime::validate_run_id(&ctx.run_id)?;
        let payload = serialize_context(ctx)?;

        self.db
            .execute(
                "INSERT INTO runs (run_id, revision, payload) VALUES (?1, ?2, ?3)",
                params![&ctx.run_id, i64::from(ctx.revision), &payload],
            )
            .map_err(|err| format!("failed to insert run context '{}': {err}", ctx.run_id))?;

        Ok(())
    }

    pub(super) fn get(&self, id: &str) -> Result<RunContext, String> {
        crate::runtime::validate_run_id(id)?;
        load_consistent_row(&self.db, id)
    }

    pub(super) fn list_ids(&self, limit: u32, jira: bool) -> Result<Vec<String>, String> {
        if limit == 0 {
            return Ok(Vec::new());
        }

        let mut stmt = self
            .db
            .prepare("SELECT run_id FROM runs WHERE COALESCE(json_type(payload, '$.jira') = 'object', 0) = ?2 ORDER BY rowid DESC LIMIT ?1")
            .map_err(|err| format!("failed to prepare list_ids query: {err}"))?;

        let rows = stmt
            .query_map(params![i64::from(limit), i64::from(jira)], |row| {
                row.get::<_, String>(0)
            })
            .map_err(|err| format!("failed to query run_ids: {err}"))?;

        rows.collect::<rusqlite::Result<Vec<String>>>()
            .map_err(|err| format!("failed to collect run_ids: {err}"))
    }

    pub(super) fn update(
        &mut self,
        id: &str,
        expected: Option<u32>,
        change: impl FnOnce(&mut RunContext) -> Result<bool, String>,
    ) -> Result<RunContext, String> {
        crate::runtime::validate_run_id(id)?;

        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|err| format!("failed to start update transaction for '{id}': {err}"))?;

        let original = load_consistent_row(&tx, id)?;

        if let Some(expected_revision) = expected
            && original.revision != expected_revision
        {
            return Err(format!(
                "revision mismatch for '{id}': expected {expected_revision}, found {}",
                original.revision
            ));
        }

        let mut working = original.clone();
        let should_persist = change(&mut working)?;

        if !should_persist {
            tx.rollback()
                .map_err(|err| format!("failed to rollback unchanged update for '{id}': {err}"))?;
            return Ok(original);
        }

        if working.run_id != original.run_id {
            return Err(format!(
                "update cannot change run_id from '{}' to '{}'",
                original.run_id, working.run_id
            ));
        }

        if working.revision != original.revision {
            return Err(format!(
                "update cannot directly modify revision for '{id}' (expected {}, found {})",
                original.revision, working.revision
            ));
        }

        let next_revision = original
            .revision
            .checked_add(1)
            .ok_or_else(|| format!("revision overflow for '{id}'"))?;
        working.revision = next_revision;

        let payload = serialize_context(&working)?;
        let updated_rows = tx
            .execute(
                "UPDATE runs SET revision = ?1, payload = ?2 WHERE run_id = ?3 AND revision = ?4",
                params![
                    i64::from(next_revision),
                    &payload,
                    id,
                    i64::from(original.revision),
                ],
            )
            .map_err(|err| format!("failed to update run context '{id}': {err}"))?;

        if updated_rows != 1 {
            return Err(format!(
                "unexpected row count {updated_rows} while updating '{id}'"
            ));
        }

        tx.commit()
            .map_err(|err| format!("failed to commit update for '{id}': {err}"))?;

        Ok(working)
    }
}

fn serialize_context(ctx: &RunContext) -> Result<String, String> {
    let payload = serde_json::to_string(ctx)
        .map_err(|err| format!("failed to serialize run context '{}': {err}", ctx.run_id))?;

    if payload.len() > MAX_PAYLOAD_BYTES {
        return Err(format!(
            "serialized payload for '{}' exceeds maximum size ({} > {MAX_PAYLOAD_BYTES} bytes)",
            ctx.run_id,
            payload.len()
        ));
    }

    Ok(payload)
}

fn load_consistent_row(conn: &Connection, id: &str) -> Result<RunContext, String> {
    let row: Option<(String, i64, Option<String>)> = conn
        .query_row(
            "SELECT run_id, revision, CASE WHEN length(CAST(payload AS BLOB)) <= ?2 THEN payload END FROM runs WHERE run_id = ?1",
            params![id, MAX_PAYLOAD_BYTES as i64],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()
        .map_err(|err| format!("failed to query run context '{id}': {err}"))?;

    let (row_id, row_rev_i64, payload) =
        row.ok_or_else(|| format!("run context not found: '{id}'"))?;
    let payload =
        payload.ok_or_else(|| format!("stored payload for '{id}' exceeds maximum size"))?;

    let row_rev = u32::try_from(row_rev_i64)
        .map_err(|_| format!("stored revision out of range for '{id}': {row_rev_i64}"))?;

    let ctx: RunContext = serde_json::from_str(&payload)
        .map_err(|err| format!("failed to deserialize run context '{id}': {err}"))?;

    if row_id != id || ctx.run_id != row_id {
        return Err(format!(
            "identity mismatch for '{id}': row='{row_id}', payload='{}'",
            ctx.run_id
        ));
    }

    if ctx.revision != row_rev {
        return Err(format!(
            "revision mismatch for '{id}': row={row_rev}, payload={}",
            ctx.revision
        ));
    }

    Ok(ctx)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::super::{Bindings, EntryPoint, Stage, Status};
    use super::*;

    static NEXT_TEST_ID: AtomicU64 = AtomicU64::new(0);

    struct TempDbPath {
        path: PathBuf,
    }

    impl TempDbPath {
        fn new(label: &str) -> Self {
            let seq = NEXT_TEST_ID.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "bdqa_store_{label}_{}_{}.sqlite",
                std::process::id(),
                seq
            ));
            Self { path }
        }
    }

    impl Drop for TempDbPath {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.path);
        }
    }

    fn make_ctx(run_id: &str, revision: u32) -> RunContext {
        RunContext {
            run_id: run_id.to_string(),
            revision,
            entry_point: EntryPoint::Repository("synthetic".into()),
            stage: Stage::Requirements,
            status: Status::Ready,
            waiting_checkpoint: None,
            escalation_deadline_ms: None,
            retry_counts: Default::default(),
            bindings: Bindings::default(),
            responses: vec![],
            evidence: vec![],
            detail: String::new(),
            jira: None,
        }
    }

    #[test]
    fn open_initializes_schema_and_rejects_unsupported_versions() {
        let temp = TempDbPath::new("schema");

        {
            let store = Store::open(&temp.path).expect("initial open should succeed");
            let version: i64 = store
                .db
                .query_row("PRAGMA user_version", [], |row| row.get(0))
                .expect("user_version query should succeed");
            assert_eq!(version, 1);
        }

        // Reopening an existing v1 database should succeed.
        {
            let store = Store::open(&temp.path).expect("reopen v1 should succeed");
            store
                .db
                .execute_batch("PRAGMA user_version = 2;")
                .expect("updating user_version for test should succeed");
        }

        let err = match Store::open(&temp.path) {
            Ok(_) => panic!("unsupported user_version=2 must fail"),
            Err(err) => err,
        };
        assert!(err.contains("unsupported SQLite schema version: 2"));

        // user_version=0 with pre-existing tables must also be rejected.
        let legacy = TempDbPath::new("legacy");
        {
            let conn = Connection::open(&legacy.path).expect("raw open should succeed");
            conn.execute_batch("CREATE TABLE other (id INTEGER PRIMARY KEY);")
                .expect("creating table should succeed");
        }
        let err = match Store::open(&legacy.path) {
            Ok(_) => panic!("user_version=0 with existing tables must fail"),
            Err(err) => err,
        };
        assert!(err.contains("unsupported SQLite schema version: 0"));
    }

    #[test]
    fn insert_get_and_list_ids_round_trip() {
        let temp = TempDbPath::new("crud");
        let mut store = Store::open(&temp.path).expect("open should succeed");

        store
            .insert(&make_ctx("run-b", 0))
            .expect("insert run-b should succeed");
        store
            .insert(&make_ctx("run-a", 3))
            .expect("insert run-a should succeed");
        store
            .insert(&make_ctx("run-c", 1))
            .expect("insert run-c should succeed");

        let dup_err = store
            .insert(&make_ctx("run-a", 0))
            .expect_err("duplicate run_id must fail");
        assert!(dup_err.contains("run-a"));

        let fetched = store.get("run-a").expect("get run-a should succeed");
        assert_eq!(fetched.run_id, "run-a");
        assert_eq!(fetched.revision, 3);

        let missing = store
            .get("run-missing")
            .expect_err("missing run_id must fail");
        assert!(missing.contains("not found"));

        assert_eq!(
            store.list_ids(0, false).expect("limit 0 should succeed"),
            Vec::<String>::new()
        );
        assert_eq!(
            store.list_ids(2, false).expect("limit 2 should succeed"),
            vec!["run-c".to_string(), "run-a".to_string()]
        );
        assert_eq!(
            store.list_ids(10, false).expect("limit 10 should succeed"),
            vec![
                "run-c".to_string(),
                "run-a".to_string(),
                "run-b".to_string()
            ]
        );
    }

    #[test]
    fn update_commits_and_bumps_revision_on_true() {
        let temp = TempDbPath::new("update_commit");
        let mut store = Store::open(&temp.path).expect("open should succeed");
        store
            .insert(&make_ctx("run-1", 0))
            .expect("insert should succeed");

        let updated = store
            .update("run-1", Some(0), |ctx| {
                assert_eq!(ctx.revision, 0);
                Ok(true)
            })
            .expect("update with matching expected revision should succeed");
        assert_eq!(updated.revision, 1);

        let persisted = store.get("run-1").expect("get should succeed");
        assert_eq!(persisted.revision, 1);

        let updated_again = store
            .update("run-1", None, |_| Ok(true))
            .expect("update with expected=None should succeed");
        assert_eq!(updated_again.revision, 2);
    }

    #[test]
    fn update_preserves_original_on_false_and_rolls_back_on_error() {
        let temp = TempDbPath::new("update_noop_err");
        let mut store = Store::open(&temp.path).expect("open should succeed");
        store
            .insert(&make_ctx("run-1", 5))
            .expect("insert should succeed");

        let unchanged = store
            .update("run-1", Some(5), |ctx| {
                // Even if caller mutates working copy, returning Ok(false) preserves original.
                ctx.run_id = "mutated-in-memory".to_string();
                Ok(false)
            })
            .expect("Ok(false) should succeed");
        assert_eq!(unchanged.run_id, "run-1");
        assert_eq!(unchanged.revision, 5);
        assert_eq!(store.get("run-1").expect("get should succeed").revision, 5);

        let mismatch_err = store
            .update("run-1", Some(4), |_| Ok(true))
            .expect_err("expected revision mismatch must fail");
        assert!(mismatch_err.contains("revision mismatch"));
        assert_eq!(store.get("run-1").expect("get should succeed").revision, 5);

        let closure_err = store
            .update("run-1", Some(5), |_| Err("abort update".to_string()))
            .expect_err("closure error must roll back");
        assert_eq!(closure_err, "abort update");
        assert_eq!(store.get("run-1").expect("get should succeed").revision, 5);

        store
            .insert(&make_ctx("run-max", u32::MAX))
            .expect("insert max revision should succeed");
        let overflow_err = store
            .update("run-max", Some(u32::MAX), |_| Ok(true))
            .expect_err("revision overflow must fail");
        assert!(overflow_err.contains("overflow"));
        assert_eq!(
            store.get("run-max").expect("get should succeed").revision,
            u32::MAX
        );
    }

    #[test]
    fn rejects_inconsistent_rows_and_oversized_payloads() {
        let temp = TempDbPath::new("consistency");
        let mut store = Store::open(&temp.path).expect("open should succeed");
        store
            .insert(&make_ctx("run-1", 1))
            .expect("insert should succeed");

        let mutate_id_err = store
            .update("run-1", None, |ctx| {
                ctx.run_id = "run-other".to_string();
                Ok(true)
            })
            .expect_err("mutating run_id in update must fail");
        assert!(mutate_id_err.contains("cannot change run_id"));

        let mutate_rev_err = store
            .update("run-1", None, |ctx| {
                ctx.revision = 99;
                Ok(true)
            })
            .expect_err("mutating revision in update must fail");
        assert!(mutate_rev_err.contains("cannot directly modify revision"));

        // Corrupt row revision relative to payload and verify get rejects it.
        store
            .db
            .execute("UPDATE runs SET revision = 2 WHERE run_id = 'run-1'", [])
            .expect("direct SQL update for test should succeed");
        let row_mismatch_err = store
            .get("run-1")
            .expect_err("row/payload revision mismatch must fail");
        assert!(row_mismatch_err.contains("revision mismatch"));

        // Oversized run_id/payload must be rejected before writing.
        let mut oversized = make_ctx("run-too-big", 1);
        oversized.detail = "x".repeat(MAX_PAYLOAD_BYTES + 1);
        let size_err = store
            .insert(&oversized)
            .expect_err("oversized payload must fail");
        assert!(size_err.contains("exceeds maximum size"));
    }
}
