use std::collections::hash_map::RandomState;
use std::hash::BuildHasher;
use std::path::Path;

use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use super::pricing::{Cart, Mutation, Quote, price};
use super::{FixtureRequest, FixtureResponse};

const COOKIE_NAME: &str = "qa_session";
const ACCESS_ALIAS: &str = "checkout-guest";
const ACCESS_CODE: &str = "training-only";
const MAX_BODY_BYTES: usize = 8 * 1024;
const MAX_RECEIPT_JSON_BYTES: usize = 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AccessRequest {
    alias: String,
    code: String,
}

#[derive(Serialize)]
struct BuildInfo<'a> {
    artifact_sha256: &'a str,
}

/// Localhost synthetic checkout fixture handler (transport-free).
pub(super) struct Checkout {
    html: Vec<u8>,
    js: Vec<u8>,
    build_digest: String,
    cookie: String,
    db: Connection,
    mutation: Option<Mutation>,
}

impl Checkout {
    /// Creates a new checkout fixture with static assets, SQLite path, and optional pricing mutation.
    pub(super) fn new(
        html: Vec<u8>,
        js: Vec<u8>,
        build_digest: String,
        db_path: &Path,
        mutation: Option<Mutation>,
    ) -> Result<Self, String> {
        let db = Connection::open(db_path).map_err(|e| format!("open db: {e}"))?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS receipt (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                quote_json TEXT NOT NULL
            );",
        )
        .map_err(|e| format!("init db: {e}"))?;
        Ok(Self {
            html,
            js,
            build_digest,
            cookie: random_token(),
            db,
            mutation,
        })
    }

    /// Dispatches a synthetic fixture request without performing any transport I/O.
    pub(super) fn handle(&mut self, req: FixtureRequest) -> FixtureResponse {
        match (req.method.as_str(), req.path.as_str()) {
            ("GET", "/") => ok_bytes("text/html; charset=utf-8", self.html.clone()),
            ("GET", "/checkout.js") => {
                ok_bytes("application/javascript; charset=utf-8", self.js.clone())
            }
            ("GET", "/__qa/build") => {
                let body = serde_json::to_vec(&BuildInfo {
                    artifact_sha256: &self.build_digest,
                })
                .unwrap_or_else(|_| br#"{"artifact_sha256":""}"#.to_vec());
                ok_bytes("application/json", body)
            }
            ("POST", "/api/access") => self.handle_access(&req.body),
            ("POST", "/api/quote") => self.handle_quote(&req),
            ("GET", "/api/receipt") => self.handle_receipt(&req),
            (_, "/") | (_, "/checkout.js") | (_, "/__qa/build") | (_, "/api/receipt") => {
                method_not_allowed("GET")
            }
            (_, "/api/access") | (_, "/api/quote") => method_not_allowed("POST"),
            _ => json_error(404, br#"{"error":"not found"}"#),
        }
    }

    fn handle_access(&self, body: &[u8]) -> FixtureResponse {
        if body.len() > MAX_BODY_BYTES {
            return json_error(400, br#"{"error":"payload too large"}"#);
        }
        let Ok(creds) = serde_json::from_slice::<AccessRequest>(body) else {
            return json_error(400, br#"{"error":"invalid access request"}"#);
        };
        if !ct_eq(creds.alias.as_bytes(), ACCESS_ALIAS.as_bytes())
            || !ct_eq(creds.code.as_bytes(), ACCESS_CODE.as_bytes())
        {
            return json_error(401, br#"{"error":"unauthorized"}"#);
        }
        FixtureResponse {
            status: 200,
            content_type: "application/json",
            headers: vec![(
                "Set-Cookie",
                format!(
                    "{COOKIE_NAME}={}; HttpOnly; SameSite=Strict; Path=/",
                    self.cookie
                ),
            )],
            body: br#"{"ok":true}"#.to_vec(),
        }
    }

    fn handle_quote(&mut self, req: &FixtureRequest) -> FixtureResponse {
        if !self.has_valid_cookie(req) {
            return json_error(401, br#"{"error":"unauthorized"}"#);
        }
        if req.body.len() > MAX_BODY_BYTES {
            return json_error(400, br#"{"error":"payload too large"}"#);
        }
        let Ok(cart) = serde_json::from_slice::<Cart>(&req.body) else {
            return json_error(400, br#"{"error":"invalid cart"}"#);
        };
        let Ok(quote) = price(&cart, self.mutation) else {
            return json_error(400, br#"{"error":"invalid quote input"}"#);
        };
        let Ok(quote_json) = serde_json::to_string(&quote) else {
            return json_error(500, br#"{"error":"internal error"}"#);
        };
        if quote_json.len() > MAX_RECEIPT_JSON_BYTES {
            return json_error(500, br#"{"error":"internal error"}"#);
        }
        if self
            .db
            .execute(
                "INSERT OR REPLACE INTO receipt (id, quote_json) VALUES (?1, ?2)",
                params![1_i64, &quote_json],
            )
            .is_err()
        {
            return json_error(500, br#"{"error":"internal error"}"#);
        }
        ok_bytes("application/json", quote_json.into_bytes())
    }

    fn handle_receipt(&self, req: &FixtureRequest) -> FixtureResponse {
        if !self.has_valid_cookie(req) {
            return json_error(401, br#"{"error":"unauthorized"}"#);
        }
        match read_receipt_conn(&self.db) {
            Ok(Some(quote)) => {
                let body = serde_json::to_vec(&quote)
                    .unwrap_or_else(|_| br#"{"error":"internal error"}"#.to_vec());
                ok_bytes("application/json", body)
            }
            Ok(None) => json_error(404, br#"{"error":"not found"}"#),
            Err(_) => json_error(500, br#"{"error":"internal error"}"#),
        }
    }

    fn has_valid_cookie(&self, req: &FixtureRequest) -> bool {
        let Some((_, raw)) = req
            .headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("cookie"))
        else {
            return false;
        };
        raw.split(';').any(|part| {
            part.trim().split_once('=').is_some_and(|(k, v)| {
                k.trim() == COOKIE_NAME && ct_eq(v.trim().as_bytes(), self.cookie.as_bytes())
            })
        })
    }
}

/// Reads the latest persisted quote observation from a read-only SQLite connection.
pub(super) fn read_receipt(path: &Path) -> Result<Quote, String> {
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| format!("open receipt db: {e}"))?;
    read_receipt_conn(&conn)?.ok_or_else(|| "receipt not found".to_string())
}

fn read_receipt_conn(conn: &Connection) -> Result<Option<Quote>, String> {
    let raw: Option<String> = conn
        .query_row("SELECT quote_json FROM receipt WHERE id = 1", [], |row| {
            row.get(0)
        })
        .optional()
        .map_err(|e| format!("query receipt: {e}"))?;
    let Some(json) = raw else {
        return Ok(None);
    };
    if json.len() > MAX_RECEIPT_JSON_BYTES {
        return Err("receipt payload exceeds bound".into());
    }
    serde_json::from_str::<Quote>(&json)
        .map(Some)
        .map_err(|e| format!("parse receipt: {e}"))
}

fn random_token() -> String {
    let a = RandomState::new().hash_one(0_u8);
    let b = RandomState::new().hash_one(1_u8);
    format!("{a:016x}{b:016x}")
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter()
        .zip(b.iter())
        .fold(0_u8, |acc, (x, y)| acc | (x ^ y))
        == 0
}

fn ok_bytes(content_type: &'static str, body: Vec<u8>) -> FixtureResponse {
    FixtureResponse {
        status: 200,
        content_type,
        headers: Vec::new(),
        body,
    }
}

fn json_error(status: u16, body: &[u8]) -> FixtureResponse {
    FixtureResponse {
        status,
        content_type: "application/json",
        headers: Vec::new(),
        body: body.to_vec(),
    }
}

fn method_not_allowed(allow: &str) -> FixtureResponse {
    FixtureResponse {
        status: 405,
        content_type: "application/json",
        headers: vec![("Allow", allow.to_string())],
        body: br#"{"error":"method not allowed"}"#.to_vec(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn req(method: &str, path: &str, cookie: Option<&str>, body: &[u8]) -> FixtureRequest {
        let mut headers = BTreeMap::new();
        if let Some(c) = cookie {
            headers.insert("Cookie".into(), c.into());
        }
        FixtureRequest {
            method: method.into(),
            path: path.into(),
            headers,
            body: body.to_vec(),
        }
    }

    #[test]
    fn checkout_flow_and_auth() {
        let dir = std::env::temp_dir();
        let db_path = dir.join(format!("checkout_test_{}.db", random_token()));
        let mut co = Checkout::new(
            b"<h1>ok</h1>".to_vec(),
            b"console.log(1);".to_vec(),
            "deadbeef".into(),
            &db_path,
            None,
        )
        .unwrap();

        assert_eq!(co.handle(req("GET", "/", None, b"")).status, 200);
        assert_eq!(co.handle(req("GET", "/checkout.js", None, b"")).status, 200);
        let build = co.handle(req("GET", "/__qa/build", None, b""));
        assert_eq!(build.status, 200);
        assert_eq!(build.body, br#"{"artifact_sha256":"deadbeef"}"#);
        assert_eq!(co.handle(req("POST", "/", None, b"")).status, 405);
        assert_eq!(co.handle(req("GET", "/nope", None, b"")).status, 404);

        // Auth rejects unknown fields and bad credentials.
        assert_eq!(
            co.handle(req(
                "POST",
                "/api/access",
                None,
                br#"{"alias":"checkout-guest","code":"training-only","extra":1}"#
            ))
            .status,
            400
        );
        assert_eq!(
            co.handle(req(
                "POST",
                "/api/access",
                None,
                br#"{"alias":"checkout-guest","code":"wrong"}"#
            ))
            .status,
            401
        );
        let auth = co.handle(req(
            "POST",
            "/api/access",
            None,
            br#"{"alias":"checkout-guest","code":"training-only"}"#,
        ));
        assert_eq!(auth.status, 200);
        let set_cookie = &auth.headers[0].1;
        assert!(set_cookie.contains("HttpOnly"));
        assert!(set_cookie.contains("SameSite=Strict"));
        let cookie_pair = set_cookie.split(';').next().unwrap();

        // Quote & receipt require auth cookie.
        let cart = br#"{"subtotal_minor":1000,"quantity":1,"member":false,"coupon":false,"express":false,"zone":1}"#;
        assert_eq!(co.handle(req("POST", "/api/quote", None, cart)).status, 401);
        assert_eq!(
            co.handle(req("GET", "/api/receipt", Some(cookie_pair), b""))
                .status,
            404
        );

        let q = co.handle(req("POST", "/api/quote", Some(cookie_pair), cart));
        assert_eq!(q.status, 200);
        let r = co.handle(req("GET", "/api/receipt", Some(cookie_pair), b""));
        assert_eq!(r.status, 200);
        assert_eq!(r.body, q.body);

        let persisted = read_receipt(&db_path).unwrap();
        assert_eq!(persisted.total_minor, 1620);

        drop(co);
        let _ = std::fs::remove_file(&db_path);
    }
}
