//! Verdict CLI for the Excel-limit stress harness (#303/#309).
//!
//! Usage: excel-verdict <input.json> <summary.txt> <results.tsv>
//!
//! input.json is the shared JSON vector (samples + records + rounds). The CLI
//! applies the pre-declared rules in rstxt_parsers::excel_verdict and writes
//! both output files as UTF-8 without BOM. Only `OK` goes to stdout so a
//! Windows PowerShell 5.1 host never has to decode CJK from a native stream.

use std::fs;
use std::io::Read;
use std::process;

use rstxt_parsers::excel_verdict::{compute_verdict, VerdictInput};

fn fail(msg: &str) -> ! {
    eprintln!("excel-verdict: {msg}");
    process::exit(2);
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() != 3 {
        eprintln!("usage: excel-verdict <input.json> <summary.txt> <results.tsv>");
        process::exit(2);
    }
    let mut raw = String::new();
    fs::File::open(&args[0])
        .and_then(|mut f| f.read_to_string(&mut raw))
        .unwrap_or_else(|e| fail(&format!("read {}: {e}", args[0])));
    let input: VerdictInput =
        serde_json::from_str(&raw).unwrap_or_else(|e| fail(&format!("parse {}: {e}", args[0])));
    let verdict = compute_verdict(&input.records, input.rounds);
    fs::write(&args[1], verdict.summary.as_bytes())
        .unwrap_or_else(|e| fail(&format!("write {}: {e}", args[1])));
    fs::write(&args[2], verdict.tsv.as_bytes())
        .unwrap_or_else(|e| fail(&format!("write {}: {e}", args[2])));
    println!("OK");
}
