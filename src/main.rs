// SPDX-License-Identifier: Apache-2.0

use std::ffi::OsStr;
use std::fs;
use std::io::{self, Write};
use std::path::Path;

use anyhow::{Context, Result, bail};

const USAGE: &str = "Usage:
  evalriver digest SUITE
  evalriver score SUITE TRACE
  evalriver compare SUITE BEFORE AFTER
  evalriver trials SUITE TRACE TRACE [TRACE ...]";

fn read(path: &OsStr) -> Result<Vec<u8>> {
    fs::read(path).with_context(|| format!("reading {}", Path::new(path).display()))
}

fn main() -> Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let mut out = io::stdout().lock();
    let report = match args.as_slice() {
        [help] if help == "--help" || help == "-h" => {
            writeln!(out, "{USAGE}")?;
            return Ok(());
        }
        [version] if version == "--version" || version == "-V" => {
            writeln!(out, "evalriver {}", env!("CARGO_PKG_VERSION"))?;
            return Ok(());
        }
        [action, suite] if action == "digest" => {
            writeln!(out, "{}", evalriver::sha256(&read(suite)?))?;
            return Ok(());
        }
        [action, suite, trace] if action == "score" => {
            evalriver::score(&read(suite)?, &read(trace)?)?
        }
        [action, suite, before, after] if action == "compare" => {
            evalriver::compare(&read(suite)?, &read(before)?, &read(after)?)?
        }
        [action, suite, traces @ ..] if action == "trials" => {
            let traces = traces
                .iter()
                .map(|path| read(path))
                .collect::<Result<Vec<_>>>()?;
            evalriver::trials(&read(suite)?, &traces)?
        }
        _ => bail!("{USAGE}"),
    };
    serde_json::to_writer_pretty(&mut out, &report)?;
    writeln!(out)?;
    Ok(())
}
