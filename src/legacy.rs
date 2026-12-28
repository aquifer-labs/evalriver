// SPDX-License-Identifier: Apache-2.0

//! Compatibility for OpenHavn's first paired routing benchmark format.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::accounting::Accounting;
use crate::rubric::Rubric;
use crate::{CallState, Outcome, TokenUsage, sha256};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Case {
    pub id: String,
    pub prompt: String,
    check: Rubric,
    #[serde(default)]
    min_auto_specialists: usize,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Record<P, A> {
    pub schema_version: u32,
    pub cases_sha256: String,
    pub fixed: Route<P>,
    pub auto: A,
    pub pairs: Vec<Pair<P>>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Route<P> {
    pub provider: P,
    pub model: String,
    pub effort: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Pair<P> {
    pub id: String,
    pub first: Arm,
    pub fixed: Trial<P>,
    pub auto: Trial<P>,
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Arm {
    Fixed,
    Auto,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Trial<P> {
    pub wall_ms: u64,
    pub outcome: Outcome,
    pub answer: Option<String>,
    pub issue: Option<String>,
    pub retries: u32,
    pub calls: Vec<Call<P>>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Call<P> {
    pub phase: Phase,
    pub provider: P,
    pub request_id: String,
    pub thread_id: i64,
    pub bot_id: i64,
    pub entry_id: Option<i64>,
    pub state: CallState,
    pub receipt: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignment_source: Option<Source>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub billed_usd_micros: Option<u64>,
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Source {
    pub thread_id: i64,
    pub entry_id: i64,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Planning,
    Worker,
    Research,
    Monitor,
    Final,
}

impl<P> Call<P> {
    fn attempted(&self) -> bool {
        self.state != CallState::NotSubmitted
    }

    fn usage(&self, source: Option<&str>) -> Result<Option<TokenUsage>> {
        if self.receipt["usage"].is_null() {
            return Ok(None);
        }
        let usage: TokenUsage = serde_json::from_value(self.receipt["usage"].clone())?;
        ensure!(
            source == Some(usage.source.as_str())
                && self.state == CallState::Confirmed
                && usage.valid(),
            "invalid native usage in receipt {}",
            self.request_id,
        );
        Ok(Some(usage))
    }
}

/// Read and validate a version 1 legacy case array and hash its exact bytes.
pub fn read_cases(bytes: &[u8]) -> Result<(Vec<Case>, String)> {
    let cases: Vec<Case> = serde_json::from_slice(bytes).context("invalid benchmark cases")?;
    let mut ids = BTreeSet::new();
    ensure!(!cases.is_empty(), "the case file is empty");
    for case in &cases {
        ensure!(
            !case.id.is_empty()
                && case.id.len() <= 80
                && case
                    .id
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"-_".contains(&c))
                && !case.prompt.trim().is_empty()
                && case.prompt.len() <= 8192
                && case.check.validate()
                && case.min_auto_specialists <= 4,
            "invalid case {:?}",
            case.id,
        );
        ensure!(ids.insert(&case.id), "duplicate case {}", case.id);
    }
    Ok((cases, sha256(bytes)))
}

#[derive(Default)]
struct Summary {
    accepted: usize,
    responded: usize,
    failed: usize,
    uncertain: usize,
    retries: u64,
    wall: Vec<u64>,
    usage: Accounting,
    phases: BTreeMap<Phase, Accounting>,
}

impl Summary {
    fn track<P>(
        &mut self,
        trial: &Trial<P>,
        accepted: bool,
        arm: Arm,
        usage_source: impl Fn(&P) -> Option<&'static str>,
    ) -> Result<()> {
        let mut unique = BTreeSet::new();
        let mut reply_entries = BTreeSet::new();
        let mut finals = 0;
        let mut confirmed_final = false;
        let mut ambiguous_call = false;
        for call in &trial.calls {
            ensure!(
                call.thread_id > 0
                    && call.bot_id > 0
                    && !call.request_id.trim().is_empty()
                    && unique.insert((call.thread_id, &call.request_id)),
                "invalid or duplicate attempt receipt",
            );
            ensure!(
                arm == Arm::Auto || call.phase == Phase::Final,
                "fixed run supplied a team call"
            );
            ensure!(
                call.state != CallState::Confirmed
                    || (call.entry_id.is_some_and(|entry| entry > 0)
                        && call.receipt["acknowledgement"]
                            .as_str()
                            .is_some_and(|value| !value.is_empty())),
                "confirmed call has no durable acknowledgement",
            );
            if let Some(entry) = call.entry_id {
                ensure!(
                    call.state == CallState::Confirmed
                        && reply_entries.insert((call.thread_id, entry)),
                    "invalid or duplicate reply entry"
                );
            }
            ambiguous_call |= matches!(
                call.state,
                CallState::PossiblySubmitted | CallState::Unobserved
            );
            ensure!(
                call.attempted() || call.billed_usd_micros.is_none(),
                "unsubmitted call has measured billing"
            );
            if call.phase == Phase::Final {
                finals += 1;
                confirmed_final |= call.state == CallState::Confirmed;
            }
            let usage = call.usage(usage_source(&call.provider))?;
            self.usage
                .add(call.state, usage.as_ref(), call.billed_usd_micros)?;
            self.phases.entry(call.phase).or_default().add(
                call.state,
                usage.as_ref(),
                call.billed_usd_micros,
            )?;
        }
        ensure!(finals == 1, "each trial requires one final turn");
        match trial.outcome {
            Outcome::Responded => {
                ensure!(
                    confirmed_final
                        && trial
                            .answer
                            .as_ref()
                            .is_some_and(|text| !text.trim().is_empty()),
                    "response has no confirmed final reply"
                );
                self.responded += 1;
            }
            Outcome::Failed | Outcome::Uncertain => {
                ensure!(trial.answer.is_none(), "nonresponse has reply text");
                ensure!(
                    (trial.outcome == Outcome::Uncertain) == ambiguous_call,
                    "nonresponse outcome disagrees with receipt status"
                );
                match trial.outcome {
                    Outcome::Failed => self.failed += 1,
                    Outcome::Uncertain => self.uncertain += 1,
                    Outcome::Responded => unreachable!(),
                }
            }
        }
        self.accepted += usize::from(accepted);
        self.retries += u64::from(trial.retries);
        self.wall.push(trial.wall_ms);
        Ok(())
    }

    fn tokens_per_accepted(&self) -> Option<f64> {
        (self.accepted > 0 && self.usage.token_receipts == self.usage.denominator()).then_some(
            (self.usage.reported_input_tokens as f64 + self.usage.reported_output_tokens as f64)
                / self.accepted as f64,
        )
    }

    fn billed_usd_per_accepted(&self) -> Option<f64> {
        (self.accepted > 0 && self.usage.billed_receipts == self.usage.denominator()).then_some(
            self.usage.reported_billed_usd_micros as f64 / 1_000_000.0 / self.accepted as f64,
        )
    }

    fn report(mut self) -> Value {
        self.wall.sort_unstable();
        let n = self.wall.len();
        let quantile = |percent| self.wall[(n * percent as usize).div_ceil(100) - 1];
        let accounting_calls = self.usage.denominator();
        json!({
            "requests": n,
            "accepted": self.accepted,
            "responded": self.responded,
            "acceptedRate": self.accepted as f64 / n as f64,
            "responseCoverage": self.responded as f64 / n as f64,
            "failed": self.failed,
            "uncertain": self.uncertain,
            "retries": self.retries,
            "accountingCalls": accounting_calls,
            "tokenCoverage": (accounting_calls > 0).then_some(self.usage.token_receipts as f64 / accounting_calls as f64),
            "p50WallMs": quantile(50),
            "p95WallMs": quantile(95),
            "tokensPerAccepted": self.tokens_per_accepted(),
            "billedUsdPerAccepted": self.billed_usd_per_accepted(),
            "usage": self.usage,
            "byPhase": self.phases,
        })
    }
}

/// Score an OpenHavn version 1 paired record with its original report shape.
///
/// The adapter supplies the native usage source allowed for each provider.
pub fn compare<P: Serialize, A: Serialize>(
    cases: &[Case],
    digest: &str,
    record: &Record<P, A>,
    usage_source: impl Fn(&P) -> Option<&'static str> + Copy,
) -> Result<Value> {
    ensure!(
        record.schema_version == 1 && record.cases_sha256 == digest,
        "incompatible benchmark record or case digest"
    );
    let mut pairs = BTreeMap::new();
    for pair in &record.pairs {
        ensure!(
            pairs.insert(&pair.id, pair).is_none(),
            "duplicate run pair {}",
            pair.id
        );
    }
    ensure!(
        !cases.is_empty() && pairs.len() == cases.len(),
        "benchmark requires exactly one pair per case"
    );
    let mut fixed = Summary::default();
    let mut auto = Summary::default();
    let mut comparisons = Vec::new();
    let (mut both, mut only_fixed, mut only_auto) = (0, 0, 0);
    for case in cases {
        let pair = pairs
            .get(&case.id)
            .with_context(|| format!("missing pair {}", case.id))?;
        let fixed_passed = pair
            .fixed
            .answer
            .as_ref()
            .is_some_and(|answer| case.check.passes(answer));
        let auto_passed = pair
            .auto
            .answer
            .as_ref()
            .is_some_and(|answer| case.check.passes(answer));
        fixed
            .track(&pair.fixed, fixed_passed, Arm::Fixed, usage_source)
            .with_context(|| format!("{} · fixed", case.id))?;
        auto.track(&pair.auto, auto_passed, Arm::Auto, usage_source)
            .with_context(|| format!("{} · Auto", case.id))?;
        match (fixed_passed, auto_passed) {
            (true, true) => both += 1,
            (true, false) => only_fixed += 1,
            (false, true) => only_auto += 1,
            _ => {}
        }
        let source = pair
            .auto
            .calls
            .iter()
            .find(|call| call.phase == Phase::Final)
            .and_then(|call| {
                call.receipt["inputEntry"].as_i64().map(|entry_id| Source {
                    thread_id: call.thread_id,
                    entry_id,
                })
            });
        let specialists = pair
            .auto
            .calls
            .iter()
            .filter(|call| {
                matches!(call.phase, Phase::Worker | Phase::Research)
                    && call.state == CallState::Confirmed
            })
            .filter(|call| call.assignment_source.is_some() && call.assignment_source == source)
            .map(|call| call.bot_id)
            .collect::<BTreeSet<_>>()
            .len();
        comparisons.push(json!({
            "id": case.id, "first": pair.first,
            "fixedOutcome": pair.fixed.outcome, "fixedAccepted": fixed_passed, "fixedWallMs": pair.fixed.wall_ms,
            "autoOutcome": pair.auto.outcome, "autoAccepted": auto_passed, "autoWallMs": pair.auto.wall_ms,
            "autoConfirmedSpecialists": specialists,
            "autoSpecialistsRequired": case.min_auto_specialists,
            "autoSpecialistCheckPassed": specialists >= case.min_auto_specialists,
        }));
    }
    let reduction = |fixed: Option<f64>, auto: Option<f64>| {
        let fixed = fixed.filter(|value| *value > 0.0)?;
        Some((fixed - auto?) / fixed)
    };
    Ok(json!({
        "casesSha256": record.cases_sha256,
        "fixedRoute": record.fixed,
        "autoSettings": record.auto,
        "paired": { "bothAccepted": both, "onlyFixedAccepted": only_fixed, "onlyAutoAccepted": only_auto,
            "neitherAccepted": cases.len() - both - only_fixed - only_auto },
        "tokenReductionPerAccepted": reduction(fixed.tokens_per_accepted(), auto.tokens_per_accepted()),
        "billedUsdReductionPerAccepted": reduction(fixed.billed_usd_per_accepted(), auto.billed_usd_per_accepted()),
        "fixed": fixed.report(),
        "auto": auto.report(),
        "cases": comparisons,
    }))
}
