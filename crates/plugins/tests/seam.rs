use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use rstxt_core::registry::FailReason;
use rstxt_parsers::{ExtractError, PathClaim};
use rstxt_plugins::manifest::PluginManifest;
use rstxt_plugins::{discover, PluginClaim, PluginConfig, PluginHost};

#[path = "support/mock_plugin.rs"]
#[allow(dead_code)]
mod mock;

const MANIFEST: &str = r#"id = "fake"
version = "1"
protocol_version = 1
executable = "fake.exe"
os = "windows"
arch = "x86_64"
requires_system_pdf_renderer = true
resources_dir = "res"

[claims]
extensions = ["png", "pdf", ".JPG"]
categories = ["archive"]
no_text_layer = true

[limits]
max_input_bytes = 123
max_output_chars = 456
timeout_ms = 789

[[options]]
key = "lang"
kind = "string"
default = "eng"

[[error_codes]]
code = "MODEL_MISSING"
fail_reason = "parse"
message = "model missing"
"#;

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rstxt-plugins-{}-{}", std::process::id(), tag));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

type SettingsEntry<'a> = (&'a str, bool, &'a [(&'a str, &'a str)]);

fn settings(entries: &[SettingsEntry<'_>]) -> BTreeMap<String, PluginConfig> {
    let mut map = BTreeMap::new();
    for (id, enabled, opts) in entries {
        let options = opts
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        map.insert(
            id.to_string(),
            PluginConfig {
                enabled: *enabled,
                options,
            },
        );
    }
    map
}

fn log_of(dir: &Path) -> PathBuf {
    dir.join("logs").join("plugins.log")
}

#[test]
fn discovery_skips_broken_manifests_and_claim_is_pure_path() {
    let dir = temp_dir("discover");
    fs::create_dir_all(dir.join("fake")).unwrap();
    fs::write(dir.join("fake/manifest.toml"), MANIFEST).unwrap();
    fs::create_dir_all(dir.join("broken")).unwrap();
    fs::write(dir.join("broken/manifest.toml"), "this is not toml = =").unwrap();
    let log = log_of(&dir);
    let found = discover(&dir, &log);
    assert_eq!(found.len(), 1, "only the valid manifest is discovered");
    let manifest: PluginManifest = found[0].manifest.clone();
    assert_eq!(manifest.id, "fake");
    assert_eq!(manifest.executable, "fake.exe");
    assert_eq!(manifest.os.as_deref(), Some("windows"));
    assert_eq!(manifest.arch.as_deref(), Some("x86_64"));
    assert!(manifest.requires_system_pdf_renderer);
    assert_eq!(manifest.resources_dir.as_deref(), Some("res"));
    assert_eq!(manifest.limits.max_input_bytes, 123);
    assert_eq!(manifest.limits.max_output_chars, 456);
    assert_eq!(manifest.limits.timeout_ms, 789);
    assert_eq!(manifest.options.len(), 1);
    assert_eq!(manifest.options[0].key, "lang");
    assert_eq!(manifest.error_codes[0].code, "MODEL_MISSING");
    assert!(fs::read_to_string(&log).unwrap().contains("skip plugin"));
    assert_eq!(found[0].dir, dir.join("fake"));

    let claim = PluginClaim::new(&manifest);
    assert!(claim.claims(Path::new("/a/X.PNG")));
    assert!(!claim.claims(Path::new("/a/x.txt")));
    assert!(claim.no_text_layer());
    // Category claim works on the untouched nine-value category table: a
    // `.zip` path is Category::Archive, `.rstxtimg` is Category::Other.
    assert!(claim.claims(Path::new("/a/bundle.zip")));
    // A claim is a path predicate, never an Extractor: pdf and png are both
    // admitted without entering the built-in format table.
    assert!(claim.handles(Path::new("/a/scan.pdf")));
    assert!(claim.handles(Path::new("/a/shot.jpg")));
    assert!(!claim.handles(Path::new("/a/note.txt")));
}

#[test]
fn empty_host_is_inert() {
    let log = log_of(&temp_dir("inert"));
    let host = PluginHost::new(Vec::new(), &Default::default(), log.clone());
    assert!(!host.has_plugins());
    assert!(!host.claims(Path::new("/a/x.png")));
    assert!(!host.declares(Path::new("/a/x.png")));
    assert!(host.path_claims().is_empty());
    assert!(host.derive(Path::new("/a/x.png")).unwrap().is_empty());
    host.begin_batch();
    host.end_batch();
    assert!(!log.exists(), "no plugins means no diagnostics file");
}

#[test]
fn discovered_plugins_stay_disabled_until_enabled_in_config() {
    let root = temp_dir("disabled");
    let plugins_root = root.join("plugins");
    let a = mock::install_mock_plugin(&plugins_root, "aaa", "ok");
    mock::install_mock_plugin(&plugins_root, "bbb", "ok");
    let log = log_of(&root);
    let discovered = discover(&plugins_root, &log);
    assert_eq!(discovered.len(), 2);

    // Missing entry and explicit enabled=false are both disabled.
    let host = PluginHost::new(
        discovered,
        &settings(&[("bbb", false, &[])]),
        log.clone(),
    );
    assert!(!host.has_plugins());
    assert!(!host.claims(Path::new("/a/x.rstxtimg")));
    assert!(host.path_claims().is_empty());
    assert!(host.derive(Path::new("/a/x.rstxtimg")).unwrap().is_empty());
    assert!(mock::read_lines(&a, "starts.log").is_empty());
    assert!(!log.exists());
}

#[test]
fn enabled_plugin_starts_lazily_reuses_process_in_batch_and_stops_at_end() {
    let root = temp_dir("lifecycle");
    let plugins_root = root.join("plugins");
    let dir = mock::install_mock_plugin(&plugins_root, "ocr", "ok");
    mock::set_reply(&dir, "识别文本");
    let log = log_of(&root);
    let discovered = discover(&plugins_root, &log);
    let cfg = settings(&[("ocr", true, &[("lang", "chi_sim")])]);
    let host = PluginHost::new(discovered, &cfg, log.clone());

    // Path admission is pure and never starts the process (query path is
    // never on this host; starts.log proves nothing spawned yet).
    assert!(host.claims(Path::new("/a/shot.rstxtimg")));
    assert!(host.declares(Path::new("/a/shot.rstxtimg")));
    assert!(mock::read_lines(&dir, "starts.log").is_empty());
    assert!(!log.exists());

    host.begin_batch();
    let s1 = host.derive(Path::new("/a/one.rstxtimg")).unwrap();
    let s2 = host.derive(Path::new("/a/two.rstxtimg")).unwrap();
    assert_eq!(mock::read_lines(&dir, "starts.log").len(), 1, "batch reuse");
    assert_eq!(s1.len(), 1);
    assert_eq!(s1[0].text, "识别文本");
    assert_eq!(s1[0].label, "ocr", "label is the plugin id, not response label");
    assert_eq!(s2[0].text, "识别文本");
    let requests = mock::read_lines(&dir, "requests.log");
    assert_eq!(requests.len(), 2);
    let req: serde_json::Value = serde_json::from_str(&requests[0]).unwrap();
    assert_eq!(req["path"], "/a/one.rstxtimg");
    assert_eq!(req["options"]["lang"], "chi_sim", "options pass through verbatim");
    let text = fs::read_to_string(&log).unwrap();
    assert!(text.contains("plugin ocr started"), "{text}");
    assert!(text.contains("timeout_ms=50"), "handshake self-report logged: {text}");

    // Batch end stops the process; the next batch starts a fresh one.
    host.end_batch();
    host.begin_batch();
    let _ = host.derive(Path::new("/a/one.rstxtimg")).unwrap();
    assert_eq!(mock::read_lines(&dir, "starts.log").len(), 2, "end_batch stopped it");
    host.end_batch();

    // Outside a batch (watcher event) each call is one-shot.
    let _ = host.derive(Path::new("/a/three.rstxtimg")).unwrap();
    let _ = host.derive(Path::new("/a/four.rstxtimg")).unwrap();
    assert_eq!(mock::read_lines(&dir, "starts.log").len(), 4);
}

#[test]
fn handshake_protocol_mismatch_faults_plugin_and_logs_diagnostics() {
    let root = temp_dir("mismatch");
    let plugins_root = root.join("plugins");
    let dir = mock::install_mock_plugin(&plugins_root, "ocr", "bad_version");
    let log = log_of(&root);
    let discovered = discover(&plugins_root, &log);
    let host = PluginHost::new(discovered, &settings(&[("ocr", true, &[])]), log.clone());

    assert!(host.claims(Path::new("/a/shot.rstxtimg")));
    let out = host.derive(Path::new("/a/shot.rstxtimg")).unwrap();
    assert!(out.is_empty(), "mismatched plugin contributes no segments");
    assert!(!host.claims(Path::new("/a/shot.rstxtimg")), "plugin is disabled");
    assert!(host.declares(Path::new("/a/shot.rstxtimg")), "claim fact stays for admission");
    let text = fs::read_to_string(&log).unwrap();
    assert!(text.contains("faulted"), "{text}");
    assert!(text.contains("protocol mismatch"), "{text}");
    assert!(mock::read_lines(&dir, "starts.log").len() == 1);
    assert!(mock::read_lines(&dir, "requests.log").is_empty());
    // Faulted for the rest of the service lifetime: no further spawns.
    let out = host.derive(Path::new("/a/other.rstxtimg")).unwrap();
    assert!(out.is_empty());
    assert_eq!(mock::read_lines(&dir, "starts.log").len(), 1);
}

#[test]
fn missing_protocol_version_and_spawn_failure_fault_with_diagnostics() {
    let root = temp_dir("startfail");
    let plugins_root = root.join("plugins");
    let nover = mock::install_mock_plugin(&plugins_root, "aaa", "no_version");
    mock::install_missing_executable_plugin(&plugins_root, "bbb");
    let log = log_of(&root);
    let discovered = discover(&plugins_root, &log);
    let host = PluginHost::new(
        discovered,
        &settings(&[("aaa", true, &[]), ("bbb", true, &[])]),
        log.clone(),
    );
    let out = host.derive(Path::new("/a/shot.rstxtimg")).unwrap();
    assert!(out.is_empty());
    assert!(!host.claims(Path::new("/a/shot.rstxtimg")));
    assert!(host.declares(Path::new("/a/shot.rstxtimg")));
    let text = fs::read_to_string(&log).unwrap();
    assert!(text.contains("plugin aaa faulted"), "{text}");
    assert!(text.contains("protocol mismatch"), "{text}");
    assert!(text.contains("plugin bbb faulted"), "{text}");
    assert!(text.contains("spawn"), "{text}");
    assert_eq!(mock::read_lines(&nover, "starts.log").len(), 1);
}

#[test]
fn process_exit_restarts_once_then_reuses_the_fresh_process() {
    let root = temp_dir("crash-once");
    let plugins_root = root.join("plugins");
    let dir = mock::install_mock_plugin(&plugins_root, "ocr", "crash_once");
    mock::set_reply(&dir, "recovered");
    let log = log_of(&root);
    let discovered = discover(&plugins_root, &log);
    let host = PluginHost::new(discovered, &settings(&[("ocr", true, &[])]), log.clone());

    host.begin_batch();
    let out = host.derive(Path::new("/a/shot.rstxtimg")).unwrap();
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].text, "recovered");
    assert_eq!(mock::read_lines(&dir, "starts.log").len(), 2, "one restart");
    assert_eq!(mock::read_lines(&dir, "requests.log").len(), 2, "same request retried");
    let log_text = fs::read_to_string(&log).unwrap();
    assert!(log_text.contains("restarted"), "{log_text}");

    // The restarted process serves subsequent files without another spawn.
    let out = host.derive(Path::new("/a/other.rstxtimg")).unwrap();
    assert_eq!(out[0].text, "recovered");
    assert_eq!(mock::read_lines(&dir, "starts.log").len(), 2);
    assert!(host.claims(Path::new("/a/shot.rstxtimg")));
    host.end_batch();
}

