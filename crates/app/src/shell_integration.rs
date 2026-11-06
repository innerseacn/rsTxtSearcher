//! Windows `rstxt://` 协议注册（票 #121，ADR-0006 Windows 原生）。
//!
//! 本模块只在 Windows 目标编译 —— 见 `lib.rs` 里 `#[cfg(windows)] mod
//! shell_integration;` 的声明。WSL / Linux 下三闸不会链接 `windows-sys`、也不会
//! 碰注册表。键树写在 `HKCU\Software\Classes\rstxt`（当前用户、无需管理员）：
//!
//! ```text
//! HKCU\Software\Classes\rstxt
//!     (Default)      = "URL:rsTxtSearcher"
//!     URL Protocol   = ""
//!     DefaultIcon
//!         (Default)  = "<exe>",0
//!     shell\open\command
//!         (Default)  = "<exe>" "%1"
//! ```
//!
//! `%1` 是系统传入的整条 `rstxt://` URL；`launch::parse_argv` 负责从 argv 里把
//! 它挑出来解析。注册只在 release 构建进行（`lib.rs` setup 的
//! `!cfg!(debug_assertions)` 分支），dev 版不写注册表。

use std::path::PathBuf;

use windows_sys::Win32::Foundation::ERROR_SUCCESS;
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, REG_SZ, RegCloseKey, RegCreateKeyW, RegDeleteTreeW, RegSetValueExW,
};

/// 协议键（相对 `HKEY_CURRENT_USER`）。
const ROOT: &str = "Software\\Classes\\rstxt";

/// 当前可执行文件的绝对路径（`current_exe` + `canonicalize`）。
fn exe_path() -> Result<PathBuf, String> {
    std::env::current_exe()
        .and_then(|path| path.canonicalize())
        .map_err(|e| format!("cannot resolve current exe: {e}"))
}

/// UTF-16 + 结尾 NUL，供 `PCWSTR` 参数使用。
fn wide(value: &str) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    std::ffi::OsStr::new(value)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

/// 已打开的注册表键，`Drop` 时自动 `RegCloseKey`。
struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        unsafe { RegCloseKey(self.0) };
    }
}

/// 创建（或打开）`ROOT` 下的一个子键。`RegCreateKeyW` 会递归补齐中间键，
/// 且不需要 `Win32_Security` feature（`RegCreateKeyExW` 才需要它）。
fn create_key(subkey: &str) -> Result<Key, String> {
    let path = wide(subkey);
    let mut hkey: HKEY = std::ptr::null_mut();
    let status = unsafe { RegCreateKeyW(HKEY_CURRENT_USER, path.as_ptr(), &mut hkey) };
    if status != ERROR_SUCCESS {
        return Err(format!("RegCreateKeyW({subkey}) failed with {status}"));
    }
    Ok(Key(hkey))
}

/// 写一个 `REG_SZ` 值。`name = None` 表示键的 `(Default)` 值。
fn set_value(key: &Key, name: Option<&str>, text: &str) -> Result<(), String> {
    let value_name = name.map(wide);
    let name_ptr: *const u16 = value_name
        .as_ref()
        .map_or(std::ptr::null(), |v| v.as_ptr());
    let data = wide(text);
    // REG_SZ 的 cbData 是字节数（含结尾 NUL 的两个字节）。
    let byte_len = (data.len() * std::mem::size_of::<u16>()) as u32;
    let status = unsafe {
        RegSetValueExW(
            key.0,
            name_ptr,
            0,
            REG_SZ,
            data.as_ptr().cast::<u8>(),
            byte_len,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(format!("RegSetValueExW failed with {status}"));
    }
    Ok(())
}

/// 注册 `rstxt://` 协议（release 构建启动时调用）。写失败返回 `Err`，
/// 调用方只记日志、不让注册失败阻断应用启动。
pub fn register_protocol() -> Result<(), String> {
    let exe = exe_path()?.to_string_lossy().into_owned();

    let root = create_key(ROOT)?;
    set_value(&root, None, "URL:rsTxtSearcher")?;
    set_value(&root, Some("URL Protocol"), "")?;

    let icon = create_key(&format!("{ROOT}\\DefaultIcon"))?;
    set_value(&icon, None, &format!("\"{exe}\",0"))?;

    let command = create_key(&format!("{ROOT}\\shell\\open\\command"))?;
    set_value(&command, None, &format!("\"{exe}\" \"%1\""))?;

    Ok(())
}

/// 删除整棵 `rstxt` 键树（供卸载 / 后续票使用，本票先落地 API）。
#[allow(dead_code)]
pub fn remove_all() -> Result<(), String> {
    let path = wide(ROOT);
    let status = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, path.as_ptr()) };
    if status != ERROR_SUCCESS {
        return Err(format!("RegDeleteTreeW({ROOT}) failed with {status}"));
    }
    Ok(())
}
