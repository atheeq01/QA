//! Sprint G privacy defaults, confidential document safeguards, and cloud transfer gates.

use crate::ai::AiConfig;
use serde::{Deserialize, Serialize};

pub(crate) const GIT_DIFF_DATA_CLASS: &str = "qa_git_diff";
pub(crate) const DATABASE_EVIDENCE_DATA_CLASS: &str = "qa_database_evidence";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrivacyPolicy {
    pub local_document_extraction: bool,
    pub local_keyword_retrieval: bool,
    pub local_semantic_embeddings: bool,
    pub gemini_embeddings_authorized: bool,
    pub cloud_llm_document_excerpts_authorized: bool,
    pub git_diff_cloud_transfer: bool,
    pub database_evidence_transfer: bool,
    pub workspace_isolation: bool,
    pub api_key_protection: bool,
}

impl Default for PrivacyPolicy {
    fn default() -> Self {
        Self {
            local_document_extraction: true,
            local_keyword_retrieval: true,
            local_semantic_embeddings: false,
            gemini_embeddings_authorized: false,
            cloud_llm_document_excerpts_authorized: false,
            git_diff_cloud_transfer: false,
            database_evidence_transfer: false,
            workspace_isolation: true,
            api_key_protection: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DataTransferKind {
    LocalDocumentExtraction,
    LocalKeywordRetrieval,
    GeminiEmbeddings,
    CloudLlmDocumentExcerpts,
    GitDiffCloud,
    DatabaseEvidence,
}

impl PrivacyPolicy {
    pub fn from_ai_config(cfg: &AiConfig, explicit_gemini_opt_in: bool) -> Self {
        Self {
            gemini_embeddings_authorized: cfg.allow_cloud && explicit_gemini_opt_in,
            cloud_llm_document_excerpts_authorized: cfg.allow_cloud,
            ..Self::default()
        }
    }

    pub fn check_transfer(
        &self,
        kind: DataTransferKind,
        explicit_non_confidential_opt_in: bool,
    ) -> Result<(), String> {
        match kind {
            DataTransferKind::LocalDocumentExtraction => Ok(()),
            DataTransferKind::LocalKeywordRetrieval => Ok(()),
            DataTransferKind::GeminiEmbeddings => {
                if self.gemini_embeddings_authorized && explicit_non_confidential_opt_in {
                    Ok(())
                } else {
                    Err("Gemini embeddings are disabled by default for confidential documents. Explicitly authorize non-confidential test content to enable.".into())
                }
            }
            DataTransferKind::CloudLlmDocumentExcerpts => {
                if self.cloud_llm_document_excerpts_authorized && explicit_non_confidential_opt_in {
                    Ok(())
                } else {
                    Err(
                        "Cloud LLM document excerpt transfer requires explicit authorization."
                            .into(),
                    )
                }
            }
            DataTransferKind::GitDiffCloud => {
                if self.git_diff_cloud_transfer && explicit_non_confidential_opt_in {
                    Ok(())
                } else {
                    Err("Git diff cloud transfer is disabled by default.".into())
                }
            }
            DataTransferKind::DatabaseEvidence => {
                if self.database_evidence_transfer && explicit_non_confidential_opt_in {
                    Ok(())
                } else {
                    Err("Database evidence cloud transfer is disabled by default.".into())
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_policy_blocks_all_unapproved_cloud_transfers_and_keeps_local_enabled() {
        let policy = PrivacyPolicy::default();
        assert!(policy.local_document_extraction);
        assert!(policy.local_keyword_retrieval);
        assert!(policy.workspace_isolation);
        assert!(policy.api_key_protection);
        assert!(!policy.git_diff_cloud_transfer);
        assert!(!policy.database_evidence_transfer);
        assert!(!policy.gemini_embeddings_authorized);

        assert!(
            policy
                .check_transfer(DataTransferKind::LocalDocumentExtraction, false)
                .is_ok()
        );
        assert!(
            policy
                .check_transfer(DataTransferKind::LocalKeywordRetrieval, false)
                .is_ok()
        );
        assert!(
            policy
                .check_transfer(DataTransferKind::GeminiEmbeddings, false)
                .is_err()
        );
        assert!(
            policy
                .check_transfer(DataTransferKind::CloudLlmDocumentExcerpts, false)
                .is_err()
        );
        assert!(
            policy
                .check_transfer(DataTransferKind::GitDiffCloud, false)
                .is_err()
        );
        assert!(
            policy
                .check_transfer(DataTransferKind::DatabaseEvidence, false)
                .is_err()
        );
    }
}
