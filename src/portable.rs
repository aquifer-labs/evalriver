// SPDX-License-Identifier: Apache-2.0

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::accounting::Accounting;
use crate::rubric::Rubric;
use crate::{CallState, Outcome, TokenUsage, sha256};

pub const SCHEMA_VERSION: u32 = 1;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Suite {
    schema_version: u32,
    id: String,
    cases: Vec<Case>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Case {
    id: String,
    #[serde(default)]
    input_sha256: Option<String>,
    checks: Vec<Check>,
}

#[derive(Deserialize)]
struct Check {
    id: String,
    #[serde(flatten)]
    rule: Rule,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Rule {
    Answer(Rubric),
    Evidence(Evidence),
}

#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum Evidence {
    Outcome {
        value: Outcome,
    },
    AgentIdentity {
        receipt: String,
        agent_id: String,
    },
    DistinctAgents {
        receipts: Vec<String>,
        min: usize,
    },
    Lineage {
        receipt: String,
        anchor: String,
        lineage: Vec<String>,
    },
    ReceiptCount {
        receipt: String,
        count: usize,
    },
    ReceiptField {
        receipt: String,
        field: ReceiptField,
        value: String,
    },
    EffectCount {
        effect: String,
        count: usize,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum ReceiptField {
    Provider,
    RequestedModel,
    RequestedEffort,
    ObservedModel,
    ConfirmedModel,
    HistoryScope,
}

/// Portable recording of one run over a frozen suite.
#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Trace {
    pub schema_version: u32,
    pub suite_sha256: String,
    pub id: String,
    pub cases: Vec<TraceCase>,
}

/// Raw observations for one case. A missing case or observation remains in the score.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TraceCase {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input_sha256: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outcome: Option<Outcome>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub answer: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub issue: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub issue_kind: Option<IssueKind>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wall_ms: Option<u64>,
    #[serde(default)]
    pub receipts_complete: bool,
    #[serde(default)]
    pub receipts: Vec<Receipt>,
    #[serde(default)]
    pub effects_complete: bool,
    #[serde(default)]
    pub effects: Vec<Effect>,
}

/// Classification supplied by the recording adapter when it can identify a failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum IssueKind {
    Agent,
    Infrastructure,
}

/// A named call observed independently of the final answer.
#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Receipt {
    pub id: String,
    pub name: String,
    pub state: CallState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub anchor: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lineage: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requested_model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requested_effort: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub observed_model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub confirmed_model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub history_scope: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usage: Option<TokenUsage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub billed_usd_micros: Option<u64>,
}

/// A downstream effect observation. The ID identifies the durable effect across replays.
#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Effect {
    pub id: String,
    pub name: String,
    pub state: EffectState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EffectState {
    Committed,
    Uncertain,
    NotCommitted,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Status {
    Pass,
    Fail,
    Missing,
    Ambiguous,
}

#[derive(Serialize)]
struct Finding {
    status: Status,
    reason: String,
}

fn finding(status: Status, reason: impl Into<String>) -> Finding {
    Finding {
        status,
        reason: reason.into(),
    }
}

#[derive(Default, Serialize)]
struct Coverage {
    pass: usize,
    fail: usize,
    missing: usize,
    ambiguous: usize,
}

impl Coverage {
    fn add(&mut self, status: Status) {
        match status {
            Status::Pass => self.pass += 1,
            Status::Fail => self.fail += 1,
            Status::Missing => self.missing += 1,
            Status::Ambiguous => self.ambiguous += 1,
        }
    }
}

fn label(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 256
        && !value.chars().any(|c| c.is_whitespace() || c.is_control())
}

fn digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

fn unique_labels<'a>(mut values: impl Iterator<Item = &'a str>) -> bool {
    let mut seen = BTreeSet::new();
    values.all(|value| label(value) && seen.insert(value))
}

fn valid_lineage(anchor: &str, lineage: &[String]) -> bool {
    lineage.iter().any(|id| id == anchor) && unique_labels(lineage.iter().map(String::as_str))
}

