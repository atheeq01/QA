//! Dynamic, fingerprint-cached project capability discovery.
pub mod cache;
pub mod discover;

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const CAPABILITIES_SCHEMA_VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceSurface {
    pub path: String,
    pub kind: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DiscoveredMcpTool {
    pub server: String,
    pub name: String,
    pub description: String,
    pub input_schema: Value,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveredApiEndpoint {
    pub method: String,
    pub path: String,
    pub source: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveredDbTable {
    pub table: String,
    pub columns: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequirementSummary {
    pub id: String,
    pub title: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ProjectCapabilities {
    pub schema_version: u32,
    pub workspace_id: String,
    pub workspace_fingerprint: String,
    #[serde(default)]
    pub source_surfaces: Vec<SourceSurface>,
    #[serde(default)]
    pub mcp_tools: Vec<DiscoveredMcpTool>,
    #[serde(default)]
    pub api_endpoints: Vec<DiscoveredApiEndpoint>,
    #[serde(default)]
    pub database_schemas: Vec<DiscoveredDbTable>,
    #[serde(default)]
    pub ui_surfaces: Vec<String>,
    #[serde(default)]
    pub requirements: Vec<RequirementSummary>,
    #[serde(default)]
    pub test_runners: Vec<String>,
}

pub use cache::load_or_discover_capabilities;

pub(crate) fn requested_http_paths(goal: &str) -> impl Iterator<Item = (Option<&str>, &str)> {
    const METHODS: [&str; 6] = ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD"];
    goal.split_whitespace()
        .map(|word| word.trim_matches(['`', '"', '\'', ',', '.', ';', ':', '(', ')', '?', '!']))
        .scan("", |previous, word| {
            let pair = (*previous, word);
            *previous = word;
            Some(pair)
        })
        .filter(|(_, word)| word.starts_with('/'))
        .map(|(previous, path)| {
            let method = METHODS
                .into_iter()
                .find(|method| method.eq_ignore_ascii_case(previous));
            (method, path)
        })
}

pub(crate) fn requested_openapi_operations<'a>(
    endpoints: &'a [DiscoveredApiEndpoint],
    goal: &'a str,
) -> impl Iterator<Item = &'a DiscoveredApiEndpoint> + 'a {
    let requested: Vec<_> = requested_http_paths(goal).collect();
    endpoints.iter().filter(move |endpoint| {
        matches!(endpoint.source.as_str(), "openapi.json" | "swagger.json")
            && requested.iter().any(|(method, path)| {
                *path == endpoint.path
                    && method.is_none_or(|method| endpoint.method.eq_ignore_ascii_case(method))
            })
    })
}

pub(crate) use discover::discover_api_endpoints;
