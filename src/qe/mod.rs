pub mod boundaries;

pub use boundaries::{
    ArchBoundaryReport, BoundaryViolation, ConstraintInput, ConstraintKind,
    ConstraintRecommendation, DependencyCycle, ImportEdgeRecord, MAX_QE_SCAN_FILES,
    QE_SCHEMA_VERSION, RepoDuplicateBodyGroup, RepoFunctionComplexity, RepoFunctionLocation,
    RepoQualitySummary, RepoUnreferencedHypothesis, check_arch_boundaries,
    recommend_durable_constraint, scan_repo_code_quality,
};