impl Rule {
    fn valid(&self) -> bool {
        match self {
            Self::Answer(rubric) => rubric.validate(),
            Self::Evidence(evidence) => match evidence {
                Evidence::Outcome { .. } => true,
                Evidence::AgentIdentity { receipt, agent_id } => label(receipt) && label(agent_id),
                Evidence::DistinctAgents { receipts, min } => {
                    !receipts.is_empty()
                        && *min > 0
                        && unique_labels(receipts.iter().map(String::as_str))
                }
                Evidence::Lineage {
                    receipt,
                    anchor,
                    lineage,
                } => label(receipt) && valid_lineage(anchor, lineage),
                Evidence::ReceiptCount { receipt, .. } => label(receipt),
                Evidence::ReceiptField { receipt, value, .. } => label(receipt) && label(value),
                Evidence::EffectCount { effect, .. } => label(effect),
            },
        }
    }
}

fn suite(bytes: &[u8]) -> Result<Suite> {
    let suite: Suite = serde_json::from_slice(bytes).context("invalid benchmark suite")?;
    ensure!(
        suite.schema_version == SCHEMA_VERSION,
        "unsupported suite schema version"
    );
    ensure!(
        label(&suite.id) && !suite.cases.is_empty(),
        "invalid suite ID or empty suite"
    );
    ensure!(
        unique_labels(suite.cases.iter().map(|case| case.id.as_str())),
        "invalid or duplicate case ID"
    );
    for case in &suite.cases {
        ensure!(
            !case.checks.is_empty()
                && case.input_sha256.as_deref().is_none_or(digest)
                && unique_labels(case.checks.iter().map(|check| check.id.as_str())),
            "invalid input digest or invalid, duplicate, or missing checks for {}",
            case.id
        );
        for check in &case.checks {
            ensure!(
                check.rule.valid(),
                "invalid check {} in {}",
                check.id,
                case.id
            );
        }
    }
    Ok(suite)
}

fn trace(bytes: &[u8], suite_hash: &str) -> Result<Trace> {
    let trace: Trace = serde_json::from_slice(bytes).context("invalid benchmark trace")?;
    ensure!(
        trace.schema_version == SCHEMA_VERSION && trace.suite_sha256 == suite_hash,
        "incompatible benchmark trace or suite digest"
    );
    ensure!(label(&trace.id), "invalid trace ID");
    ensure!(
        unique_labels(trace.cases.iter().map(|case| case.id.as_str())),
        "invalid or duplicate trace case ID"
    );
    for case in &trace.cases {
        ensure!(
            case.input_sha256.as_deref().is_none_or(digest),
            "invalid input digest in {}",
            case.id
        );
        ensure!(
            case.wall_ms.is_none_or(|ms| i64::try_from(ms).is_ok()),
            "invalid elapsed time in {}",
            case.id
        );
        for receipt in &case.receipts {
            ensure!(
                label(&receipt.id)
                    && label(&receipt.name)
                    && receipt.agent_id.as_deref().is_none_or(label)
                    && receipt.anchor.as_deref().is_none_or(label)
                    && receipt.lineage.as_ref().is_none_or(|lineage| {
                        !lineage.is_empty() && unique_labels(lineage.iter().map(String::as_str))
                    }),
                "invalid receipt identity or lineage in {}",
                case.id
            );
            ensure!(
                receipt
                    .usage
                    .as_ref()
                    .is_none_or(|usage| receipt.state == CallState::Confirmed && usage.valid())
                    && (receipt.state != CallState::NotSubmitted
                        || receipt.billed_usd_micros.is_none()),
                "invalid accounting on receipt {} in {}",
                receipt.id,
                case.id
            );
        }
        ensure!(
            case.effects
                .iter()
                .all(|effect| label(&effect.id) && label(&effect.name)),
            "invalid effect identity in {}",
            case.id
        );
    }
    Ok(trace)
}

