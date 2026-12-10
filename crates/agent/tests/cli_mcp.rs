//! End-to-end acceptance for 票 #106: run the real binary through
//! `std::process::Command`, assert the JSON shapes, the MCP envelopes, and —
//! the contract that matters most — that every read-only op leaves the data
//! directory byte-for-byte untouched.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use rstxt_core::registry::{
    FailReason, FileRecord, FileStatus, Registry, UnsupportedFile,
};
use rstxt_core::schema::{build_schema, register_tokenizers};

const BIN: &str = env!("CARGO_BIN_EXE_rstxt-agent");

struct Fixture {
    dir: PathBuf,
    note: PathBuf,
    code: PathBuf,
    broken: PathBuf,
}

fn unique_dir(tag: &str) -> PathBuf {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "rstxt-agent-e2e-{tag}-{}-{nanos}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed),
    ));
    let _ = fs::remove_dir_all(&dir); // stale leftover from a crashed run
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// `remove_dir_all` with short retries (#140): under parallel test load the OS
/// can transiently refuse the removal (observed `DirectoryNotEmpty`); a real
/// failure still panics.
fn remove_dir_all_retry(dir: &Path) {
    use std::time::Duration;
    for attempt in 0..5u32 {
        match fs::remove_dir_all(dir) {
            Ok(()) => return,
            Err(_) if attempt < 4 => {
                std::thread::sleep(Duration::from_millis(50 * u64::from(attempt + 1)));
            }
            Err(e) => panic!("remove_dir_all({}) failed after retries: {e}", dir.display()),
        }
    }
}

fn indexed(path: &Path, category: &str, size: i64) -> FileRecord {
    FileRecord {
        path: path.to_string_lossy().into_owned(),
        ext: path
            .extension()
            .map(|e| e.to_string_lossy().into_owned())
            .unwrap_or_default(),
        category: category.to_string(),
        mtime_i64: 1_700_000_000,
        size,
        indexed_at: Some(1_700_000_100),
        status: FileStatus::Indexed,
        fail_detail: None,
        failed_at: None,
        no_text_layer: false,
    }
}

fn seed(tag: &str) -> Fixture {
    let dir = unique_dir(tag);
    let note = dir.join("notes.md");
    let code = dir.join("main.rs");
    let broken = dir.join("broken.txt");

    let note_text = "alpha needle 报告 beta";
    let code_text = "fn main() { let needle = 1; } // 代码";
    fs::write(&note, note_text).unwrap();
    fs::write(&code, code_text).unwrap();
    fs::write(&broken, [0xff, 0x00, 0x01]).unwrap();

    let note_record = indexed(&note, "text", note_text.len() as i64);
    let code_record = indexed(&code, "code", code_text.len() as i64);
    let failed = FileRecord {
        path: broken.to_string_lossy().into_owned(),
        ext: "txt".into(),
        category: "text".into(),
        mtime_i64: 1_700_000_000,
        size: 3,
        indexed_at: Some(1_700_000_100),
        status: FileStatus::Failed(FailReason::Parse),
        fail_detail: Some("bad bytes".into()),
        failed_at: Some(1_700_000_200),
        no_text_layer: false,
    };

    let index_dir = dir.join("index");
    fs::create_dir_all(&index_dir).unwrap();
    let index = tantivy::Index::create_in_dir(&index_dir, build_schema()).unwrap();
    register_tokenizers(&index);
    let mut writer = index.writer(50_000_000).unwrap();
    writer
        .add_document(rstxt_core::indexer::build_document(&note_record, note_text))
        .unwrap();
    writer
        .add_document(rstxt_core::indexer::build_document(&code_record, code_text))
        .unwrap();
    writer.commit().unwrap();
    drop(writer);
    drop(index);

    {
        let registry = Registry::open(&dir.join("meta.db")).unwrap();
        registry.upsert(&note_record).unwrap();
        registry.upsert(&code_record).unwrap();
        registry.upsert(&failed).unwrap();
        registry
            .record_unsupported(&UnsupportedFile {
                ext: "dwg".into(),
                path: dir.join("plan.dwg").to_string_lossy().into_owned(),
                size: 12,
                mtime: 1_700_000_000,
                seen_at: 1_700_000_300,
            })
            .unwrap();
    }
    fs::write(dir.join("config.toml"), "roots = []\ninterval = 60\n").unwrap();

    Fixture {
        dir,
        note,
        code,
        broken,
    }
}

