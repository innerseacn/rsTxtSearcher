use std::fs;
use std::path::{Path, PathBuf};

use rstxt_parsers::PathClaim;
use rstxt_plugins::manifest::PluginManifest;
use rstxt_plugins::{discover, PluginClaim, PluginHost};

const MANIFEST: &str = r#"id = "fake"
version = "1"
protocol_version = 1
executable = "fake.exe"

[claims]
extensions = ["png", "pdf", ".JPG"]
no_text_layer = true
"#;

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rstxt-plugins-{}-{}", std::process::id(), tag));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn discovery_skips_broken_manifests_and_claim_is_pure_path() {
    let dir = temp_dir("discover");
    fs::create_dir_all(dir.join("fake")).unwrap();
    fs::write(dir.join("fake/manifest.toml"), MANIFEST).unwrap();
    fs::create_dir_all(dir.join("broken")).unwrap();
    fs::write(dir.join("broken/manifest.toml"), "this is not toml = =").unwrap();
    let found = discover(&dir, &dir.join("logs").join("plugins.log"));
    assert_eq!(found.len(), 1, "only the valid manifest is discovered");
    let manifest: PluginManifest = found[0].manifest.clone();
    assert_eq!(manifest.id, "fake");
    let claim = PluginClaim::new(&manifest);
    assert!(claim.claims(Path::new("/a/X.PNG")));
    assert!(!claim.claims(Path::new("/a/x.txt")));
    assert!(claim.no_text_layer());
    // A claim is a path predicate, never an Extractor: pdf and png are both
    // admitted without entering the built-in format table.
    assert!(claim.handles(Path::new("/a/scan.pdf")));
    assert!(claim.handles(Path::new("/a/shot.jpg")));
    assert!(!claim.handles(Path::new("/a/note.txt")));
}

#[test]
fn empty_host_is_inert() {
    let log = temp_dir("inert").join("plugins.log");
    let host = PluginHost::new(Vec::new(), &Default::default(), log);
    assert!(!host.has_plugins());
    assert!(!host.claims(Path::new("/a/x.png")));
    assert!(host.derive(Path::new("/a/x.png")).unwrap().is_empty());
    host.begin_batch();
    host.end_batch();
}