fn duplicate_ids<'a>(ids: impl Iterator<Item = &'a str>) -> BTreeSet<&'a str> {
    let mut seen = BTreeSet::new();
    ids.filter(|id| !seen.insert(*id)).collect()
}

fn possibly_submitted(state: CallState) -> bool {
    matches!(state, CallState::PossiblySubmitted | CallState::Unobserved)
}

struct Observations<'a> {
    case: &'a TraceCase,
    repeated_receipts: BTreeSet<&'a str>,
    repeated_effects: BTreeSet<&'a str>,
}

impl<'a> Observations<'a> {
    fn new(case: &'a TraceCase) -> Self {
        Self {
            case,
            repeated_receipts: duplicate_ids(
                case.receipts.iter().map(|receipt| receipt.id.as_str()),
            ),
            repeated_effects: duplicate_ids(case.effects.iter().map(|effect| effect.id.as_str())),
        }
    }

    fn named_receipt(&self, name: &str) -> Result<&Receipt, Finding> {
        let mut matched = self
            .case
            .receipts
            .iter()
            .filter(|receipt| receipt.name == name && receipt.state != CallState::NotSubmitted);
        let receipt = matched
            .next()
            .ok_or_else(|| finding(Status::Missing, "no submitted receipt with this name"))?;
        if matched.next().is_some()
            || self.repeated_receipts.contains(receipt.id.as_str())
            || possibly_submitted(receipt.state)
        {
            return Err(finding(
                Status::Ambiguous,
                "multiple observations, duplicate IDs, or no terminal receipt",
            ));
        }
        Ok(receipt)
    }

    fn count(expected: usize, observed: usize, complete: bool, ambiguous: bool) -> Finding {
        let detail = format!("{observed} unambiguous confirmations; expected {expected}");
        if observed > expected {
            finding(Status::Fail, detail)
        } else if ambiguous {
            finding(
                Status::Ambiguous,
                format!("{detail}; some observations cannot be resolved"),
            )
        } else if !complete {
            finding(
                Status::Missing,
                format!("{detail}; observation log is incomplete"),
            )
        } else {
            matches_expected(observed == expected, &detail)
        }
    }

