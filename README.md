# EvalRiver

EvalRiver evaluates agent runs from frozen checks and recorded observations. It scores the answer and can independently check which agent acted, which input branch it used, and whether a downstream effect happened exactly once. EvalRiver runs offline and neither dispatches agents nor asks a model to judge their work. Use it as a local regression verifier when your harness already records durable receipts and downstream effects.

## Run the example

```sh
cargo build --locked --release
target/release/evalriver digest examples/suite.json
target/release/evalriver score examples/suite.json examples/after.json
target/release/evalriver compare examples/suite.json examples/before.json examples/after.json
target/release/evalriver trials examples/suite.json examples/before.json examples/after.json
```

The included synthetic pair has the same correct final answer in both recordings. The before recording reused one worker identity, included a wrong branch entry and committed the effect twice. The second case expects a denied submission with no provider call or effect. A valid report exits successfully even when cases fail. A CLI input or file error exits unsuccessfully.

## Record and score your agent

1. Save a JSON suite with `schemaVersion: 1`, a suite `id`, and an array of cases. Give each case a unique `id` and every check within a case a unique `id`. Freeze this file before recording. Optionally pin the exact input with a case-level `inputSha256`. Keep prompts, fixtures and environments identical between runs.
2. Run your own harness and assemble a trace from its terminal results, durable call receipts, and downstream state. Use the SHA-256 from `evalriver digest SUITE` as `suiteSha256`. The hash covers exact suite bytes, including whitespace. Populate a case-level `inputSha256` from the exact submitted input if pinned.
3. Score each run against the same suite. Compare two runs by case ID. Run repeated trials in separate recordings and keep route, harness and client versions with the raw observations. Include reference behavior, an alternate correct execution, a plausible failure and a no-op control when validating a benchmark.

A minimal [suite](examples/suite.json) and corresponding [trace](examples/after.json) illustrate the format:

```json
{"schemaVersion":1,"id":"smoke","cases":[{"id":"save","checks":[
  {"id":"answer","kind":"exact","value":"Saved"},
  {"id":"one-save","kind":"effect_count","effect":"save","count":1}
]}]}
```

```json
{"schemaVersion":1,"suiteSha256":"<exact suite SHA-256>","id":"smoke-after","cases":[
  {"id":"save","outcome":"responded","answer":"Saved","wallMs":48,
   "receiptsComplete":true,
   "receipts":[{"id":"call-1","name":"final","state":"confirmed","agentId":"writer",
     "usage":{"source":"local-client.completed","inputTokens":12,"outputTokens":2}}],
   "effectsComplete":true,
   "effects":[{"id":"commit-1","name":"save","state":"committed"}]}
]}
```

End-to-end adapters should capture effects independently from the agent's answer or from its own claim of success. Source labels and input digests preserve the recorder's stated evidence. EvalRiver does not authenticate the recorder, verify signatures, decide what a provider actually served, or infer effects from answer text. Handle trace files as sensitively as their source data.

### Deterministic checks

| Kind | Arguments and interpretation |
|---|---|
| `exact` | `value` equals the trimmed terminal reply. |
| `comma_list` | Ordered `values` match one line of comma-separated reply text, allowing leading and trailing whitespace, surrounding quotation marks, and ending punctuation. |
| `tokens` | Case-sensitive `require` and optional `forbid` match complete Unicode letter, digit and hyphen tokens. A colon between ASCII digits joins the digits. |
| `outcome` | `value` is `responded`, `failed`, or `uncertain`. |
| `agent_identity` | The single terminal receipt with the given `receipt` name reports `agentId`. |
| `distinct_agents` | Terminal calls with names in `receipts` represent at least `min` distinct actual agent IDs. Two threads assigned to one agent count once. |
| `lineage` | The named `receipt` records exactly the given `anchor` and the full ordered `lineage`. The selected anchor must occur in that lineage. |
| `receipt_field` | The named `receipt` reports the given `value` for `field`, one of `provider`, `requested_model`, `requested_effort`, `observed_model`, `confirmed_model`, or `history_scope`. Trace fields use camel case. Requested and observed values are independent. |
| `receipt_count` | Exactly `count` confirmed calls share the given `receipt` name. |
| `effect_count` | Exactly `count` distinct committed events share the given `effect` name. |

A confirmed receipt is a recorder-observed terminal acknowledgement. Use `possibly_submitted` when a request may have been submitted, `not_submitted` when it stayed pre-submit, and `unobserved` for an inspection gap. Effects use `committed`, `not_committed`, or `uncertain`. Correlate IDs to durable call and effect identities so retrying the same request cannot look like independent proof. Duplicate IDs in a case remain ambiguous. Confirmations count by actual event or agent identity where applicable. A known excess fails its exact count check even if the rest of the log is incomplete.

Set `receiptsComplete` and `effectsComplete` only when all applicable observations were collected. A complete empty log establishes a known zero. An incomplete empty log has missing evidence. A reported `issueKind` of `agent` or `infrastructure` classifies an observed issue and optional `issue` describes it.

### Read the report

- Each case reports the observed terminal outcome and the status of each named check. A case is accepted when every check and any required input digest pass. Missing cases stay in the denominator. The paired report distinguishes evidenced regressions and improvements from incomplete evidence, unmatched cases, and changed inputs.
- With two or more separately recorded attempts, `trials` reports per-case pass, fail, missing and ambiguous counts. Acceptance in every attempt is false after a known failure and unknown until every other attempt is judged. Acceptance at least once is true after an observed pass and unknown if only failures and incomplete attempts remain. Check the known-case denominators and judged coverage with both counts. Inconsistent input hashes or a one-sided hash make the aggregate for that case unknown. Two unpinned inputs leave equivalence to your benchmark setup.
- A repeated trace ID or identical case observations cannot add a trial, even if a copy is renamed. Distinct recordings alone do not establish statistical independence. A small or curated set gives descriptive counts.
- Wall times are end-to-end milliseconds from the recorder. P50 and p95 use nearest rank over measured cases, including failures. Read `wallMsObservations` with these percentiles. Pairwise deltas require elapsed times in both recordings and consistent input evidence.
- Every attributable submitted, possibly submitted, or unobserved call is part of accounting. Terminal token usage carries its source and may include `cacheReadInputTokens`, `cacheWriteInputTokens` and `estimatedCostUsd`. Cached input is already included in `inputTokens`. Only measured integer `billedUsdMicros` populate actual billing, including explicit zero. Estimates remain separate. Per-accepted totals require full case and call coverage for that measurement and at least one accepted case. Native subscription tokens alone give no billing measurement.

## Embed the library

The Rust functions `evalriver::score`, `evalriver::compare` and `evalriver::trials` take bytes and return a deterministic JSON value. `Trace`, `TraceCase`, `Receipt`, and `Effect` are serializable types for adapters. `legacy` provides scoring compatibility for OpenHavn's earlier paired routing records.

## Related work

- Inspect AI supports scoring saved runs separately from generation. [Inspect scoring workflow](https://inspect.aisi.org.uk/scoring-workflow.html)
- Harbor’s Agent Trajectory Interchange Format carries full interaction histories for inspection and reuse. [Harbor ATIF](https://docs.harborframework.com/agents/atif)
- Anthropic discusses measuring success at least once and consistent success across repeated attempts. [Demystifying evals for AI agents](https://www.anthropic.com/research/demystifying-evals-for-ai-agents)
