//! Tiny std-only sidecar used by the plugin-host tests. Compiled once per
//! test process by `mock_plugin.rs` with `rustc`, then copied into each
//! plugin directory as the manifest executable.
//!
//! Behaviour is driven by files next to the executable:
//!   mode.txt      ok | bad_version | no_version | error | error_too_large |
//!                 error_unknown | empty | crash_once | crash_always
//!   protocol.txt  handshake protocol_version (default 1)
//!   reply.txt     derived text body for mode=ok
//!
//! It appends one line ("start") per process to starts.log and one raw
//! request JSON line per call to requests.log so tests can assert lifecycle,
//! path and options passthrough without parsing the protocol from outside.

use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};

fn append(dir: &Path, name: &str, line: &str) {
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(dir.join(name)) {
        let _ = writeln!(f, "{line}");
    }
}

fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out
}

fn main() {
    let exe: PathBuf = std::env::current_exe().expect("current_exe");
    let dir = exe.parent().expect("exe parent").to_path_buf();
    append(&dir, "starts.log", "start");
    let mode = fs::read_to_string(dir.join("mode.txt"))
        .unwrap_or_else(|_| "ok".to_string())
        .trim()
        .to_string();
    let proto: u32 = fs::read_to_string(dir.join("protocol.txt"))
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(if mode == "bad_version" { 2 } else { 1 });
    if mode == "no_version" {
        println!("{{\"limits\":{{\"max_input_bytes\":1,\"max_output_chars\":2,\"timeout_ms\":3}}}}");
    } else if mode == "no_limits" {
        println!("{{\"protocol_version\":{proto}}}");
    } else if mode == "bad_limits" {
        println!("{{\"protocol_version\":{proto},\"limits\":\"not-an-object\"}}");
    } else {
        println!(
            "{{\"protocol_version\":{proto},\"limits\":{{\"max_input_bytes\":10,\"max_output_chars\":100,\"timeout_ms\":50}}}}"
        );
    }
    let _ = io::stdout().flush();

    let stdin = io::stdin();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        append(&dir, "requests.log", &line);
        if mode == "crash_once" && !dir.join("crashed.marker").exists() {
            let _ = fs::write(dir.join("crashed.marker"), "1");
            std::process::exit(0);
        }
        if mode == "crash_always" {
            std::process::exit(0);
        }
        if mode == "error" {
            println!("{{\"error\":{{\"code\":\"MODEL_MISSING\",\"detail\":\"missing tessdata\"}}}}");
        } else if mode == "error_too_large" {
            println!("{{\"error\":{{\"code\":\"OVERSIZE\",\"detail\":\"image too big\"}}}}");
        } else if mode == "error_timeout" {
            println!("{{\"error\":{{\"code\":\"TIMED_OUT\",\"detail\":\"engine timed out\"}}}}");
        } else if mode == "error_encrypted" {
            println!("{{\"error\":{{\"code\":\"LOCKED\",\"detail\":\"encrypted model\"}}}}");
        } else if mode == "error_unknown" {
            println!("{{\"error\":{{\"code\":\"WHAT\",\"detail\":\"unknown code\"}}}}");
        } else if mode == "empty" {
            println!("{{\"segments\":[]}}");
        } else {
            let text = fs::read_to_string(dir.join("reply.txt")).unwrap_or_else(|_| {
                format!(
                    "derived:{}",
                    dir.file_name().and_then(|n| n.to_str()).unwrap_or("plugin")
                )
            });
            let text = escape(text.trim_end_matches(['\r', '\n']));
            println!(
                "{{\"segments\":[{{\"text\":\"{text}\",\"label\":\"bogus\",\"confidence\":0.9,\"bbox\":[0,0,1,1]}}]}}"
            );
        }
        let _ = io::stdout().flush();
    }
}