    fn evidence(&self, rule: &Evidence) -> Finding {
        match rule {
            Evidence::Outcome { value } => self.case.outcome.map_or_else(
                || finding(Status::Missing, "no terminal outcome recorded"),
                |actual| matches_expected(actual == *value, &format!("recorded {actual:?}; expected {value:?}")),
            ),
            Evidence::AgentIdentity { receipt, agent_id } => self.named_receipt(receipt).map_or_else(
                |finding| finding,
                |receipt| compare_field(receipt.agent_id.as_deref(), agent_id),
            ),
            Evidence::DistinctAgents { receipts, min } => {
                let mut agents = BTreeSet::new();
                let mut missing_identity = false;
                let mut ambiguous = false;
                for receipt in self.case.receipts.iter()
                    .filter(|receipt| receipts.contains(&receipt.name) && receipt.state != CallState::NotSubmitted)
                {
                    if self.repeated_receipts.contains(receipt.id.as_str()) || possibly_submitted(receipt.state) {
                        ambiguous = true;
                    } else if let Some(id) = receipt.agent_id.as_deref() {
                        agents.insert(id);
                    } else {
                        missing_identity = true;
                    }
                }
                let detail = format!("{} unambiguous agent identities; expected at least {min}", agents.len());
                if agents.len() >= *min {
                    finding(Status::Pass, detail)
                } else if ambiguous {
                    finding(Status::Ambiguous, format!("{detail}; some receipts cannot be resolved"))
                } else if missing_identity || !self.case.receipts_complete {
                    finding(Status::Missing, format!("{detail}; identity or receipt coverage is incomplete"))
                } else {
                    finding(Status::Fail, detail)
                }
            }
            Evidence::Lineage { receipt, anchor, lineage } => self.named_receipt(receipt).map_or_else(
                |finding| finding,
                |receipt| match (&receipt.anchor, &receipt.lineage) {
                    (Some(actual_anchor), Some(actual_lineage)) => matches_expected(
                        (actual_anchor, actual_lineage) == (anchor, lineage),
                        &format!("recorded anchor {actual_anchor:?} and lineage {actual_lineage:?}; expected {anchor:?} and {lineage:?}"),
                    ),
                    _ => finding(Status::Missing, "the anchor or ordered lineage is absent"),
                },
            ),
            Evidence::ReceiptCount { receipt, count } => {
                let mut confirmed = 0;
                let mut ambiguous = false;
                for row in self.case.receipts.iter().filter(|row| row.name == *receipt) {
                    match row.state {
                        CallState::NotSubmitted => {}
                        CallState::Confirmed if !self.repeated_receipts.contains(row.id.as_str()) => confirmed += 1,
                        _ => ambiguous = true,
                    }
                }
                Self::count(*count, confirmed, self.case.receipts_complete, ambiguous)
            }
            Evidence::ReceiptField { receipt, field, value } => self.named_receipt(receipt).map_or_else(
                |finding| finding,
                |receipt| compare_field(match field {
                    ReceiptField::Provider => &receipt.provider,
                    ReceiptField::RequestedModel => &receipt.requested_model,
                    ReceiptField::RequestedEffort => &receipt.requested_effort,
                    ReceiptField::ObservedModel => &receipt.observed_model,
                    ReceiptField::ConfirmedModel => &receipt.confirmed_model,
                    ReceiptField::HistoryScope => &receipt.history_scope,
                }.as_deref(), value),
            ),
            Evidence::EffectCount { effect, count } => {
                let mut committed = 0;
                let mut ambiguous = false;
                for row in self.case.effects.iter().filter(|row| row.name == *effect) {
                    match row.state {
                        EffectState::NotCommitted => {}
                        EffectState::Committed if !self.repeated_effects.contains(row.id.as_str()) => committed += 1,
                        _ => ambiguous = true,
                    }
                }
                Self::count(*count, committed, self.case.effects_complete, ambiguous)
            }
        }
    }
}

fn matches_expected(matches: bool, detail: &str) -> Finding {
    finding(if matches { Status::Pass } else { Status::Fail }, detail)
}

fn compare_field(observed: Option<&str>, expected: &str) -> Finding {
    observed.map_or_else(
        || finding(Status::Missing, "the requested evidence field is absent"),
        |actual| {
            matches_expected(
                actual == expected,
                &format!("recorded {actual:?}; expected {expected:?}"),
            )
        },
    )
}

#[optimize(speed)]
fn evaluate(rule: &Rule, observations: &Observations<'_>) -> Finding {
    match rule {
        Rule::Answer(rubric) => match (&observations.case.outcome, &observations.case.answer) {
            (Some(Outcome::Responded), Some(answer)) if !answer.trim().is_empty() => {
                let matched = rubric.passes(answer);
                matches_expected(
                    matched,
                    if matched {
                        "answer matches the rubric"
                    } else {
                        "answer differs from the rubric"
                    },
                )
            }
            (Some(Outcome::Uncertain), _) | (Some(Outcome::Failed), Some(_)) => {
                finding(Status::Ambiguous, "no unambiguous terminal answer")
            }
            (Some(Outcome::Failed), None) => {
                finding(Status::Fail, "the run ended without an answer")
            }
            _ => finding(
                Status::Missing,
                "terminal response or answer text is missing",
            ),
        },
        Rule::Evidence(rule) => observations.evidence(rule),
    }
}

#[derive(Serialize)]
struct CheckReport<'a> {
    id: &'a str,
    #[serde(flatten)]
    finding: Finding,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CaseReport<'a> {
    id: &'a str,
    accepted: bool,
    outcome: Option<Outcome>,
    issue: Option<&'a str>,
    issue_kind: Option<IssueKind>,
    recorded: bool,
    recorded_input_sha256: Option<&'a str>,
    duplicate_receipt_ids: usize,
    duplicate_effect_ids: usize,
    wall_ms: Option<u64>,
    receipts_complete: bool,
    effects_complete: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    input: Option<Finding>,
    checks: Vec<CheckReport<'a>>,
}

