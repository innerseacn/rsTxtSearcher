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

use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE, REG_SZ, RegCloseKey, RegCreateKeyW,
    RegDeleteTreeW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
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

// ---- 开机自启（票 #122，ADR-0006 Windows 原生）----
//
// 只写 HKCU，永不写 HKLM：per-user 安装（%LOCALAPPDATA%）不需要 UAC，也不会在
// 提权运行时把自启写到系统级 Run。与 `vendor/auto-launch` 的关键差异：**exe 带
// 引号**（安装路径可能含空格），并追加 `--autostart` 让启动走静默路径（`lib.rs`
// setup 里据此隐藏主窗口）。

/// `HKCU\...\CurrentVersion\Run`（相对 `HKEY_CURRENT_USER`）。
const AUTOSTART_RUN: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
/// 任务管理器「启动」页维护的启用 / 禁用标记（与 `vendor/auto-launch` 同名）。
const AUTOSTART_APPROVED: &str =
    "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run";
/// Run 与 StartupApproved 里本应用的值名。
const AUTOSTART_VALUE: &str = "rsTxtSearcher";

/// 打开一个**已存在**的键（不创建）。键不存在（`ERROR_FILE_NOT_FOUND`）→
/// `Ok(None)`，让「键 / 值不存在」统一按 NotFound 处理；读用 `KEY_READ`，删值用
/// `KEY_SET_VALUE`。
fn open_key(subkey: &str, sam: u32) -> Result<Option<Key>, String> {
    let path = wide(subkey);
    let mut hkey: HKEY = std::ptr::null_mut();
    let status = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, path.as_ptr(), 0, sam, &mut hkey) };
    if status == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    if status != ERROR_SUCCESS {
        return Err(format!("RegOpenKeyExW({subkey}) failed with {status}"));
    }
    Ok(Some(Key(hkey)))
}

/// 读一个值的原始字节；键或值不存在（`ERROR_FILE_NOT_FOUND`）→ `Ok(None)`。
/// 先问大小再读数据（`lpdata = NULL` 时 API 只回填字节数），`lpreserved` /
/// `lptype` 均不关心故传 NULL。
fn read_value(subkey: &str, name: &str) -> Result<Option<Vec<u8>>, String> {
    let Some(key) = open_key(subkey, KEY_READ)? else {
        return Ok(None);
    };
    let value_name = wide(name);
    let mut byte_len: u32 = 0;
    let status = unsafe {
        RegQueryValueExW(
            key.0,
            value_name.as_ptr(),
            std::ptr::null(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            &mut byte_len,
        )
    };
    if status == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    if status != ERROR_SUCCESS {
        return Err(format!("RegQueryValueExW({name}) size failed with {status}"));
    }
    let mut data = vec![0u8; byte_len as usize];
    let status = unsafe {
        RegQueryValueExW(
            key.0,
            value_name.as_ptr(),
            std::ptr::null(),
            std::ptr::null_mut(),
            data.as_mut_ptr(),
            &mut byte_len,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(format!("RegQueryValueExW({name}) read failed with {status}"));
    }
    data.truncate(byte_len as usize);
    Ok(Some(data))
}

/// 删一个值；键或值不存在（`ERROR_FILE_NOT_FOUND`）视为成功（幂等）。
fn delete_value(subkey: &str, name: &str) -> Result<(), String> {
    let Some(key) = open_key(subkey, KEY_SET_VALUE)? else {
        return Ok(());
    };
    let value_name = wide(name);
    let status = unsafe { RegDeleteValueW(key.0, value_name.as_ptr()) };
    if status == ERROR_SUCCESS || status == ERROR_FILE_NOT_FOUND {
        return Ok(());
    }
    Err(format!("RegDeleteValueW({name}) failed with {status}"))
}

/// 开 / 关开机自启（票 #122）。
///
/// 开：写 `HKCU\...\Run` 值名 `rsTxtSearcher`，值 `"<exe>" --autostart`（exe 带
/// 引号、指向当前 exe）。只写 HKCU，永不写 HKLM。不写 StartupApproved 的启用标记
/// —— 它由 Windows / 任务管理器维护，首次写入 Run 值即为启用态。
///
/// 关：删 Run 值 + 删 StartupApproved 的同名值，任一 NotFound 视为成功。
pub fn autostart_set(enabled: bool) -> Result<(), String> {
    if enabled {
        let exe = exe_path()?.to_string_lossy().into_owned();
        let key = create_key(AUTOSTART_RUN)?;
        set_value(
            &key,
            Some(AUTOSTART_VALUE),
            &format!("\"{exe}\" --autostart"),
        )
    } else {
        delete_value(AUTOSTART_RUN, AUTOSTART_VALUE)?;
        delete_value(AUTOSTART_APPROVED, AUTOSTART_VALUE)
    }
}

/// 读回系统真实自启状态（票 #122）：Run 值存在，**且** StartupApproved 未被用户
/// 禁用。
///
/// 判定照抄 `vendor/auto-launch/src/windows.rs` 的 `is_enabled` /
/// `is_task_manager_enabled`：StartupApproved 值不存在、或末 8 字节全零 = 启用；
/// 末 8 字节出现非零（用户在任务管理器手动禁用时写下的时间戳）= 禁用；值短于
/// 8 字节按 `unwrap_or(true)` 兜底为启用。只查 HKCU（不查 HKLM）。
pub fn autostart_is_enabled() -> Result<bool, String> {
    if read_value(AUTOSTART_RUN, AUTOSTART_VALUE)?.is_none() {
        return Ok(false);
    }
    let approved = read_value(AUTOSTART_APPROVED, AUTOSTART_VALUE)?;
    let task_manager_enabled = approved.map_or(true, |bytes| {
        bytes.len() < 8 || bytes[bytes.len() - 8..].iter().all(|b| *b == 0)
    });
    Ok(task_manager_enabled)
}
