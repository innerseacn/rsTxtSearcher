//! Repro: empty-roots scan must finish quickly (T21 UI showed Scanning stuck).

use std::fs;
use std::time::Duration;

#[test]
fn empty_roots_scan_finishes_quickly() {
    let base = std::env::temp_dir().join(format!("rstxt-empty-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&base).unwrap();

    let cfg = rstxt_service::config::Config::default(); // include_roots = []
    let svc = rstxt_service::service::Service::start_in(cfg, vec![], &base, |_: &rstxt_service::scanner::ScanProgress| {})
        .expect("start");
    let ok = svc.wait_idle(Duration::from_secs(3));
    assert!(ok, "empty-roots scan should finish within 3s");
    drop(svc);
    let _ = fs::remove_dir_all(&base);
}