#[test]
fn process_exit_that_keeps_failing_restarts_at_most_once_and_faults() {
    let root = temp_dir("crash-always");
    let plugins_root = root.join("plugins");
    let dir = mock::install_mock_plugin(&plugins_root, "ocr", "crash_always");
    let log = log_of(&root);
    let discovered = discover(&plugins_root, &log);
    let host = PluginHost::new(discovered, &settings(&[("ocr", true, &[])]), log.clone());

    host.begin_batch();
    let out = host.derive(Path::new("/a/shot.rstxtimg")).unwrap();
    assert!(out.is_empty());
    assert_eq!(mock::read_lines(&dir, "starts.log").len(), 2, "initial + one restart");
    assert_eq!(mock::read_lines(&dir, "requests.log").len(), 2);
    assert!(!host.claims(Path::new("/a/shot.rstxtimg")));
    assert!(fs::read_to_string(&log).unwrap().contains("faulted"));
    host.end_batch();
}

#[test]
fn declared_error_codes_map_to_ledger_buckets_with_capped_detail() {
    let root = temp_dir("errors");
    let plugins_root = root.join("plugins");
    mock::install_mock_plugin(&plugins_root, "parseplug", "error");
    let large_dir = mock::install_mock_plugin(&plugins_root, "largeplug", "error_too_large");
    mock::install_mock_plugin(&plugins_root, "unknownplug", "error_unknown");
    let log = log_of(&root);
    let discovered = discover(&plugins_root, &log);
    let host = PluginHost::new(
        discovered,
        &settings(&[
            ("parseplug", true, &[]),
            ("largeplug", true, &[]),
            ("unknownplug", true, &[]),
        ]),
        log.clone(),
    );
    let path = Path::new("/a/shot.rstxtimg");

    // All three plugins claim the path; the error from the first (sorted by
    // id: largeplug) is returned. Test each in isolation below instead.
    let err = host.derive(path).unwrap_err();
    assert_eq!(err.fail_reason(), Some(FailReason::TooLarge));
    assert_eq!(
        err.fail_detail().as_deref(),
        Some("[largeplug] OVERSIZE: image too big")
    );
    // Outside a batch an engine error also stops the one-shot process: a
    // follow-up call must spawn anew.
    assert_eq!(mock::read_lines(&large_dir, "starts.log").len(), 1);
    let _ = host.derive(path).unwrap_err();
    assert_eq!(mock::read_lines(&large_dir, "starts.log").len(), 2);

    // Isolate parse and unknown-code fallback.
    let root2 = temp_dir("errors2");
    let p2 = root2.join("plugins");
    let d_parse = mock::install_mock_plugin(&p2, "p", "error");
    let d_unknown = mock::install_mock_plugin(&p2, "u", "error_unknown");
    let log2 = log_of(&root2);
    let host_parse = PluginHost::new(
        discover(&p2, &log2),
        &settings(&[("p", true, &[])]),
        log2.clone(),
    );
    let err = host_parse.derive(path).unwrap_err();
    assert_eq!(err.fail_reason(), Some(FailReason::Parse));
    assert_eq!(
        err.fail_detail().as_deref(),
        Some("[p] MODEL_MISSING: missing tessdata")
    );
    assert_eq!(mock::read_lines(&d_parse, "starts.log").len(), 1);

    let host_unknown = PluginHost::new(
        discover(&p2, &log2),
        &settings(&[("u", true, &[])]),
        log2.clone(),
    );
    let err = host_unknown.derive(path).unwrap_err();
    assert_eq!(err.fail_reason(), Some(FailReason::Parse), "unknown code falls back");
    assert_eq!(err.fail_detail().as_deref(), Some("[u] WHAT: unknown code"));
    assert_eq!(mock::read_lines(&d_unknown, "starts.log").len(), 1);

    // Detail cap is applied at fail_detail (DETAIL_CAP = 200 + ellipsis).
    let long = ExtractError::Plugin {
        reason: FailReason::Parse,
        detail: format!("[p] CODE: {}", "x".repeat(400)),
    };
    assert_eq!(long.fail_detail().unwrap().chars().count(), 201);
}

