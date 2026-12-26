//! Hybrid BM25 + Cosine + Reciprocal Rank Fusion (RRF) retrieval.

use super::chunker::is_structured_identifier;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};

pub const DEFAULT_KEYWORD_CANDIDATES: usize = 20;
pub const DEFAULT_SEMANTIC_CANDIDATES: usize = 20;
pub const DEFAULT_FINAL_RESULTS: usize = 8;
pub const DEFAULT_RRF_K: usize = 60;
pub const MIN_COSINE_SCORE: f64 = 0.25;
pub const MIN_HYBRID_COSINE_SCORE: f64 = 0.20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SearchStrategy {
    Keyword,
    Semantic,
    #[default]
    Hybrid,
}

impl SearchStrategy {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Keyword => "keyword",
            Self::Semantic => "semantic",
            Self::Hybrid => "hybrid",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "keyword" | "local" | "bm25" => Ok(Self::Keyword),
            "semantic" | "vector" => Ok(Self::Semantic),
            "hybrid" | "rrf" => Ok(Self::Hybrid),
            other => Err(format!("Unknown search strategy '{other}'.")),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchConfig {
    pub strategy: SearchStrategy,
    pub keyword_candidates: usize,
    pub semantic_candidates: usize,
    pub final_results: usize,
    pub rrf_k: usize,
    pub current_only: bool,
}

impl Default for SearchConfig {
    fn default() -> Self {
        Self {
            strategy: SearchStrategy::Hybrid,
            keyword_candidates: DEFAULT_KEYWORD_CANDIDATES,
            semantic_candidates: DEFAULT_SEMANTIC_CANDIDATES,
            final_results: DEFAULT_FINAL_RESULTS,
            rrf_k: DEFAULT_RRF_K,
            current_only: false,
        }
    }
}

impl SearchConfig {
    pub fn from_env() -> Self {
        let mut cfg = Self::default();
        if let Ok(val) = std::env::var("QA_RAG_SEARCH_STRATEGY")
            && let Ok(parsed) = SearchStrategy::parse(&val)
        {
            cfg.strategy = parsed;
        }
        if let Ok(val) = std::env::var("QA_RAG_KEYWORD_CANDIDATES")
            && let Ok(n) = val.trim().parse::<usize>()
        {
            cfg.keyword_candidates = n.clamp(1, 100);
        }
        if let Ok(val) = std::env::var("QA_RAG_SEMANTIC_CANDIDATES")
            && let Ok(n) = val.trim().parse::<usize>()
        {
            cfg.semantic_candidates = n.clamp(1, 100);
        }
        if let Ok(val) = std::env::var("QA_RAG_FINAL_RESULTS")
            && let Ok(n) = val.trim().parse::<usize>()
        {
            cfg.final_results = n.clamp(1, 25);
        }
        if let Ok(val) = std::env::var("QA_RAG_RRF_K")
            && let Ok(n) = val.trim().parse::<usize>()
        {
            cfg.rrf_k = n.clamp(1, 200);
        }
        cfg
    }
}

pub struct CandidateChunk {
    pub name: String,
    pub sha256: String,
    pub kind: String,
    pub origin: String,
    pub start_line: i64,
    pub end_line: i64,
    pub text: String,
    pub parent_section: String,
    pub requirement_ids: Vec<String>,
    pub source_ref: String,
    pub doc_version_label: Option<String>,
    pub embedding_model: Option<String>,
    pub dimensions: Option<usize>,
    pub vector_bytes: Option<Vec<u8>>,
    pub chunk_ordinal: i64,
    pub version: i64,
    pub is_active: bool,
}

pub struct RankedCandidate {
    pub index: usize,
    pub score: f64,
    pub keyword_rank: Option<usize>,
    pub semantic_rank: Option<usize>,
    pub cosine_similarity: Option<f64>,
}

pub fn normalize_token(word: &str) -> String {
    if word.len() > 4 && word.ends_with("ies") {
        return format!("{}y", &word[..word.len() - 3]);
    }
    if word.len() > 3 && !word.ends_with("ss") && !word.ends_with("us") {
        return word.strip_suffix('s').unwrap_or(word).to_string();
    }
    word.to_string()
}

pub fn extract_query_terms(question: &str) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut terms = Vec::new();
    for raw in
        question.split(|ch: char| !ch.is_alphanumeric() && ch != '_' && ch != '-' && ch != '/')
    {
        let trimmed = raw.trim_matches(|c: char| c == '/' || c == '-' || c == '_');
        if trimmed.is_empty() {
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        let norm = normalize_token(&lower);
        if norm.len() < 3 && !norm.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        if matches!(
            norm.as_str(),
            "what"
                | "where"
                | "when"
                | "which"
                | "does"
                | "the"
                | "and"
                | "report"
                | "how"
                | "long"
                | "have"
                | "for"
                | "are"
                | "can"
                | "you"
                | "about"
                | "requirement"
                | "user"
                | "story"
                | "busines"
                | "business"
                | "check"
                | "not"
                | "run"
                | "anything"
                | "explain"
                | "draft"
                | "test"
                | "from"
                | "that"
                | "rule"
                | "please"
                | "tell"
                | "summarize"
        ) {
            continue;
        }
        if seen.insert(norm.clone()) {
            terms.push(norm);
        }
    }
    terms
}

/// Extract exact-match identifiers from a query (Jira/BR/FR/NFR/US IDs, error codes,
/// API paths, snake_case DB fields or function names).
pub fn extract_exact_identifiers(question: &str) -> Vec<String> {
    let mut seen = BTreeSet::new();
    let mut exact = Vec::new();
    for raw in question.split_whitespace() {
        let token = raw
            .trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_' && c != '/');
        if token.len() < 3 {
            continue;
        }
        let is_endpoint = token.starts_with('/') && token.len() >= 4;
        let is_snake_symbol =
            token.contains('_') && token.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        if (is_structured_identifier(token) || is_endpoint || is_snake_symbol)
            && seen.insert(token.to_string())
        {
            exact.push(token.to_string());
        }
    }
    exact
}

fn tokenize_for_bm25(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    for raw in text.split(|ch: char| !ch.is_alphanumeric() && ch != '_' && ch != '-') {
        if raw.is_empty() {
            continue;
        }
        let lower = raw.to_ascii_lowercase();
        tokens.push(normalize_token(&lower));
    }
    tokens
}

pub fn lexical_score_simple(text: &str, query_terms: &[String]) -> usize {
    if query_terms.is_empty() {
        return 0;
    }
    let doc_tokens: BTreeSet<String> = tokenize_for_bm25(text).into_iter().collect();
    query_terms
        .iter()
        .filter(|term| doc_tokens.contains(term.as_str()))
        .count()
}

pub fn cosine_similarity(query: &[f32], bytes: &[u8], expected_dimensions: usize) -> Option<f64> {
    if query.len() != expected_dimensions || bytes.len() != expected_dimensions * 4 {
        return None;
    }
    let (vectors, tail) = bytes.as_chunks::<4>();
    if !tail.is_empty() {
        return None;
    }
    let (dot, left, right) = query.iter().zip(vectors).fold(
        (0.0_f64, 0.0_f64, 0.0_f64),
        |(dot, left, right), (q, bytes)| {
            let q = f64::from(*q);
            let v = f64::from(f32::from_le_bytes(*bytes));
            (dot + q * v, left + q * q, right + v * v)
        },
    );
    let norm = (left * right).sqrt();
    (norm.is_finite() && norm > 0.0).then(|| dot / norm)
}

/// Rank candidate chunks using Keyword (BM25 + exact IDs), Semantic (Cosine), or Hybrid (RRF).
pub fn rank_candidates(
    candidates: &[CandidateChunk],
    question: &str,
    query_vector: Option<&[f32]>,
    expected_model: &str,
    expected_dimensions: usize,
    config: &SearchConfig,
) -> Vec<RankedCandidate> {
    if candidates.is_empty() {
        return Vec::new();
    }

    let query_terms = extract_query_terms(question);
    let exact_ids = extract_exact_identifiers(question);
    let anchored: Vec<_> = candidates
        .iter()
        .map(|candidate| {
            exact_ids
                .iter()
                .filter(|id| {
                    candidate
                        .requirement_ids
                        .iter()
                        .any(|known| known.eq_ignore_ascii_case(id))
                })
                .count()
        })
        .collect();

    // 1. BM25 keyword scoring
    let mut doc_tf: Vec<HashMap<String, usize>> = Vec::with_capacity(candidates.len());
    let mut doc_lens: Vec<usize> = Vec::with_capacity(candidates.len());
    let mut df: HashMap<String, usize> = HashMap::new();

    for cand in candidates {
        let tokens = tokenize_for_bm25(&cand.text);
        doc_lens.push(tokens.len().max(1));
        let mut counts: HashMap<String, usize> = HashMap::new();
        for t in tokens {
            *counts.entry(t).or_insert(0) += 1;
        }
        for term in &query_terms {
            if counts.contains_key(term) {
                *df.entry(term.clone()).or_insert(0) += 1;
            }
        }
        doc_tf.push(counts);
    }

    let n_docs = candidates.len() as f64;
    let avgdl = (doc_lens.iter().sum::<usize>() as f64 / n_docs).max(1.0);
    let k1 = 1.2_f64;
    let b = 0.75_f64;

    let mut keyword_scored: Vec<(usize, f64)> = Vec::new();
    for (idx, cand) in candidates.iter().enumerate() {
        let dl = doc_lens[idx] as f64;
        let tf_map = &doc_tf[idx];
        let mut bm25 = 0.0_f64;
        for term in &query_terms {
            let tf = tf_map.get(term).copied().unwrap_or(0) as f64;
            if tf == 0.0 {
                continue;
            }
            let doc_freq = df.get(term).copied().unwrap_or(0) as f64;
            let idf = ((n_docs - doc_freq + 0.5) / (doc_freq + 0.5) + 1.0).ln();
            let denom = tf + k1 * (1.0 - b + b * (dl / avgdl));
            bm25 += idf * ((tf * (k1 + 1.0)) / denom);
        }

        // Exact identifier boost for Jira IDs, BR/FR/NFR/US IDs, error codes, endpoints, DB/function names.
        let mut exact_hits = 0usize;
        for id in &exact_ids {
            if cand
                .requirement_ids
                .iter()
                .any(|r| r.eq_ignore_ascii_case(id))
                || cand.text.match_indices(id).any(|(start, value)| {
                    let identifier_byte =
                        |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'/');
                    !start
                        .checked_sub(1)
                        .and_then(|i| cand.text.as_bytes().get(i))
                        .is_some_and(|b| identifier_byte(*b))
                        && !cand
                            .text
                            .as_bytes()
                            .get(start + value.len())
                            .is_some_and(|b| identifier_byte(*b))
                })
            {
                exact_hits += 1;
            }
        }
        let exact_boost = (exact_hits as f64) * 3.0;
        let total_kw = bm25 + exact_boost;
        if total_kw > 0.0 {
            let approved_tie = if cand.origin == "imported_reference" {
                0.05
            } else {
                0.0
            };
            keyword_scored.push((idx, total_kw + approved_tie));
        }
    }
    keyword_scored.sort_by(|a, b| {
        anchored[b.0]
            .cmp(&anchored[a.0])
            .then_with(|| b.1.total_cmp(&a.1))
            .then_with(|| a.0.cmp(&b.0))
    });
    keyword_scored.truncate(config.keyword_candidates.max(1));

