//! #99 — the runtime watching switch, as an integration test over real temp
//! directories. What the hand test does: flip the settings switch, change a
//! file, watch whether the index updates. What this pins down: a service
//! started with `watch_enabled = false` ignores events until `set_watching(true)`
//! (then recovers within the debounce window), a running watcher stops for
//! good on `set_watching(false)` (the 500ms debounce queue dies with the
//! thread — no queued event lands afterwards), and the status reports which of
//! the two states the service is in.

use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use rstxt_core::search::{search, SearchOptions};
use rstxt_service::config::Config;
use rstxt_service::service::{Service, ServiceStatus};
use tantivy::Index;

/// Shared by every fixture file so one query returns exactly the indexed set.
const WORD: &str = "watchtoggleprobe";

/// One full debounce period (500ms) plus scheduling slack.
const PAST_DEBOUNCE: Duration = Duration::from_millis(1500);

struct World {
    root: PathBuf,
    data: PathBuf,
}

fn world(tag: &str) -> World {
    let base = std::env::temp_dir().join(format!(
        "rstxt-watch-toggle-{}-{tag}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&base);
    let root = base.join("root");
    let data = base.join("data");
    fs::create_dir_all(&root).unwrap();
    World { root, data }
}

/// What an end user would see: file names of everything matching [`WORD`].
/// Opens its own index handle, so it also works while a service is running.
fn hit_names(w: &World) -> BTreeSet<String> {
    let index = Index::open_in_dir(w.data.join("index")).expect("open index dir");
    rstxt_core::schema::register_tokenizers(&index); // per-handle registry
    let reader = index.reader().unwrap();
    reader.reload().unwrap();
    let hits = search(&reader, WORD, &SearchOptions::default())
        .unwrap()
        .into_iter()
        .map(|h| h.name)
        .collect();
    drop(reader);
    hits
}

/// Poll until `name` is present/absent in the index (like a user hitting
/// search again until the result settles).
fn wait_for_hit(w: &World, name: &str, present: bool, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if hit_names(w).contains(name) == present {
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

fn start_service(w: &World, watch_enabled: bool) -> Service {
    let cfg = Config {
        include_roots: vec![w.root.clone()],
        watch_enabled,
        ..Default::default()
    };
    let service =
        Service::start_in(cfg, vec![w.root.clone()], &w.data, |_| {}).expect("service start");
    assert!(
        service.wait_idle(Duration::from_secs(20)),
        "initial scan finishes"
    );
    service
}

#[test]
fn watch_disabled_at_start_ignores_changes_until_turned_on() {
    let w = world("off-on");
    let mut service = start_service(&w, false);

    assert_eq!(
        service.status(),
        ServiceStatus::WatchingOff,
        "configured off must be visible in the status, not reported as 监控中"
    );

    fs::write(w.root.join("while-off.txt"), format!("{WORD} off window")).unwrap();
    std::thread::sleep(PAST_DEBOUNCE);
    assert!(
        !hit_names(&w).contains("while-off.txt"),
        "with the watcher off a change must not slip into the index"
    );

    service.set_watching(true).expect("turn watching on");
    assert_eq!(
        service.status(),
        ServiceStatus::Watching,
        "the flip shows in the status at once"
    );

    fs::write(w.root.join("after-on.txt"), format!("{WORD} live again")).unwrap();
    assert!(
        wait_for_hit(&w, "after-on.txt", true, Duration::from_secs(10)),
        "turning the switch on must restore event-driven indexing"
    );

    // no retroactive catch-up: the off window is closed by scans, not by the
    // (re)started watcher replaying old events
    assert!(
        !hit_names(&w).contains("while-off.txt"),
        "the watcher must not deliver events from the off window"
    );

    drop(service);
}

#[test]
fn watch_enabled_at_start_indexes_immediately_and_stops_when_off() {
    let w = world("on-off");
    let mut service = start_service(&w, true);

    assert_eq!(
        service.status(),
        ServiceStatus::Watching,
        "roots + watcher on is the default shape"
    );

    fs::write(w.root.join("live.txt"), format!("{WORD} live")).unwrap();
    assert!(
        wait_for_hit(&w, "live.txt", true, Duration::from_secs(10)),
        "an enabled watcher must index changes within the debounce window"
    );

    service.set_watching(false).expect("turn watching off");
    assert_eq!(
        service.status(),
        ServiceStatus::WatchingOff,
        "the flip shows in the status at once"
    );

    // `set_watching(false)` already joined the watcher thread; write only
    // after it is gone, so anything landing would be a zombie event
    fs::write(w.root.join("while-off.txt"), format!("{WORD} off window")).unwrap();
    std::thread::sleep(PAST_DEBOUNCE);
    assert!(
        !hit_names(&w).contains("while-off.txt"),
        "no queued event may land after the watcher was stopped"
    );
    assert!(
        hit_names(&w).contains("live.txt"),
        "switching watching off must not touch what is already indexed"
    );

    drop(service);
}