#[test]
fn multiple_plugins_stack_segments_in_discovered_order() {
    let root = temp_dir("multi");
    let plugins_root = root.join("plugins");
    let alpha = mock::install_mock_plugin(&plugins_root, "alpha", "ok");
    let beta = mock::install_mock_plugin(&plugins_root, "beta", "ok");
    mock::set_reply(&alpha, "from alpha");
    mock::set_reply(&beta, "from beta");
    let log = log_of(&root);
    let discovered = discover(&plugins_root, &log);
    assert_eq!(
        discovered.iter().map(|d| d.manifest.id.as_str()).collect::<Vec<_>>(),
        vec!["alpha", "beta"]
    );
    let host = PluginHost::new(
        discovered,
        &settings(&[("alpha", true, &[]), ("beta", true, &[])]),
        log,
    );
    host.begin_batch();
    let out = host.derive(Path::new("/a/shot.rstxtimg")).unwrap();
    assert_eq!(out.len(), 2);
    assert_eq!((out[0].text.as_str(), out[0].label.as_str()), ("from alpha", "alpha"));
    assert_eq!((out[1].text.as_str(), out[1].label.as_str()), ("from beta", "beta"));
    host.end_batch();
}

#[test]
fn read_only_agent_surface_is_zero_write_and_never_starts_plugins() {
    fn snapshot(root: &Path) -> Vec<(PathBuf, Vec<u8>)> {
        fn walk(dir: &Path, out: &mut Vec<(PathBuf, Vec<u8>)>) {
            let mut entries: Vec<_> = fs::read_dir(dir)
                .unwrap()
                .map(|e| e.unwrap().path())
                .collect();
            entries.sort();
            for path in entries {
                if path.is_dir() {
                    walk(&path, out);
                } else {
                    out.push((path.clone(), fs::read(&path).unwrap()));
                }
            }
        }
        let mut out = Vec::new();
        walk(root, &mut out);
        out
    }

    let root = temp_dir("agent-readonly");
    let plugins_root = root.join("plugins");
    let plugin = mock::install_mock_plugin(&plugins_root, "ocr", "ok");
    fs::write(
        root.join("config.toml"),
        "[plugins.ocr]\nenabled = true\nlang = \"chi_sim\"\n",
    )
    .unwrap();
    // Derived pair that exists before the agent reads; the agent must open it
    // read-only and never touch the plugin host.
    rstxt_core::registry::Registry::open(&root.join("meta.db")).unwrap();
    let _index = rstxt_core::schema::open_index_or_create(&root.join("index")).unwrap();
    drop(_index);
    // Production indexes were opened by a writer at least once, so the
    // Tantivy metadata lock file already exists; an existing index is what
    // the read-only agent is allowed to open.
    fs::write(root.join("index").join(".tantivy-meta.lock"), b"").unwrap();

    let before = snapshot(&root);
    let paths = rstxt_core::agent_api::DataPaths::at(&root);
    let reg = rstxt_core::agent_api::ReadOnlyRegistry::open(&paths.registry_path()).unwrap();
    let stats = reg.stats().unwrap();
    assert_eq!(stats.files_total, 0);
    let _reader = rstxt_core::agent_api::open_index_reader(&paths.index_dir()).unwrap();
    let after = snapshot(&root);
    let before_map: BTreeMap<_, _> = before.into_iter().collect();
    let after_map: BTreeMap<_, _> = after.into_iter().collect();
    let changed: Vec<_> = before_map
        .keys()
        .chain(after_map.keys())
        .filter(|k| before_map.get(*k) != after_map.get(*k))
        .collect();
    assert!(changed.is_empty(), "agent reads must not write any file: {changed:?}");
    assert!(mock::read_lines(&plugin, "starts.log").is_empty());
    assert!(mock::read_lines(&plugin, "requests.log").is_empty());
    assert!(!root.join("logs").join("plugins.log").exists());
}
