use super::provider::TokenUsage;
use serde::{Deserialize, Serialize};

const EST_INPUT_USD_PER_1M: f64 = 0.30;
const EST_OUTPUT_USD_PER_1M: f64 = 2.50;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentBudget {
    pub max_calls: u32,
    pub max_input_tokens: u64,
    pub max_output_tokens: u64,
    pub max_estimated_usd: f64,
    pub calls_made: u32,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub estimated_usd: f64,
}

impl Default for AgentBudget {
    fn default() -> Self {
        Self {
            max_calls: 12,
            max_input_tokens: 60_000,
            max_output_tokens: 16_000,
            max_estimated_usd: 1.00,
            calls_made: 0,
            input_tokens: 0,
            output_tokens: 0,
            estimated_usd: 0.0,
        }
    }
}

impl AgentBudget {
    pub fn check_response_usage(&self, is_local: bool) -> Result<(), String> {
        if self.input_tokens > self.max_input_tokens
            || self.output_tokens > self.max_output_tokens
            || (!is_local && self.estimated_usd > self.max_estimated_usd)
        {
            return Err("provider response exceeded the remaining agent budget".into());
        }
        Ok(())
    }

    pub fn check_before_call(&self, is_local: bool) -> Result<(), String> {
        if self.calls_made >= self.max_calls {
            return Err(format!(
                "agent call budget exhausted ({}/{})",
                self.calls_made, self.max_calls
            ));
        }
        if self.input_tokens >= self.max_input_tokens {
            return Err(format!(
                "agent input token budget exhausted ({}/{})",
                self.input_tokens, self.max_input_tokens
            ));
        }
        if self.output_tokens >= self.max_output_tokens {
            return Err(format!(
                "agent output token budget exhausted ({}/{})",
                self.output_tokens, self.max_output_tokens
            ));
        }
        if !is_local && self.estimated_usd >= self.max_estimated_usd {
            return Err(format!(
                "agent estimated USD budget exhausted (${:.4}/${:.4})",
                self.estimated_usd, self.max_estimated_usd
            ));
        }
        Ok(())
    }

    pub fn record_call(&mut self, usage: TokenUsage, is_local: bool) {
        self.calls_made += 1;
        self.input_tokens = self.input_tokens.saturating_add(usage.input_tokens);
        let generated = usage.output_tokens.saturating_add(usage.reasoning_tokens);
        self.output_tokens = self.output_tokens.saturating_add(generated);
        if !is_local {
            let delta = (usage.input_tokens as f64 / 1_000_000.0) * EST_INPUT_USD_PER_1M
                + (generated as f64 / 1_000_000.0) * EST_OUTPUT_USD_PER_1M;
            self.estimated_usd += delta;
        }
    }
}