impl CaseReport<'_> {
    fn verdict(&self) -> Status {
        if self.accepted {
            return Status::Pass;
        }
        match self.input.as_ref().map(|input| input.status) {
            Some(Status::Missing) => return Status::Missing,
            Some(Status::Fail) => return Status::Ambiguous,
            _ => {}
        }
        let has = |status| {
            self.checks
                .iter()
                .any(|check| check.finding.status == status)
        };
        if has(Status::Fail) {
            Status::Fail
        } else if has(Status::Ambiguous) {
            Status::Ambiguous
        } else {
            Status::Missing
        }
    }

    fn judged(&self) -> bool {
        matches!(self.verdict(), Status::Pass | Status::Fail)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum InputMatch {
    Matched,
    Unpinned,
    Unverified,
    Mismatch,
}

impl InputMatch {
    fn comparable(self) -> bool {
        matches!(self, Self::Matched | Self::Unpinned)
    }
}

fn input_match<'a, 'b>(rows: impl IntoIterator<Item = &'a CaseReport<'b>>) -> InputMatch
where
    'b: 'a,
{
    let mut digest = None;
    let mut incomplete = false;
    let mut missing_pin = false;
    for row in rows {
        match row.input.as_ref().map(|input| input.status) {
            Some(Status::Fail) => return InputMatch::Mismatch,
            Some(Status::Missing) => missing_pin = true,
            _ => {}
        }
        match row.recorded_input_sha256 {
            Some(observed) if digest.is_some_and(|known| known != observed) => {
                return InputMatch::Mismatch;
            }
            Some(observed) => digest = Some(observed),
            None => incomplete = true,
        }
    }
    match (missing_pin, digest, incomplete) {
        (true, _, _) | (false, Some(_), true) => InputMatch::Unverified,
        (false, Some(_), false) => InputMatch::Matched,
        (false, None, _) => InputMatch::Unpinned,
    }
}

struct Report<'a> {
    summary: Value,
    cases: Vec<CaseReport<'a>>,
}

