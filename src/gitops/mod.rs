pub mod adapters;
pub mod clone;
pub(crate) mod controlled_release;
pub mod func_diff;
pub mod registry;
pub mod release_gate;
pub mod trajectory;
pub mod types;

#[cfg(test)]
mod tests;

pub use adapters::{AdapterParseBounds, parse_azure_devops_pr, parse_github_pr, parse_gitlab_mr};
pub use clone::{CloneBounds, DisposableCloneDir, inspect_target_diff};
pub use registry::{ApprovedGitTarget, ApprovedTargetKind, GitTargetRegistry};
pub use types::{
    DiffChangeKind, DiffFileChange, DiffInventory, GITOPS_SCHEMA_VERSION, GitOid, GitOpsOutcome,
    GitRef, HostedPrSnapshot, HostedProvider, RevisionSpec, UnavailableReason, UnavailableReport,
};
