// SPDX-License-Identifier: Apache-2.0

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

/// Terminal case result recorded by an adapter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Responded,
    Failed,
    Uncertain,
}

/// Whether one attributable provider call reached submission and terminal acknowledgement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CallState {
    Confirmed,
    PossiblySubmitted,
    NotSubmitted,
    Unobserved,
}

/// Source-tagged token counts from a single attributable call.
#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenUsage {
    pub source: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_read_input_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_write_input_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_cost_usd: Option<f64>,
}

impl TokenUsage {
    pub(crate) fn valid(&self) -> bool {
        !self.source.trim().is_empty()
            && self
                .cache_read_input_tokens
                .is_none_or(|n| n <= self.input_tokens)
            && self
                .cache_write_input_tokens
                .is_none_or(|n| n <= self.input_tokens)
            && self
                .estimated_cost_usd
                .is_none_or(|n| n.is_finite() && n >= 0.0)
    }
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Accounting {
    pub(crate) confirmed: usize,
    pub(crate) possibly_submitted: usize,
    pub(crate) not_submitted: usize,
    pub(crate) unobserved: usize,
    pub(crate) token_receipts: usize,
    pub(crate) cache_read_receipts: usize,
    pub(crate) cache_write_receipts: usize,
    pub(crate) reported_input_tokens: u64,
    pub(crate) reported_output_tokens: u64,
    pub(crate) reported_cache_read_input_tokens: u64,
    pub(crate) reported_cache_write_input_tokens: u64,
    pub(crate) billed_receipts: usize,
    pub(crate) reported_billed_usd_micros: u64,
    pub(crate) estimated_receipts: usize,
    pub(crate) reported_estimated_cost_usd: f64,
}

impl Accounting {
    pub(crate) fn add(
        &mut self,
        state: CallState,
        usage: Option<&TokenUsage>,
        billed_usd_micros: Option<u64>,
    ) -> Result<()> {
        match state {
            CallState::Confirmed => self.confirmed += 1,
            CallState::PossiblySubmitted => self.possibly_submitted += 1,
            CallState::NotSubmitted => self.not_submitted += 1,
            CallState::Unobserved => self.unobserved += 1,
        }
        let add = |total: &mut u64, value| -> Result<()> {
            *total = total.checked_add(value).context("usage totals overflow")?;
            Ok(())
        };
        if let Some(usage) = usage {
            self.token_receipts += 1;
            add(&mut self.reported_input_tokens, usage.input_tokens)?;
            add(&mut self.reported_output_tokens, usage.output_tokens)?;
            if let Some(input) = usage.cache_read_input_tokens {
                self.cache_read_receipts += 1;
                add(&mut self.reported_cache_read_input_tokens, input)?;
            }
            if let Some(input) = usage.cache_write_input_tokens {
                self.cache_write_receipts += 1;
                add(&mut self.reported_cache_write_input_tokens, input)?;
            }
            if let Some(cost) = usage.estimated_cost_usd {
                self.estimated_receipts += 1;
                self.reported_estimated_cost_usd += cost;
                ensure!(
                    self.reported_estimated_cost_usd.is_finite(),
                    "estimated costs overflow"
                );
            }
        }
        if let Some(cost) = billed_usd_micros {
            self.billed_receipts += 1;
            add(&mut self.reported_billed_usd_micros, cost)?;
        }
        Ok(())
    }

    pub(crate) fn denominator(&self) -> usize {
        self.confirmed + self.possibly_submitted + self.unobserved
    }
}