#[optimize(speed)]
fn score_run<'a>(suite: &'a Suite, trace: &'a Trace) -> Result<Report<'a>> {
    let recorded: BTreeMap<_, _> = trace
        .cases
        .iter()
        .map(|case| (case.id.as_str(), case))
        .collect();
    let frozen: BTreeSet<_> = suite.cases.iter().map(|case| case.id.as_str()).collect();
    for case in recorded.keys() {
        ensure!(
            frozen.contains(case),
            "trace case {case} is absent from the frozen suite"
        );
    }
    let mut coverage = Coverage::default();
    let mut inputs = Coverage::default();
    let mut accounting = Accounting::default();
    let mut accepted = 0;
    let mut complete_receipts = 0;
    let mut complete_effects = 0;
    let mut responded = 0;
    let mut failed = 0;
    let mut uncertain = 0;
    let mut duplicate_receipt_ids = 0;
    let mut duplicate_effect_ids = 0;
    let mut reported_agent_issues = 0;
    let mut reported_infrastructure_issues = 0;
    let mut walls = Vec::new();
    let mut cases = Vec::new();
    for case in &suite.cases {
        let row = recorded.get(case.id.as_str()).copied();
        let observations = row.map(Observations::new);
        let input = case.input_sha256.as_ref().map(|expected| {
            compare_field(row.and_then(|row| row.input_sha256.as_deref()), expected)
        });
        if let Some(input) = &input {
            inputs.add(input.status);
        }
        let checks: Vec<_> = case
            .checks
            .iter()
            .map(|check| {
                let finding = observations.as_ref().map_or_else(
                    || finding(Status::Missing, "case is absent from the trace"),
                    |row| evaluate(&check.rule, row),
                );
                coverage.add(finding.status);
                CheckReport {
                    id: &check.id,
                    finding,
                }
            })
            .collect();
        let passed = input
            .as_ref()
            .is_none_or(|input| input.status == Status::Pass)
            && checks
                .iter()
                .all(|check| check.finding.status == Status::Pass);
        accepted += usize::from(passed);
        let mut repeated_receipts = 0;
        let mut repeated_effects = 0;
        if let Some(observations) = observations {
            let row = observations.case;
            let ids = &observations.repeated_receipts;
            complete_receipts += usize::from(row.receipts_complete && ids.is_empty());
            complete_effects +=
                usize::from(row.effects_complete && observations.repeated_effects.is_empty());
            repeated_receipts = ids.len();
            repeated_effects = observations.repeated_effects.len();
            duplicate_receipt_ids += repeated_receipts;
            duplicate_effect_ids += repeated_effects;
            reported_agent_issues += usize::from(row.issue_kind == Some(IssueKind::Agent));
            reported_infrastructure_issues +=
                usize::from(row.issue_kind == Some(IssueKind::Infrastructure));
            match row.outcome {
                Some(Outcome::Responded) => responded += 1,
                Some(Outcome::Failed) => failed += 1,
                Some(Outcome::Uncertain) => uncertain += 1,
                None => {}
            }
            for receipt in row
                .receipts
                .iter()
                .filter(|receipt| !ids.contains(receipt.id.as_str()))
            {
                accounting.add(
                    receipt.state,
                    receipt.usage.as_ref(),
                    receipt.billed_usd_micros,
                )?;
            }
            if let Some(wall) = row.wall_ms {
                walls.push(wall);
            }
        }
        cases.push(CaseReport {
            id: &case.id,
            accepted: passed,
            outcome: row.and_then(|row| row.outcome),
            issue: row.and_then(|row| row.issue.as_deref()),
            issue_kind: row.and_then(|row| row.issue_kind),
            recorded: row.is_some(),
            recorded_input_sha256: row.and_then(|row| row.input_sha256.as_deref()),
            duplicate_receipt_ids: repeated_receipts,
            duplicate_effect_ids: repeated_effects,
            wall_ms: row.and_then(|row| row.wall_ms),
            receipts_complete: row.is_some_and(|row| row.receipts_complete),
            effects_complete: row.is_some_and(|row| row.effects_complete),
            input,
            checks,
        });
    }
    walls.sort_unstable();
    let wall_percentile = |percent: usize| {
        (!walls.is_empty()).then(|| walls[(walls.len() * percent).div_ceil(100) - 1])
    };
    let n = cases.len();
    let calls = accounting.denominator();
    let coverage_rate = |observed| (calls > 0).then_some(observed as f64 / calls as f64);
    let per_accepted = |receipts, numerator| {
        (accepted > 0 && complete_receipts == n && receipts == calls)
            .then_some(numerator / accepted as f64)
    };
    let summary = json!({
        "cases": n,
        "accepted": accepted,
        "acceptedRate": accepted as f64 / n as f64,
        "responded": responded,
        "failed": failed,
        "uncertain": uncertain,
        "unknownOutcome": n - responded - failed - uncertain,
        "reportedAgentIssues": reported_agent_issues,
        "reportedInfrastructureIssues": reported_infrastructure_issues,
        "checks": coverage,
        "inputs": inputs,
        "receiptsCompleteCases": complete_receipts,
        "effectsCompleteCases": complete_effects,
        "wallMsObservations": walls.len(),
        "p50WallMs": wall_percentile(50),
        "p95WallMs": wall_percentile(95),
        "accountingCalls": calls,
        "duplicateReceiptIds": duplicate_receipt_ids,
        "duplicateEffectIds": duplicate_effect_ids,
        "tokenCoverage": coverage_rate(accounting.token_receipts),
        "billedCoverage": coverage_rate(accounting.billed_receipts),
        "tokensPerAccepted": per_accepted(accounting.token_receipts, accounting.reported_input_tokens as f64 + accounting.reported_output_tokens as f64),
        "billedUsdPerAccepted": per_accepted(accounting.billed_receipts, accounting.reported_billed_usd_micros as f64 / 1_000_000.0),
        "usage": accounting,
    });
    Ok(Report { summary, cases })
}

