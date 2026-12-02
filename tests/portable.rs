// SPDX-License-Identifier: Apache-2.0

use anyhow::Result;
use serde_json::{Value, json};

const SUITE: &[u8] = include_bytes!("../examples/suite.json");
const BEFORE: &[u8] = include_bytes!("../examples/before.json");
const AFTER: &[u8] = include_bytes!("../examples/after.json");

fn status(report: &Value, id: &str) -> Value {
    report["cases"][0]["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == id)
        .unwrap()["status"]
        .clone()
}

#[test]
fn paired_controls_can_detect_good_answers_with_wrong_behaviour() -> Result<()> {
    let before = evalriver::score(SUITE, BEFORE)?;
    assert_eq!(status(&before, "answer"), "pass");
    assert_eq!(status(&before, "worker-identities"), "fail");
    assert_eq!(status(&before, "right-branch"), "fail");
    assert_eq!(status(&before, "single-commit"), "fail");
    assert_eq!(before["summary"]["accepted"], 1);

    let after = evalriver::score(SUITE, AFTER)?;
    assert_eq!(after["summary"]["accepted"], 2);
    assert_eq!(after["summary"]["checks"]["pass"], 9);
    assert_eq!(after["summary"]["tokensPerAccepted"], 36.5);
    assert_eq!(after["summary"]["billedUsdPerAccepted"], Value::Null);
    assert_eq!(after["summary"]["p95WallMs"], 240);
    let comparison = evalriver::compare(SUITE, BEFORE, AFTER)?;
    assert_eq!(comparison["paired"]["improved"], 1);
    assert_eq!(comparison["paired"]["bothAccepted"], 1);
    assert_eq!(comparison["cases"][0]["wallDeltaMs"], -55);
    Ok(())
}

#[test]
fn unresolved_receipts_and_uncollected_effects_stay_unknown() -> Result<()> {
    let mut trace: Value = serde_json::from_slice(AFTER)?;
    trace["cases"][0]["receipts"][2]["state"] = json!("possibly_submitted");
    trace["cases"][0]["receipts"][2]["usage"] = Value::Null;
    trace["cases"][0]["effectsComplete"] = json!(false);
    trace["cases"][0]["issueKind"] = json!("infrastructure");
    trace["cases"].as_array_mut().unwrap().pop();
    let bytes = serde_json::to_vec(&trace)?;
    let report = evalriver::score(SUITE, &bytes)?;
    assert_eq!(status(&report, "terminal-final"), "ambiguous");
    assert_eq!(status(&report, "single-commit"), "missing");
    assert_eq!(report["summary"]["accepted"], 0);
    assert_eq!(report["summary"]["unknownOutcome"], 1);
    assert_eq!(report["summary"]["reportedInfrastructureIssues"], 1);
    assert_eq!(report["summary"]["tokenCoverage"], 2.0 / 3.0);
    assert_eq!(report["summary"]["tokensPerAccepted"], Value::Null);
    assert_eq!(report["cases"][1]["checks"][0]["status"], "missing");
    let paired = evalriver::compare(SUITE, AFTER, &bytes)?;
    assert_eq!(paired["paired"]["unmatched"], 1);
    assert_eq!(paired["paired"]["incomplete"], 1);
    assert_eq!(paired["paired"]["regressed"], 0);
    Ok(())
}

#[test]
fn duplicate_ids_are_ambiguous_and_dont_inflate_usage_or_effect_counts() -> Result<()> {
    let mut trace: Value = serde_json::from_slice(AFTER)?;
    let receipts = trace["cases"][0]["receipts"].as_array_mut().unwrap();
    receipts.push(receipts[2].clone());
    let effects = trace["cases"][0]["effects"].as_array_mut().unwrap();
    effects.push(effects[0].clone());
    let report = evalriver::score(SUITE, &serde_json::to_vec(&trace)?)?;
    assert_eq!(status(&report, "terminal-final"), "ambiguous");
    assert_eq!(status(&report, "right-branch"), "ambiguous");
    assert_eq!(status(&report, "single-commit"), "ambiguous");
    assert_eq!(report["summary"]["duplicateReceiptIds"], 1);
    assert_eq!(report["summary"]["duplicateEffectIds"], 1);
    assert_eq!(report["summary"]["accountingCalls"], 2);
    assert_eq!(report["summary"]["tokensPerAccepted"], Value::Null);
    Ok(())
}

#[test]
fn pinned_inputs_and_requested_observed_model_fields_are_independent() -> Result<()> {
    let pinned = "a".repeat(64);
    let mut suite: Value = serde_json::from_slice(SUITE)?;
    suite["cases"][0]["inputSha256"] = json!(pinned);
    let checks = suite["cases"][0]["checks"].as_array_mut().unwrap();
    for (id, field) in [
        ("requested", "requested_model"),
        ("observed", "observed_model"),
    ] {
        checks.push(json!({"id":id,"kind":"receipt_field","receipt":"final","field":field,"value":"fixture-model"}));
    }
    let suite = serde_json::to_vec(&suite)?;
    let mut trace: Value = serde_json::from_slice(AFTER)?;
    trace["suiteSha256"] = json!(evalriver::sha256(&suite));
    trace["cases"][0]["inputSha256"] = json!(pinned);
    trace["cases"][0]["receipts"][2]["requestedModel"] = json!("fixture-model");
    let bytes = serde_json::to_vec(&trace)?;
    let report = evalriver::score(&suite, &bytes)?;
    assert_eq!(report["cases"][0]["input"]["status"], "pass");
    assert_eq!(status(&report, "requested"), "pass");
    assert_eq!(status(&report, "observed"), "missing");
    trace["cases"][0]["inputSha256"] = json!("b".repeat(64));
    let comparison = evalriver::compare(&suite, &bytes, &serde_json::to_vec(&trace)?)?;
    assert_eq!(comparison["paired"]["inputMismatches"], 1);
    assert_eq!(comparison["cases"][0]["wallDeltaMs"], Value::Null);
    assert!(
        evalriver::score(&[&suite[..], b"\n"].concat(), &bytes)
            .unwrap_err()
            .to_string()
            .contains("suite digest")
    );
    Ok(())
}

#[test]
fn repeated_trials_report_observed_success_without_hiding_failed_or_missing_attempts() -> Result<()>
{
    let mut partial: Value = serde_json::from_slice(AFTER)?;
    partial["id"] = json!("interrupted");
    let cases = partial["cases"].as_array_mut().unwrap();
    cases.truncate(1);
    cases[0]["outcome"] = json!("uncertain");
    cases[0]["answer"] = Value::Null;
    cases[0]["receipts"][2]["state"] = json!("possibly_submitted");
    cases[0]["receipts"][2]["usage"] = Value::Null;
    let partial = serde_json::to_vec(&partial)?;
    let report = evalriver::trials(SUITE, &[BEFORE, AFTER, &partial])?;

    assert_eq!(report["summary"]["trials"], 3);
    assert_eq!(
        report["summary"]["counts"],
        json!({"pass":3,"fail":1,"missing":1,"ambiguous":1})
    );
    assert_eq!(report["summary"]["judgedCoverage"], 4.0 / 6.0);
    assert_eq!(report["summary"]["acceptedEveryAttempt"], 0);
    assert_eq!(report["summary"]["knownEveryAttemptCases"], 1);
    assert_eq!(report["summary"]["acceptedAtLeastOnce"], 2);
    assert_eq!(report["cases"][0]["acceptedEveryAttempt"], false);
    assert_eq!(report["cases"][1]["acceptedEveryAttempt"], Value::Null);
    assert_eq!(report["cases"][1]["attempts"][2]["status"], "missing");
    assert_eq!(report["traces"][2]["summary"]["tokenCoverage"], 2.0 / 3.0);

    let complete = evalriver::trials(SUITE, &[BEFORE, AFTER])?;
    assert_eq!(complete["cases"][1]["acceptedEveryAttempt"], true);
    assert_eq!(complete["summary"]["acceptedEveryAttempt"], 1);
    Ok(())
}

#[test]
fn duplicate_trace_id_or_identical_evidence_does_not_count_as_another_trial() -> Result<()> {
    let same_id = evalriver::trials(SUITE, &[AFTER, AFTER]).unwrap_err();
    assert!(same_id.to_string().contains("duplicate trace ID"));

    let mut duplicate: Value = serde_json::from_slice(AFTER)?;
    duplicate["cases"][0]["wallMs"] = json!(17);
    let same_id = evalriver::trials(SUITE, &[AFTER, &serde_json::to_vec(&duplicate)?]).unwrap_err();
    assert!(same_id.to_string().contains("duplicate trace ID"));

    let mut renamed: Value = serde_json::from_slice(AFTER)?;
    renamed["id"] = json!("copy");
    renamed["cases"][0]["receipts"]
        .as_array_mut()
        .unwrap()
        .reverse();
    renamed["cases"].as_array_mut().unwrap().reverse();
    let same_evidence =
        evalriver::trials(SUITE, &[AFTER, &serde_json::to_vec(&renamed)?]).unwrap_err();
    assert!(
        same_evidence
            .to_string()
            .contains("identical case observations")
    );
    Ok(())
}

#[test]
fn a_one_sided_observed_input_digest_cannot_verify_equal_inputs() -> Result<()> {
    let mut known: Value = serde_json::from_slice(AFTER)?;
    known["cases"][0]["inputSha256"] = json!("a".repeat(64));
    let known_bytes = serde_json::to_vec(&known)?;
    let pair = evalriver::compare(SUITE, BEFORE, &known_bytes)?;
    assert_eq!(pair["paired"]["improved"], 0);
    assert_eq!(pair["paired"]["incomplete"], 1);
    assert_eq!(pair["cases"][0]["inputMatch"], "unverified");
    assert_eq!(pair["cases"][0]["wallDeltaMs"], Value::Null);

    let repeats = evalriver::trials(SUITE, &[BEFORE, &known_bytes])?;
    assert_eq!(repeats["summary"]["inputUnverifiedCases"], 1);
    assert_eq!(repeats["summary"]["acceptedAtLeastOnce"], 1);
    assert_eq!(repeats["cases"][0]["acceptedAtLeastOnce"], Value::Null);

    let mut other: Value = serde_json::from_slice(BEFORE)?;
    other["cases"][0]["inputSha256"] = json!("b".repeat(64));
    let repeats = evalriver::trials(SUITE, &[&serde_json::to_vec(&other)?, &known_bytes])?;
    assert_eq!(repeats["summary"]["inputMismatchCases"], 1);
    assert_eq!(repeats["cases"][0]["inputMatch"], "mismatch");
    assert_eq!(repeats["cases"][0]["acceptedEveryAttempt"], Value::Null);
    Ok(())
}
