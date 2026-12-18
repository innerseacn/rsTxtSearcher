//! Test support shared by `crates/plugins` integration tests and the scanner
//! seam tests in `crates/service`: compile the std-only mock sidecar once per
//! test process and install plugin directories around it.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

const MOCK_SOURCE: &str = include_str!("mock_sidecar.rs");

fn built_mock() -> PathBuf {
    static BUILT: OnceLock<Result<PathBuf, String>> = OnceLock::new();
    let result = BUILT.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("rstxt-mock-sidecar-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).map_err(|e| format!("mkdir: {e}"))?;
        let src = dir.join("mock_sidecar.rs");
        fs::write(&src, MOCK_SOURCE).map_err(|e| format!("write src: {e}"))?;
        let out = dir.join(format!("mock{}", std::env::consts::EXE_SUFFIX));
        let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
        let status = Command::new(rustc)
            .arg("--edition=2021")
            .arg("-o")
            .arg(&out)
            .arg(&src)
            .status()
            .map_err(|e| format!("run rustc: {e}"))?;
        if !status.success() {
            return Err(format!("rustc failed with {status}"));
        }
        Ok(out)
    });
    result
        .as_ref()
        .expect("mock sidecar compiles")
        .clone()
}

/// A mock plugin directory with the standard manifest (claims images + pdf,
/// declared limits/options/error_codes/os/arch/resource dir).
pub fn install_mock_plugin(root: &Path, id: &str, mode: &str) -> PathBuf {
    let dir = root.join(id);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let bin_name = format!("mock{}", std::env::consts::EXE_SUFFIX);
    let dest = dir.join(&bin_name);
    fs::copy(built_mock(), &dest).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&dest, fs::Permissions::from_mode(0o755)).unwrap();
    }
    fs::write(dir.join("mode.txt"), mode).unwrap();
    let manifest = format!(
        r#"id = "{id}"
version = "0.1.0"
protocol_version = 1
executable = "{bin_name}"
os = "windows"
arch = "x86_64"
requires_system_pdf_renderer = true
resources_dir = "resources"

[claims]
extensions = ["rstxtimg", "pdf"]
categories = ["archive"]
no_text_layer = true

[limits]
max_input_bytes = 1048576
max_output_chars = 20000000
timeout_ms = 5000

[[options]]
key = "lang"
kind = "string"
default = "eng"

[[error_codes]]
code = "MODEL_MISSING"
fail_reason = "parse"
message = "model missing"

[[error_codes]]
code = "OVERSIZE"
fail_reason = "too_large"
message = "oversize"

[[error_codes]]
code = "TIMED_OUT"
fail_reason = "timeout"
message = "timed out"

[[error_codes]]
code = "LOCKED"
fail_reason = "encrypted"
message = "locked"
"#
    );
    fs::write(dir.join("manifest.toml"), manifest).unwrap();
    dir
}

/// Manifest whose executable does not exist: spawn fails lazily on first use.
pub fn install_missing_executable_plugin(root: &Path, id: &str) -> PathBuf {
    let dir = root.join(id);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let manifest = format!(
        r#"id = "{id}"
version = "0.1.0"
protocol_version = 1
executable = "does-not-exist"

[claims]
extensions = ["rstxtimg"]
"#
    );
    fs::write(dir.join("manifest.toml"), manifest).unwrap();
    dir
}

pub fn set_mode(dir: &Path, mode: &str) {
    fs::write(dir.join("mode.txt"), mode).unwrap();
}

pub fn set_reply(dir: &Path, text: &str) {
    fs::write(dir.join("reply.txt"), text).unwrap();
}

pub fn read_lines(dir: &Path, name: &str) -> Vec<String> {
    fs::read_to_string(dir.join(name))
        .unwrap_or_default()
        .lines()
        .map(str::to_string)
        .collect()
}
