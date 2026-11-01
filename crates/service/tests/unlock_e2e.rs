//! #130 integration: the unlock path end to end.
//!
//! A real password-protected .xls (built in-test with the parsers' sample
//! builders — the #129 fixtures only prove detection) rides the full journey:
//! scan → `Failed(encrypted)` in meta.db; wrong password → dedicated error and
//! the recorded state untouched; correct password → indexed, searchable, and
//! the next scan skips it on the unchanged signature (the password is not
//! needed again).

use std::fs;
use std::io::Read;
use std::path::PathBuf;

use rstxt_core::indexer::Indexer;
use rstxt_core::registry::{FileStatus, Registry};
use rstxt_core::schema::{build_schema, register_tokenizers};
use rstxt_core::search::{search_with_total, Mode, SearchOptions};
use rstxt_service::config::Config;
use rstxt_service::scanner::{ReextractError, Scanner, UpdateOutcome};
use tantivy::Index;

struct World {
    root: PathBuf,
    scanner: Scanner,
    /// The same in-ram index the scanner's Indexer writes to (re-opening the
    /// directory would read an empty index the scanner never uses).
    index: Index,
}

fn world(tag: &str) -> World {
    let root = std::env::temp_dir().join(format!("rstxt-unlock-{}-{tag}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();

    let registry = Registry::open(&root.join("meta.db")).unwrap();
    let index = Index::create_in_ram(build_schema());
    register_tokenizers(&index);
    let indexer = Indexer::new(index.clone(), 1, 15_000_000).unwrap();
    // failure log OUTSIDE the scan root — a .log under the root would itself
    // be indexed and pollute the skip-count assertions
    let scanner = Scanner::new(
        registry,
        indexer,
        Config::default(),
        std::env::temp_dir().join(format!("rstxt-unlock-log-{tag}.log",)),
    );
    World {
        root,
        scanner,
        index,
    }
}

impl World {
    fn registry(&self) -> &Registry {
        self.scanner.registry()
    }

    fn status_of(&self, path: &str) -> FileStatus {
        self.registry()
            .get(path)
            .unwrap()
            .expect("row must exist")
            .status
    }

    fn hits(&self, query: &str) -> usize {
        let opts = SearchOptions {
            mode: Mode::Precise,
            limit: 100,
            offset: 0,
        };
        search_with_total(&self.index.reader().unwrap(), query, &opts)
            .unwrap()
            .1
    }
}

/// Build a real BIFF-encrypted .xls under the scan root, from the plain
/// fixture's Workbook stream.
fn write_encrypted_xls(world: &World, tag: &str, password: &str) -> PathBuf {
    use rstxt_parsers::sample_builders;

    let plain = fs::read(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../fixtures/corpus/office/xls/cjk_small.xls"),
    )
    .unwrap();
    let mut comp = cfb::CompoundFile::open(std::io::Cursor::new(&plain[..])).unwrap();
    let mut stream = Vec::new();
    comp.open_stream("Workbook").unwrap().read_to_end(&mut stream).unwrap();

    let salt: [u8; 16] = core::array::from_fn(|i| (i as u8).wrapping_mul(29).wrapping_add(5));
    let (encrypted, _fp, _adjusted) =
        sample_builders::build_encrypted_xls(&stream, password, &salt, None);
    let dst = world.root.join(format!("加密-{tag}.xls"));
    fs::write(&dst, &encrypted).unwrap();
    dst
}

#[test]
fn wrong_password_keeps_the_encrypted_state_then_the_right_one_indexes() {
    let mut world = world("wrong-then-right");
    let file = write_encrypted_xls(&world, "a", "pw123");

    // 1) the scan records the file as encrypted
    let roots = vec![world.root.clone()];
    world.scanner.scan(&roots, |_| {}).unwrap();
    let path_str = file.to_string_lossy().into_owned();
    assert!(matches!(world.status_of(&path_str), FileStatus::Failed(reason) if reason.as_str() == "encrypted"));
    assert_eq!(world.hits("行首锚点"), 0, "nothing indexed yet");

    // 2) wrong password: dedicated error, state untouched
    let outcome = world
        .scanner
        .reextract_with_password(&file, Some("bad pw"))
        .unwrap_err();
    assert!(
        matches!(outcome, ReextractError::WrongPassword),
        "got {outcome:?}"
    );
    assert!(
        matches!(world.status_of(&path_str), FileStatus::Failed(reason) if reason.as_str() == "encrypted"),
        "the 加密 state must survive a wrong password"
    );

    // 3) correct password: indexed and searchable
    let outcome = world
        .scanner
        .reextract_with_password(&file, Some("pw123"))
        .unwrap();
    assert_eq!(outcome, UpdateOutcome::Indexed);
    assert_eq!(world.status_of(&path_str), FileStatus::Indexed);
    assert!(world.hits("行首锚点") > 0, "unlocked content is searchable");

    // 4) the next scan skips it on the unchanged signature — no password needed
    let progress = {
        let roots = vec![world.root.clone()];
        world.scanner.scan(&roots, |_| {}).unwrap()
    };
    assert_eq!(progress.files_skipped, 1, "signature unchanged → skipped");
    assert_eq!(progress.files_indexed, 0);
    assert_eq!(world.status_of(&path_str), FileStatus::Indexed);

    let _ = fs::remove_dir_all(&world.root);
}

#[test]
fn unlocking_a_not_encrypted_file_is_just_a_forced_reextract() {
    let mut world = world("plain-force");
    let file = world.root.join("plain.txt");
    fs::write(&file, "普通文本内容 锚点词\n").unwrap();

    let roots = vec![world.root.clone()];
    world.scanner.scan(&roots, |_| {}).unwrap();

    // a password on a plain file is ignored: the extractors only consult it
    // for encrypted containers
    let outcome = world.scanner.reextract_with_password(&file, Some("pw123"));
    assert_eq!(outcome.unwrap(), UpdateOutcome::Indexed);
    assert_eq!(world.status_of(&file.to_string_lossy()), FileStatus::Indexed);

    let _ = fs::remove_dir_all(&world.root);
}
