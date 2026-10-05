//! 票 #61：数据目录改址指针链（#37）的集成测试。
//!
//! 手测清单 A 区第 4 条里能自动化的那几项：指针解析链（current/previous
//! 槽位）、坏指针回退 + `<数据目录>/logs/data-dir.log` 记录、旧目录不被自动
//! 删除、重启后索引在新目录重建且可搜。
//!
//! 全部在临时目录里跑：`HOME` 指向测试自建的 home，指针文件手写
//! （不走 `write_pointer`，因为要钉住磁盘上的真实格式），`RSTXT_HOME` 显式清掉
//! ——链的 0 号优先级是 env 变量，只有它缺席才轮到指针。真实 `~/.rstxt/` 永远
//! 碰不到。改 HOME / env 是进程级全局副作用，所以本文件的测试用一把锁串行。

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use rstxt_core::paths;
use rstxt_core::search::{search, SearchOptions};
use rstxt_service::config::{self, Config, ScanInterval};
use rstxt_service::service::Service;
use tantivy::Index;

/// env 是进程全局的：同一 binary 里的测试必须串行改 HOME。
fn env_lock() -> MutexGuard<'static, ()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}
/// Put an env var back the way it was (`None` = it was not set at all).
fn restore(value: &Option<PathBuf>, key: &str) {
    match value {
        Some(v) => env::set_var(key, v),
        None => env::remove_var(key),
    }
}
/// 持有一个假 HOME 直到 drop；`RSTXT_HOME` 暂时移除（链上它优先于指针）。
struct FakeHome {
    base: PathBuf,
    home: PathBuf,
    prev_home: Option<PathBuf>,
    prev_rstxt_home: Option<PathBuf>,
    _guard: MutexGuard<'static, ()>,
}