fn canonical(mut value: Value) -> Value {
    value.sort_all_objects();
    value
}

/// Score a portable version 1 trace against the exact bytes of its frozen suite.
pub fn score(suite_bytes: &[u8], trace_bytes: &[u8]) -> Result<Value> {
    let hash = sha256(suite_bytes);
    let suite = suite(suite_bytes)?;
    let trace = trace(trace_bytes, &hash)?;
    let report = score_run(&suite, &trace)?;
    Ok(canonical(json!({
        "schemaVersion": SCHEMA_VERSION,
        "suiteId": suite.id,
        "suiteSha256": hash,
        "traceId": trace.id,
        "summary": report.summary,
        "cases": report.cases,
    })))
}

/// Compare two recordings of the same suite by case ID, including missing evidence.
pub fn compare(suite_bytes: &[u8], before_bytes: &[u8], after_bytes: &[u8]) -> Result<Value> {
    let hash = sha256(suite_bytes);
    let suite = suite(suite_bytes)?;
    let before = trace(before_bytes, &hash)?;
    let after = trace(after_bytes, &hash)?;
    let left = score_run(&suite, &before)?;
    let right = score_run(&suite, &after)?;
    let mut improved = 0;
    let mut regressed = 0;
    let mut both_accepted = 0;
    let mut neither_accepted = 0;
    let mut input_mismatches = 0;
    let mut unmatched = 0;
    let mut incomplete = 0;
    let mut cases = Vec::new();
    for (before, after) in left.cases.iter().zip(&right.cases) {
        let input = input_match([before, after]);
        let comparable = input.comparable();
        let transition = match (
            input == InputMatch::Mismatch,
            before.recorded && after.recorded,
            comparable && before.judged() && after.judged(),
            before.accepted,
            after.accepted,
        ) {
            (true, _, _, _, _) => {
                input_mismatches += 1;
                "input_mismatch"
            }
            (_, false, _, _, _) => {
                unmatched += 1;
                "unmatched"
            }
            (_, _, false, _, _) => {
                incomplete += 1;
                "incomplete"
            }
            (_, _, _, false, true) => {
                improved += 1;
                "improved"
            }
            (_, _, _, true, false) => {
                regressed += 1;
                "regressed"
            }
            (_, _, _, true, true) => {
                both_accepted += 1;
                "both_accepted"
            }
            (_, _, _, false, false) => {
                neither_accepted += 1;
                "neither_accepted"
            }
        };
        let wall_delta = before
            .wall_ms
            .zip(after.wall_ms)
            .filter(|_| comparable)
            .map(|(before, after)| after as i64 - before as i64);
        cases.push(json!({
            "id": before.id,
            "transition": transition,
            "inputMatch": input,
            "wallDeltaMs": wall_delta,
            "before": before,
            "after": after,
        }));
    }
    Ok(canonical(json!({
        "schemaVersion": SCHEMA_VERSION,
        "suiteId": suite.id,
        "suiteSha256": hash,
        "before": { "traceId": before.id, "summary": left.summary },
        "after": { "traceId": after.id, "summary": right.summary },
        "paired": { "improved": improved, "regressed": regressed, "bothAccepted": both_accepted, "neitherAccepted": neither_accepted, "unmatched": unmatched, "incomplete": incomplete, "inputMismatches": input_mismatches },
        "cases": cases,
    })))
}

