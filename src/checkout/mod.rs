//! Owned synthetic checkout and its independent evaluation.
mod handler;
#[cfg(test)]
mod impact_fixture;
mod native_review;
mod oracle;
mod pricing;
mod release;
mod retrieval_bench;
mod transport;
mod validation;

use crate::{business_oracle::LoopbackOracleServer, invoice::sha256};
use handler::Checkout;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{Read, copy},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

pub use oracle::{EvaluationReport, evaluate};
use pricing::Mutation;
pub(crate) use release::verification_package;

struct FixtureRequest {
    method: String,
    path: String,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
}

struct FixtureResponse {
    status: u16,
    content_type: &'static str,
    headers: Vec<(&'static str, String)>,
    body: Vec<u8>,
}

const HTML: &[u8] = include_bytes!("../../fixtures/checkout/index.html");
const JS: &str = "fixtures/checkout/dist/checkout.js";
const MAX_ASSET: u64 = 1024 * 1024;
static RUNS: AtomicU64 = AtomicU64::new(0);

struct Assets {
    bundle: Vec<u8>,
    digest: String,
}

impl Assets {
    fn load() -> Result<Self, String> {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut bundle = Vec::new();
        File::open(root.join(JS))
            .map_err(|_| "Build the checkout React bundle before running the fixture.")?
            .take(MAX_ASSET + 1)
            .read_to_end(&mut bundle)
            .map_err(|error| error.to_string())?;
        if bundle.is_empty() || bundle.len() as u64 > MAX_ASSET {
            return Err("The checkout bundle is missing or exceeds its size limit.".into());
        }
        Self::from_bundle(bundle)
    }

    fn from_bundle(bundle: Vec<u8>) -> Result<Self, String> {
        if bundle.is_empty() || bundle.len() as u64 > MAX_ASSET {
            return Err("The checkout bundle is missing or exceeds its size limit.".into());
        }
        let executable = std::env::current_exe().map_err(|e| e.to_string())?;
        let mut binary = File::open(executable).map_err(|e| e.to_string())?;
        let mut binary_digest = Sha256::new();
        copy(&mut binary, &mut binary_digest).map_err(|e| e.to_string())?;
        let digest = sha256(
            format!(
                "checkout-v1:{:x}:{}:{}",
                binary_digest.finalize(),
                sha256(HTML),
                sha256(&bundle)
            )
            .as_bytes(),
        );
        Ok(Self { bundle, digest })
    }

    fn launch(
        &self,
        db: &Path,
        mutation: Option<Mutation>,
    ) -> Result<LoopbackOracleServer, String> {
        let artifact = mutation.map_or_else(
            || self.digest.clone(),
            |mutation| sha256(format!("{}:{}", self.digest, mutation.id()).as_bytes()),
        );
        let mut app = Checkout::new(HTML.to_vec(), self.bundle.clone(), artifact, db, mutation)?;
        LoopbackOracleServer::spawn_handler(move |stream| {
            transport::exchange(stream, |request| app.handle(request));
        })
    }
}

fn run_dir() -> Result<PathBuf, String> {
    let root = crate::runtime::resolve_qa_data_subdir("checkout-workshop")?;
    std::fs::create_dir_all(&root).map_err(|error| error.to_string())?;
    if root.canonicalize().ok().as_ref() != Some(&root) {
        return Err("The checkout evidence root is redirected.".into());
    }
    let path = root.join(format!(
        "{}-{}-{}",
        crate::runtime::epoch_ms_now(),
        std::process::id(),
        RUNS.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir(&path).map_err(|error| error.to_string())?;
    Ok(path)
}

pub fn serve(timeout_sec: u64) -> Result<(), String> {
    if !(5..=300).contains(&timeout_sec) {
        return Err("Choose a fixture timeout from 5 to 300 seconds.".into());
    }
    let path = run_dir()?;
    let assets = Assets::load()?;
    let server = assets.launch(&path.join("manual.sqlite"), None)?;
    println!(
        "{}",
        serde_json::json!({
            "url": format!("http://127.0.0.1:{}/", server.port()),
            "artifact_sha256": assets.digest,
            "synthetic_access": { "alias": "checkout-guest", "code": "training-only" },
            "timeout_seconds": timeout_sec,
        })
    );
    std::thread::sleep(std::time::Duration::from_secs(timeout_sec));
    server.stop();
    Ok(())
}

pub use release::{ControlledReleaseReport, controlled_release};
pub use retrieval_bench::{ControlledComparisonReport, benchmark as retrieval_benchmark};
pub use validation::{CheckoutEvidence, ReliabilityReport, live_verify, repeat};

#[test]
fn checkout_jira_examples_use_the_supported_intake_contract() {
    use crate::jira::{Disposition, parse_ticket, suggest};
    let fixtures: Vec<serde_json::Value> =
        serde_json::from_str(include_str!("../../fixtures/checkout/jira-fixtures.json")).unwrap();
    assert_eq!(fixtures.len(), 3);
    for (sample, expected) in fixtures.iter().zip([
        Disposition::ValidDefect,
        Disposition::ValidDefect,
        Disposition::ChangeRequest,
    ]) {
        let ticket = parse_ticket(&sample.to_string()).unwrap();
        assert_eq!(suggest(&ticket).suggestion, expected);
    }
}