impl FakeHome {
    fn new(tag: &str) -> Self {
let guard = env_lock();
        let prev_home = env::var_os("HOME").map(PathBuf::from);
        let prev_rstxt_home = env::var_os("RSTXT_HOME").map(PathBuf::from);
        let base = env::temp_dir().join(format!("rstxt-t61-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let home = base.join("home");
        fs::create_dir_all(&home).expect("fake home");
        env::set_var("HOME", &home);
        env::set_var("USERPROFILE", &home);
        env::remove_var("RSTXT_HOME");
        FakeHome {
            base,
            home,
            prev_home,
            prev_rstxt_home,
            _guard: guard,
        }
}

    fn pointer_path(&self) -> PathBuf {
        self.home.join(paths::POINTER_FILE_NAME)
    }

    fn default_dir(&self) -> PathBuf {
        self.home.join(".rstxt")
    }

    /// 手写指针文件（`current=` / `previous=` 各一行）。
    fn write_pointer(&self, current: &Path, previous: Option<&Path>) {
        let mut body = format!("current={}\n", current.display());
        if let Some(previous) = previous {
            body.push_str(&format!("previous={}\n", previous.display()));
        }
        fs::write(self.pointer_path(), body).expect("write pointer");
    }

    fn corpus(&self, tag: &str) -> PathBuf {
        let dir = self.base.join(format!("corpus-{tag}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }
}

impl Drop for FakeHome {
    fn drop(&mut self) {
restore(&self.prev_home, "HOME");
        restore(&self.prev_rstxt_home, "RSTXT_HOME");
let _ = fs::remove_dir_all(&self.base);
    }
}

fn hits(data_dir: &Path, query: &str) -> Vec<String> {
    let index = Index::open_in_dir(data_dir.join("index")).expect("open index dir");
    rstxt_core::schema::register_tokenizers(&index);
    let reader = index.reader().unwrap();
    reader.reload().unwrap();
    let rows = search(&reader, query, &SearchOptions::default()).unwrap();
    rows.iter().map(|h| h.path.clone()).collect()
}

fn service_start(data_dir: &Path) -> Service {
    let cfg = config::load(&data_dir.join("config.toml")).expect("config");
    let service = Service::start_in(cfg.clone(), cfg.include_roots.clone(), data_dir, |_| {})
        .expect("service start");
    assert!(
        service.wait_idle(Duration::from_secs(20)),
        "initial scan finishes"
    );
    service
}

// ---- 指针解析链（current / previous 槽位） ----

#[test]
fn relocate_data_dir_pointer_current_slot_wins_over_previous() {
    let h = FakeHome::new("current-wins");
    let old = h.default_dir();
    let new = h.base.join("new-data");
    fs::create_dir_all(&old).unwrap();
    fs::create_dir_all(&new).unwrap();
    h.write_pointer(&new, Some(&old));

    assert_eq!(
        paths::data_dir(),
        new,
        "current 可达 → 走 current，previous 只是兜底"
    );
    assert!(
        !new.join("logs").exists(),
        "健康解析不写回退日志"
    );
    assert!(old.is_dir(), "旧目录留在原地");
}

#[test]
fn relocate_data_dir_env_override_beats_pointer() {
    let h = FakeHome::new("env-wins");
    let new = h.base.join("new-data");
    fs::create_dir_all(&new).unwrap();
    h.write_pointer(&new, None);

    let elsewhere = h.base.join("from-env");
    fs::create_dir_all(&elsewhere).unwrap();
    env::set_var("RSTXT_HOME", &elsewhere);
    assert_eq!(paths::data_dir(), elsewhere, "env 变量优先级最高");
    env::remove_var("RSTXT_HOME");

    // 空值不算设置：否则链会在排障时被静默短路
    env::set_var("RSTXT_HOME", "");
    assert_eq!(paths::data_dir(), new, "空 env 落回指针链");
    env::remove_var("RSTXT_HOME");
}

#[test]
fn relocate_data_dir_unreachable_current_falls_back_to_previous_and_logs() {
    let h = FakeHome::new("prev-fallback");
    let old = h.default_dir();
    fs::create_dir_all(&old).unwrap();
    fs::write(old.join("config.toml"), "include_roots = []\n").unwrap();
    let gone = h.base.join("gone-data"); // 从未存在 = 拔掉的移动硬盘
    h.write_pointer(&gone, Some(&old));

    assert_eq!(paths::data_dir(), old, "current 不可达 → 用 previous");
    let log = old.join("logs").join("data-dir.log");
    let text = fs::read_to_string(&log).expect("回退必须有日志");
    assert!(
        text.contains("current data dir unreachable") && text.contains("gone-data"),
        "日志要写明回退原因和不可达路径: {text}"
    );
    assert!(
        old.join("config.toml").exists(),
        "回退不清理回退目录里的东西"
    );
}

#[test]
fn relocate_data_dir_corrupt_pointer_falls_back_to_default_and_logs() {
    let h = FakeHome::new("corrupt");
    let old = h.default_dir();
    fs::create_dir_all(&old).unwrap();
    fs::write(old.join("config.toml"), "include_roots = []\n").unwrap();
    fs::write(h.pointer_path(), b"\x00 not a pointer at all\n").unwrap();

    assert_eq!(paths::data_dir(), old, "坏指针 → 回到默认 ~/.rstxt");
    let log = old.join("logs").join("data-dir.log");
    let text = fs::read_to_string(&log).expect("坏指针必须有日志");
    assert!(
        text.contains("pointer file unreadable"),
        "日志写明是指针文件坏了: {text}"
    );
    assert!(
        old.join("config.toml").exists(),
        "回退目录里的用户文件一个都不能少"
    );
}

// ---- 重启后的重建 ----

#[test]
fn relocate_data_dir_restart_rebuilds_index_in_new_dir_and_keeps_old_dir() {
    let h = FakeHome::new("restart");
    let corpus = h.corpus("restart");
    fs::write(corpus.join("hello.txt"), "改址后重建索引验证词 甲").unwrap();

    // 1. 首次启动：还没有指针 → 默认目录
    let old = paths::data_dir();
    assert_eq!(old, h.default_dir());
    config::save(
        &Config {
            include_roots: vec![corpus.clone()],
            scan_interval: ScanInterval::OneHour,
            ..Default::default()
        },
        &old.join("config.toml"),
    )
    .unwrap();
    service_start(&old).stop();
    assert_eq!(hits(&old, "改址后重建索引验证词").len(), 1, "旧目录先能搜到");

    // 2. 改址提交（#37 的第 2、3 步）：新目录 + config.toml + 手写指针
    let new = h.base.join("new-data");
    fs::create_dir_all(&new).unwrap();
    fs::copy(old.join("config.toml"), new.join("config.toml")).unwrap();
    h.write_pointer(&new, Some(&old));

    // 3. 重启：链重新解析，索引在新目录从零重建
    let resolved = paths::data_dir();
    assert_eq!(resolved, new, "重启后解析到新目录");
    assert!(
        !new.join("index").exists() || hits(&new, "改址后重建索引验证词").is_empty(),
        "新目录此刻还没有索引"
    );
    service_start(&resolved).stop();

    let rows = hits(&new, "改址后重建索引验证词");
    assert_eq!(rows.len(), 1, "重建后的索引能搜到: {rows:?}");
    assert!(rows[0].ends_with("hello.txt"));
    assert!(new.join("meta.db").exists(), "注册表跟着落在新目录");

    // 4. 旧目录不被自动删除（ADR-0002 红线）
    assert!(old.is_dir(), "旧目录仍在");
    assert!(old.join("index").is_dir(), "旧索引留在原地");
    assert!(old.join("meta.db").exists(), "旧注册表留在原地");
    assert!(old.join("config.toml").exists(), "旧 config.toml 留在原地");

    // 5. 解析健康 → 不写回退日志
    assert!(
        !new.join("logs").join("data-dir.log").exists(),
        "没有回退就不该有回退日志"
    );
}

#[test]
fn relocate_data_dir_corrupt_pointer_restart_keeps_relocated_dir_searchable() {
    let h = FakeHome::new("corrupt-restart");
    let corpus = h.corpus("corrupt-restart");
    fs::write(corpus.join("note.md"), "坏指针回退后旧目录仍在 乙").unwrap();

    // 改址后的状态：指针指向 relocated，指针上一轮是坏的
    let relocated = h.base.join("relocated-data");
    fs::create_dir_all(&relocated).unwrap();
    config::save(
        &Config {
            include_roots: vec![corpus.clone()],
            scan_interval: ScanInterval::OneHour,
            ..Default::default()
        },
        &relocated.join("config.toml"),
    )
    .unwrap();
    service_start(&relocated).stop();
    assert_eq!(hits(&relocated, "坏指针回退后旧目录仍在").len(), 1);

    fs::write(h.pointer_path(), b"current\nprevious\n").unwrap();

    // 回退到默认目录：能用（空配置 → Idle），并且旧目录一个字节都没动
    let resolved = paths::data_dir();
    assert_eq!(resolved, h.default_dir());
    let fallback = service_start(&resolved);
    assert!(fallback.wait_idle(Duration::from_secs(5)));
    fallback.stop();

    let log = resolved.join("logs").join("data-dir.log");
    let text = fs::read_to_string(&log).expect("回退日志");
    assert!(text.contains("pointer file unreadable"), "got: {text}");
    assert!(relocated.is_dir(), "改址后的目录不被自动删除");
    assert_eq!(
        hits(&relocated, "坏指针回退后旧目录仍在").len(),
        1,
        "旧目录索引仍然完好"
    );
    assert!(
        !resolved.join("index").exists() || hits(&resolved, "坏指针回退后旧目录仍在").is_empty(),
        "回退目录是空的，不该出现旧目录的命中"
    );
}