fn run_cli(home: &Path, args: &[&str]) -> (i32, String, String) {
    let output = Command::new(BIN)
        .env("RSTXT_HOME", home)
        .args(args)
        .output()
        .unwrap();
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8(output.stdout).unwrap(),
        String::from_utf8(output.stderr).unwrap(),
    )
}

fn json_of(stdout: &str) -> serde_json::Value {
    serde_json::from_str(stdout.trim()).unwrap_or_else(|e| {
        panic!("not a JSON document ({e}): {stdout}");
    })
}

/// Every regular file under `root`, with bytes and mtime — the read-only proof.
fn snapshot(root: &Path) -> BTreeMap<PathBuf, (Vec<u8>, u64)> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<PathBuf, (Vec<u8>, u64)>) {
        let mut entries: Vec<_> = fs::read_dir(dir).unwrap().map(|e| e.unwrap()).collect();
        entries.sort_by_key(|entry| entry.path());
        for entry in entries {
            let path = entry.path();
            if path.is_dir() {
                walk(root, &path, out);
            } else {
                let relative = path.strip_prefix(root).unwrap().to_path_buf();
                let mtime = entry
                    .metadata()
                    .unwrap()
                    .modified()
                    .unwrap()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_nanos() as u64;
                out.insert(relative, (fs::read(&path).unwrap(), mtime));
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

#[test]
fn cli_search_preview_stats_failures_are_json_and_read_only() {
    let fixture = seed("cli");
    let before = snapshot(&fixture.dir);

    // search — same result set as the UI, JSON out.
    let (code, stdout, stderr) = run_cli(&fixture.dir, &["search", "needle"]);
    assert_eq!(code, 0, "stderr: {stderr}");
    let value = json_of(&stdout);
    assert_eq!(value["query"], "needle");
    assert_eq!(value["mode"], "precise");
    assert_eq!(value["total"], 2);
    assert_eq!(value["filtered_total"], 2);
    assert_eq!(value["truncated"], false);
    let hits = value["hits"].as_array().unwrap();
    assert_eq!(hits.len(), 2);
    let groups: Vec<&str> = hits
        .iter()
        .map(|hit| hit["ext_group"].as_str().unwrap())
        .collect();
    assert!(groups.contains(&"document"));
    assert!(groups.contains(&"other"));
    assert!(hits.iter().all(|hit| hit["verified"] == true));

    // filters are applied client-side, after the full fetch.
    let (code, stdout, _) = run_cli(&fixture.dir, &["search", "needle", "--ext", "md"]);
    assert_eq!(code, 0);
    let value = json_of(&stdout);
    assert_eq!(value["total"], 2);
    assert_eq!(value["filtered_total"], 1);
    assert_eq!(value["hits"][0]["name"], "notes.md");

    // sort + paging.
    let (code, stdout, _) = run_cli(
        &fixture.dir,
        &["search", "needle", "--sort", "name", "--asc", "--limit", "1", "--offset", "1"],
    );
    assert_eq!(code, 0);
    let value = json_of(&stdout);
    assert_eq!(value["hits"].as_array().unwrap().len(), 1);
    assert_eq!(value["hits"][0]["name"], "notes.md");
    assert_eq!(value["offset"], 1);
    assert_eq!(value["limit"], 1);

    // empty query → stable machine code, non-zero exit.
    let (code, stdout, stderr) = run_cli(&fixture.dir, &["search", ""]);
    assert_eq!(code, 1);
    assert!(stdout.is_empty());
    let error = json_of(&stderr);
    assert_eq!(error["error"]["code"], "empty_query");

    // usage errors exit 2 with the usage block.
    let (code, _, stderr) = run_cli(&fixture.dir, &["search", "needle", "--mode", "bogus"]);
    assert_eq!(code, 2);
    assert!(stderr.contains("USAGE:"));

    // preview — disk chunks for text/code.
    let (code, stdout, stderr) = run_cli(
        &fixture.dir,
        &["preview", fixture.note.to_str().unwrap()],
    );
    assert_eq!(code, 0, "stderr: {stderr}");
    let value = json_of(&stdout);
    assert_eq!(value["source"], "disk");
    assert_eq!(value["eof"], true);
    assert!(value["text"].as_str().unwrap().contains("needle"));

    let (code, stdout, _) = run_cli(
        &fixture.dir,
        &[
            "preview",
            fixture.note.to_str().unwrap(),
            "--offset",
            "6",
        ],
    );
    assert_eq!(code, 0);
    assert_eq!(json_of(&stdout)["text"], "needle 报告 beta");

    let (code, stdout, _) = run_cli(
        &fixture.dir,
        &["preview", fixture.code.to_str().unwrap()],
    );
    assert_eq!(code, 0);
    assert!(json_of(&stdout)["text"]
        .as_str()
        .unwrap()
        .contains("fn main"));

    // stats — registry totals + grouped breakdowns.
    let (code, stdout, _) = run_cli(&fixture.dir, &["stats"]);
    assert_eq!(code, 0);
    let value = json_of(&stdout);
    assert_eq!(value["files_total"], 3);
    assert_eq!(value["files_indexed"], 2);
    assert_eq!(value["files_failed"], 1);
    assert_eq!(value["unsupported_total"], 1);
    assert_eq!(value["schema_version"], 4);
    assert_eq!(value["failed_by_reason"][0]["key"], "parse");

    // failures — the five 未索引 groups (票 #129/#147), plus a group drilldown.
    let (code, stdout, stderr) = run_cli(&fixture.dir, &["failures"]);
    assert_eq!(code, 0, "stderr: {stderr}");
    let value = json_of(&stdout);
    let groups = value["groups"].as_array().unwrap();
    assert_eq!(
        groups
            .iter()
            .map(|g| g["key"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec!["parse", "encrypted", "archive", "image", "other"],
        "display order is the UI's"
    );
    let counts: Vec<u64> = groups
        .iter()
        .map(|g| g["count"].as_u64().unwrap())
        .collect();
    assert_eq!(counts, vec![1, 0, 0, 0, 1], "one failed file, one dwg file");
    assert_eq!(value["total"], 2, "both ledgers, no double counting");
    assert!(value["files"].is_null());

    // drilldown: the failure ledger group carries reason/detail/failed_at
    let (code, stdout, _) = run_cli(&fixture.dir, &["failures", "--group", "parse"]);
    assert_eq!(code, 0);
    let value = json_of(&stdout);
    assert_eq!(value["files"]["group"], "parse");
    assert_eq!(value["files"]["total"], 1);
    let row = &value["files"]["rows"][0];
    assert_eq!(row["name"], "broken.txt");
    assert_eq!(row["path"], fixture.broken.to_string_lossy().as_ref());
    assert_eq!(row["group"], "parse");
    assert_eq!(row["reason"], "parse");
    assert_eq!(row["failed_at"], 1_700_000_200u64);
    assert!(row["seen_at"].is_null());

    // drilldown: the coverage ledger group carries seen_at, no failure fields
    let (code, stdout, _) = run_cli(&fixture.dir, &["failures", "--group", "other"]);
    assert_eq!(code, 0);
    let value = json_of(&stdout);
    assert_eq!(value["files"]["group"], "other");
    assert_eq!(value["files"]["total"], 1);
    let row = &value["files"]["rows"][0];
    assert_eq!(row["name"], "plan.dwg");
    assert_eq!(row["seen_at"], 1_700_000_300u64);
    assert!(row["reason"].is_null());

    // an unknown group is a usage error, not an empty window
    let (code, stdout, stderr) = run_cli(&fixture.dir, &["failures", "--group", "nope"]);
    assert_eq!(code, 2);
    assert!(stdout.is_empty());
    assert!(stderr.contains("unknown group 'nope'"));

    // unknown subcommand → non-zero + usage on stderr, no stdout.
    let (code, stdout, stderr) = run_cli(&fixture.dir, &["scan"]);
    assert_eq!(code, 2);
    assert!(stdout.is_empty());
    assert!(stderr.contains("unknown command 'scan'"));

    // @title the read-only contract
    assert_eq!(snapshot(&fixture.dir), before, "data dir changed");

    remove_dir_all_retry(&fixture.dir);
}

#[test]
fn mcp_stdio_answers_initialize_list_call_and_errors() {
    let fixture = seed("mcp");
    let before = snapshot(&fixture.dir);

    let mut child = Command::new(BIN)
        .env("RSTXT_HOME", &fixture.dir)
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let stdin = child.stdin.as_mut().unwrap();
        let lines = [
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"e2e","version":"1"}}}"#,
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"search","arguments":{"query":"needle","limit":1}}}"#,
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"scan","arguments":{}}}"#,
            r#"{"jsonrpc":"2.0","id":5,"method":"no/such/method"}"#,
        ];
        for line in lines {
            writeln!(stdin, "{line}").unwrap();
        }
    }
    drop(child.stdin.take());

    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).is_empty(),
        "server must not log to stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let replies: Vec<serde_json::Value> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(replies.len(), 5, "notification must be silent");

    assert_eq!(replies[0]["id"], 1);
    assert_eq!(replies[0]["result"]["protocolVersion"], "2024-11-05");
    assert_eq!(replies[0]["result"]["serverInfo"]["name"], "rstxt-agent");

    let tools = replies[1]["result"]["tools"].as_array().unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names, vec!["search", "preview", "stats", "failures"]);
    assert!(!names.contains(&"scan"));

    assert_eq!(replies[2]["id"], 3);
    let content = replies[2]["result"]["content"].as_array().unwrap();
    assert_eq!(content[0]["type"], "text");
    let payload: serde_json::Value =
        serde_json::from_str(content[0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(payload["total"], 2);
    assert_eq!(payload["hits"].as_array().unwrap().len(), 1);

    assert_eq!(replies[3]["error"]["code"], -32602);
    assert!(replies[3]["error"]["message"]
        .as_str()
        .unwrap()
        .contains("unknown tool"));
    assert_eq!(replies[4]["error"]["code"], -32601);

    assert_eq!(snapshot(&fixture.dir), before, "data dir changed");
    remove_dir_all_retry(&fixture.dir);
}

#[test]
fn missing_data_dir_is_refused_without_creating_anything() {
    let home = unique_dir("empty");
    let marker = home.join("sentinel");
    fs::write(&marker, b"keep").unwrap();
    let before = snapshot(&home);

    let (code, stdout, stderr) = run_cli(&home, &["stats"]);
    assert_eq!(code, 1);
    assert!(stdout.is_empty());
    let error = json_of(&stderr);
    assert_eq!(error["error"]["code"], "data_unavailable");
    assert!(error["error"]["message"]
        .as_str()
        .unwrap()
        .contains("registry not found"));

    let (code, _, stderr) = run_cli(&home, &["search", "x"]);
    assert_eq!(code, 1);
    assert!(json_of(&stderr)["error"]["message"]
        .as_str()
        .unwrap()
        .contains("index not found"));

    assert_eq!(snapshot(&home), before, "read-only ops created files");
    remove_dir_all_retry(&home);
}

#[test]
fn opener_command_targets_the_platform_opener() {
    let (program, args) = rstxt_agent::ops::opener_command("/tmp/a.txt", false);
    #[cfg(target_os = "macos")]
    {
        assert_eq!(program, "open");
        assert_eq!(args, vec!["/tmp/a.txt"]);
        let (program, args) = rstxt_agent::ops::opener_command("/tmp/a.txt", true);
        assert_eq!(program, "open");
        assert_eq!(args, vec!["-R", "/tmp/a.txt"]);
    }
    #[cfg(target_os = "windows")]
    {
        assert_eq!(program, "explorer");
        assert_eq!(args, vec!["/tmp/a.txt"]);
        assert_eq!(
            rstxt_agent::ops::opener_command("/tmp/a.txt", true).1,
            vec!["/select,/tmp/a.txt"]
        );
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        assert_eq!(program, "xdg-open");
        assert_eq!(args, vec!["/tmp/a.txt"]);
    }
}

#[test]
fn reveal_refuses_a_path_that_does_not_exist() {
    let home = unique_dir("no-open");
    let (code, stdout, stderr) = run_cli(&home, &["reveal", "/definitely/not/here.txt"]);
    assert_eq!(code, 1);
    assert!(stdout.is_empty());
    assert_eq!(json_of(&stderr)["error"]["code"], "path_not_found");
    assert_eq!(snapshot(&home).len(), 0);
    remove_dir_all_retry(&home);
}
