use std::path::Path;

use rstxt_plugins::manifest::PluginManifest;
use rstxt_plugins::PluginClaim;

fn bundled_dir() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("plugins")
        .join("ocr-rapidocr")
}

#[test]
fn bundled_ocr_rapidocr_manifest_and_components_match_contract() {
    let dir = bundled_dir();
    let manifest: PluginManifest =
        rstxt_plugins::manifest::load(&dir).expect("bundled OCR manifest");
    assert_eq!(manifest.id, "ocr-rapidocr");
    assert_eq!(manifest.protocol_version, 1);
    assert_eq!(manifest.executable, "ocr-rapidocr.py");
    assert_eq!(manifest.os.as_deref(), Some("windows"));
    assert_eq!(manifest.arch.as_deref(), Some("x86_64"));
    assert!(!manifest.requires_system_pdf_renderer);
    assert_eq!(manifest.claims.categories, vec!["pdf"]);
    assert!(manifest.claims.no_text_layer);
    for ext in ["jpg", "jpeg", "png", "tif", "tiff", "bmp", "webp"] {
        assert!(manifest.claims.extensions.iter().any(|e| e == ext), "{ext}");
    }
    assert_eq!(manifest.limits.max_input_bytes, 10 * 1024 * 1024);
    assert_eq!(manifest.limits.max_output_chars, 20_000_000);
    assert_eq!(manifest.limits.timeout_ms, 5_000);
    assert_eq!(manifest.options.len(), 1);
    assert_eq!(manifest.options[0].key, "preprocess");
    assert_eq!(manifest.options[0].default.as_deref(), Some("gray_norm"));
    assert_eq!(manifest.resources_dir.as_deref(), Some("resources"));
    assert!(manifest
        .error_codes
        .iter()
        .any(|d| d.code == "MODEL_MISSING" && d.fail_reason == "parse"));
    assert!(manifest
        .error_codes
        .iter()
        .any(|d| d.code == "TIMED_OUT" && d.fail_reason == "timeout"));

    let claim = PluginClaim::new(&manifest);
    assert!(claim.claims(Path::new("/a/shot.png")));
    assert!(claim.claims(Path::new("/a/scan.pdf")));
    assert!(claim.claims(Path::new("/a/photo.JPG")));
    assert!(!claim.claims(Path::new("/a/notes.txt")));
    assert!(claim.no_text_layer());
}

#[test]
fn bundled_component_manifest_pins_licenses_and_hashes() {
    let dir = bundled_dir();
    let raw = std::fs::read_to_string(dir.join("components.json")).unwrap();
    let doc: serde_json::Value = serde_json::from_str(&raw).unwrap();
    let comps = doc["components"].as_array().unwrap();
    assert!(comps.len() >= 20);
    assert_eq!(comps[0]["kind"], "python_embed");
    for comp in comps {
        for key in ["name", "version", "filename", "url", "sha256", "license"] {
            assert!(!comp[key].as_str().unwrap_or("").is_empty(), "{comp}");
        }
        assert_eq!(comp["sha256"].as_str().unwrap().len(), 64);
        assert!(comp["url"].as_str().unwrap().starts_with("https://"));
    }
    // Every rapidocr model is inside the rapidocr wheel; LICENSES covers it.
    let licenses = dir.join("LICENSES");
    assert!(licenses.join("COMPONENTS.md").is_file());
    assert!(licenses.join("MODEL_LICENSES.md").is_file());
    let comp_txt = std::fs::read_to_string(licenses.join("COMPONENTS.md")).unwrap();
    for comp in comps {
        let filename = comp["filename"].as_str().unwrap();
        assert!(comp_txt.contains(filename), "{filename}");
    }
}