    // 2. Semantic cosine scoring (only matching model + dimensions)
    let mut semantic_scored: Vec<(usize, f64)> = Vec::new();
    let min_cos = if config.strategy == SearchStrategy::Hybrid {
        MIN_HYBRID_COSINE_SCORE
    } else {
        MIN_COSINE_SCORE
    };
    if let Some(qvec) = query_vector
        && qvec.len() == expected_dimensions
    {
        for (idx, cand) in candidates.iter().enumerate() {
            if cand.embedding_model.as_deref() != Some(expected_model)
                || cand.dimensions.unwrap_or(expected_dimensions) != expected_dimensions
            {
                continue;
            }
            if let Some(bytes) = cand.vector_bytes.as_deref()
                && let Some(cos) = cosine_similarity(qvec, bytes, expected_dimensions)
                && cos >= min_cos
            {
                semantic_scored.push((idx, cos));
            }
        }
        semantic_scored.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        semantic_scored.truncate(config.semantic_candidates.max(1));
    }

    let limit = config.final_results.clamp(1, 25);
    let rrf_k = config.rrf_k.max(1) as f64;

    match config.strategy {
        SearchStrategy::Keyword => keyword_scored
            .into_iter()
            .take(limit)
            .enumerate()
            .map(|(rank, (index, score))| RankedCandidate {
                index,
                score,
                keyword_rank: Some(rank + 1),
                semantic_rank: None,
                cosine_similarity: None,
            })
            .collect(),
        SearchStrategy::Semantic => semantic_scored
            .into_iter()
            .take(limit)
            .enumerate()
            .map(|(rank, (index, cos))| RankedCandidate {
                index,
                score: cos,
                keyword_rank: None,
                semantic_rank: Some(rank + 1),
                cosine_similarity: Some(cos),
            })
            .collect(),
        SearchStrategy::Hybrid => {
            if semantic_scored.is_empty() {
                return keyword_scored
                    .into_iter()
                    .take(limit)
                    .enumerate()
                    .map(|(rank, (index, score))| RankedCandidate {
                        index,
                        score,
                        keyword_rank: Some(rank + 1),
                        semantic_rank: None,
                        cosine_similarity: None,
                    })
                    .collect();
            }

            #[derive(Default)]
            struct RrfEntry {
                score: f64,
                kw_rank: Option<usize>,
                sem_rank: Option<usize>,
                cos: Option<f64>,
            }
            let mut fused: BTreeMap<usize, RrfEntry> = BTreeMap::new();
            for (rank, &(idx, _)) in keyword_scored.iter().enumerate() {
                let rrf = 1.0 / (rrf_k + (rank + 1) as f64);
                let entry = fused.entry(idx).or_default();
                entry.score += rrf;
                entry.kw_rank = Some(rank + 1);
            }
            for (rank, &(idx, cos)) in semantic_scored.iter().enumerate() {
                let rrf = 1.0 / (rrf_k + (rank + 1) as f64);
                let entry = fused.entry(idx).or_default();
                entry.score += rrf;
                entry.sem_rank = Some(rank + 1);
                entry.cos = Some(cos);
            }

            let mut results: Vec<RankedCandidate> = fused
                .into_iter()
                .map(|(index, entry)| {
                    let origin_tie = if candidates[index].origin == "imported_reference" {
                        0.0005
                    } else {
                        0.0
                    };
                    RankedCandidate {
                        index,
                        score: entry.score + origin_tie,
                        keyword_rank: entry.kw_rank,
                        semantic_rank: entry.sem_rank,
                        cosine_similarity: entry.cos,
                    }
                })
                .collect();
            results.sort_by(|a, b| {
                anchored[b.index]
                    .cmp(&anchored[a.index])
                    .then_with(|| b.score.total_cmp(&a.score))
                    .then_with(|| a.index.cmp(&b.index))
            });
            results.truncate(limit);
            results
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_cand(text: &str, vec: Option<[f32; 2]>) -> CandidateChunk {
        CandidateChunk {
            name: "ba.md".into(),
            sha256: "abc".into(),
            kind: "business_analysis".into(),
            origin: "imported_reference".into(),
            start_line: 1,
            end_line: 3,
            text: text.into(),
            parent_section: "Section".into(),
            requirement_ids: Vec::new(),
            source_ref: "ba.md:1-3".into(),
            doc_version_label: None,
            embedding_model: vec.map(|_| "gemini-embedding-001".into()),
            dimensions: vec.map(|_| 2),
            vector_bytes: vec.map(|v| v.into_iter().flat_map(f32::to_le_bytes).collect()),
            chunk_ordinal: 0,
            version: 1,
            is_active: true,
        }
    }

    #[test]
    fn exact_identifier_and_rrf_rank_matching_passage_first() {
        let cands = vec![
            make_cand(
                "General checkout overview and payment flow.",
                Some([0.9, 0.1]),
            ),
            make_cand(
                "BR-204: Refunds for /api/v1/orders return ERR_422 when window expired.",
                Some([0.7, 0.7]),
            ),
        ];
        let qvec = [0.7_f32, 0.7];
        let ranked = rank_candidates(
            &cands,
            "BR-204 /api/v1/orders ERR_422",
            Some(&qvec),
            "gemini-embedding-001",
            2,
            &SearchConfig::default(),
        );
        assert_eq!(ranked[0].index, 1);
        assert_eq!(ranked[0].keyword_rank, Some(1));
        assert_eq!(ranked[0].semantic_rank, Some(1));
    }

    #[test]
    fn incompatible_dimensions_are_never_compared() {
        let cands = vec![make_cand("Payment rule", Some([1.0, 0.0]))];
        let qvec = [1.0_f32, 0.0, 0.0];
        let ranked = rank_candidates(
            &cands,
            "unrelated",
            Some(&qvec),
            "gemini-embedding-001",
            3,
            &SearchConfig {
                strategy: SearchStrategy::Semantic,
                ..Default::default()
            },
        );
        assert!(ranked.is_empty());
    }
}
