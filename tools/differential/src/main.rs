//! Reads one hexadecimal input per line and prints one verdict per line.
//! See README.md.

use std::io::{BufWriter, Write, stdin, stdout};

use anyhow::{Context, Result, bail};
use crustline_core::cbor;
use crustline_core::record::Network;
use crustline_core::verifier::Verifier;

const NETWORK: Network = Network(*b"crustdev");
const NOW: u64 = 1_800_000_000_000;

type Verdict = Box<dyn FnMut(&[u8]) -> &'static str>;

fn main() -> Result<()> {
    let mut verifier = Verifier::new(NETWORK);
    let mut verdict: Verdict = match std::env::args().nth(1).as_deref() {
        Some("cbor") => Box::new(|input| match cbor::decode(input) {
            Ok(_) => "valid",
            Err(_) => "invalid",
        }),
        Some("records") => Box::new(move |input| match verifier.process(input, NOW) {
            Ok(_) => "ok",
            Err(code) => code.as_str(),
        }),
        _ => bail!("usage: crustline-differential cbor|records < inputs"),
    };
    let mut output = BufWriter::new(stdout().lock());
    for (number, line) in stdin().lines().enumerate() {
        let input = hex::decode(line?.trim())
            .with_context(|| format!("line {} is not hexadecimal", number + 1))?;
        writeln!(output, "{}", verdict(&input))?;
    }
    Ok(output.flush()?)
}
