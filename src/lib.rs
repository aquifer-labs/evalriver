// SPDX-License-Identifier: Apache-2.0

//! Score frozen agent benchmarks from portable evidence without running agents.

mod accounting;
pub mod legacy;
mod portable;
mod rubric;

pub use accounting::{CallState, Outcome, TokenUsage};
pub use portable::{
    Effect, EffectState, IssueKind, Receipt, SCHEMA_VERSION, Trace, TraceCase, compare, score,
    trials,
};

use sha2::{Digest, Sha256};

/// SHA-256 of exact file bytes, in lower-case hexadecimal.
#[optimize(speed)]
pub fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