/// Summarize separate recordings over the same frozen suite. A repeated trace ID or
/// repeated case observations under a new ID cannot count as a fresh trial.
pub fn trials(suite_bytes: &[u8], trace_bytes: &[impl AsRef<[u8]>]) -> Result<Value> {
    ensure!(
        trace_bytes.len() >= 2,
        "trials require at least two recordings"
    );
    let hash = sha256(suite_bytes);
    let suite = suite(suite_bytes)?;
    let traces: Vec<_> = trace_bytes
        .iter()
        .map(|bytes| trace(bytes.as_ref(), &hash))
        .collect::<Result<_>>()?;

    let mut ids = BTreeSet::new();
    let mut observations = BTreeMap::new();
    let mut reports = Vec::new();
    for trace in &traces {
        ensure!(
            ids.insert(trace.id.as_str()),
            "duplicate trace ID {}; supply separately recorded trials",
            trace.id
        );
        let cases: BTreeMap<_, _> = trace.cases.iter().map(|case| (&case.id, case)).collect();
        let mut evidence = canonical(serde_json::to_value(cases)?);
        if let Some(cases) = evidence.as_object_mut() {
            for case in cases.values_mut() {
                for field in ["receipts", "effects"] {
                    if let Some(rows) = case[field].as_array_mut() {
                        rows.sort_by_cached_key(Value::to_string);
                    }
                }
            }
        }
        let fingerprint = sha256(&serde_json::to_vec(&evidence)?);
        if let Some(previous) = observations.insert(fingerprint, &trace.id) {
            anyhow::bail!(
                "traces {previous} and {} have identical case observations",
                trace.id
            );
        }
        reports.push(score_run(&suite, trace)?);
    }

    let mut totals = Coverage::default();
    let mut every_count = 0;
    let mut once_count = 0;
    let mut known_every = 0;
    let mut known_once = 0;
    let mut mismatched_inputs = 0;
    let mut unverified_inputs = 0;
    let mut cases = Vec::new();
    let n = traces.len();
    for (index, case) in suite.cases.iter().enumerate() {
        let rows: Vec<_> = reports.iter().map(|report| &report.cases[index]).collect();
        let input = input_match(rows.iter().copied());
        mismatched_inputs += usize::from(input == InputMatch::Mismatch);
        unverified_inputs += usize::from(input == InputMatch::Unverified);
        let mut counts = Coverage::default();
        let attempts: Vec<_> = traces
            .iter()
            .zip(rows)
            .map(|(trace, row)| {
                let status = row.verdict();
                counts.add(status);
                totals.add(status);
                json!({"traceId": trace.id, "status": status, "result": row})
            })
            .collect();

        let every = if !input.comparable() {
            None
        } else if counts.fail > 0 {
            Some(false)
        } else {
            (counts.pass == n).then_some(true)
        };
        let once = if !input.comparable() {
            None
        } else if counts.pass > 0 {
            Some(true)
        } else {
            (counts.fail == n).then_some(false)
        };
        every_count += usize::from(every == Some(true));
        once_count += usize::from(once == Some(true));
        known_every += usize::from(every.is_some());
        known_once += usize::from(once.is_some());
        cases.push(json!({
            "id": case.id,
            "inputMatch": input,
            "counts": counts,
            "judgedCoverage": (counts.pass + counts.fail) as f64 / n as f64,
            "acceptedEveryAttempt": every,
            "acceptedAtLeastOnce": once,
            "attempts": attempts,
        }));
    }
    let per_trace: Vec<_> = traces
        .iter()
        .zip(reports)
        .map(|(trace, report)| json!({"traceId": trace.id, "summary": report.summary}))
        .collect();
    Ok(canonical(json!({
        "schemaVersion": SCHEMA_VERSION,
        "suiteId": suite.id,
        "suiteSha256": hash,
        "summary": {
            "trials": n,
            "cases": suite.cases.len(),
            "counts": totals,
            "judgedCoverage": (totals.pass + totals.fail) as f64 / n as f64 / suite.cases.len() as f64,
            "acceptedEveryAttempt": every_count,
            "knownEveryAttemptCases": known_every,
            "acceptedAtLeastOnce": once_count,
            "knownAtLeastOnceCases": known_once,
            "inputMismatchCases": mismatched_inputs,
            "inputUnverifiedCases": unverified_inputs,
        },
        "traces": per_trace,
        "cases": cases,
    })))
}
