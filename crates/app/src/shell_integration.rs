//! Windows 注册表集成（票 #121 / #122 / #123，ADR-0006 Windows 原生）。
//!
//! 本模块只在 Windows 目标编译 —— 见 `lib.rs` 里 `#[cfg(windows)] mod
//! shell_integration;` 的声明。WSL / Linux 下三闸不会链接 `windows-sys`、也不会
//! 碰注册表。三组功能共用下面的 `wide` / `Key` / `create_key` / `set_value` /
//! `exe_path` / `delete_tree` / `delete_value` 等 helper：
//! 1. `rstxt://` 协议键（#121，`register_protocol` / `remove_all`）；
//! 2. 开机自启的 HKCU `Run` 与 `StartupApproved\Run` 值（#122，`autostart_set` /
//!    `autostart_is_enabled`）；
//! 3. Explorer 右键「在此搜索」两棵 `Directory\shell\rsTxtSearcher` 键（#123，
//!    `context_menu_apply`）。
//!
//! 协议键写在 `HKCU\Software\Classes\rstxt`（当前用户、无需管理员）：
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

/// 当前可执行文件的普通绝对路径。
///
/// 不用 `canonicalize`：Windows 上它产出带 `\\?\` 前缀的 verbatim 路径，Explorer
/// 静态动词（右键「在此搜索」）按该路径解析时直接报「Windows 无法访问指定设备、
/// 路径或文件」（#192 定案 A / #263）。`current_exe` 返回普通 DOS 绝对路径；若上
/// 层仍给出 verbatim 形式，这里统一剥掉前缀。
fn exe_path() -> Result<PathBuf, String> {
    std::env::current_exe()
        .map(strip_verbatim_prefix)
        .map_err(|e| format!("cannot resolve current exe: {e}"))
}

/// `\\?\C:\...` → `C:\...`；`\\?\UNC\server\share\...` → `\\server\share\...`。
/// 其它前缀（`\\.\`、设备名、`\\?\Volume{...}`）没有等价的普通 DOS 形式，原样返
/// 回。三处消费端（`rstxt://` 协议 / 自启 `Run` / 右键动词）都经 `exe_path` 取路
/// 径，前缀只在这里剥一次。
fn strip_verbatim_prefix(path: PathBuf) -> PathBuf {
    use std::ffi::OsString;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};

    const SEP: u16 = b'\\' as u16;
    let raw: Vec<u16> = path.as_os_str().encode_wide().collect();
    let Some(rest) = raw.strip_prefix(&[SEP, SEP, b'?' as u16, SEP]) else {
        return path;
    };
    let is_ascii = |c: u16, lower: u8| c == lower as u16 || c == lower.to_ascii_uppercase() as u16;
    let plain: Vec<u16> = if rest.len() >= 4
        && is_ascii(rest[0], b'u')
        && is_ascii(rest[1], b'n')
        && is_ascii(rest[2], b'c')
        && rest[3] == SEP
    {
        // `\\?\UNC\server\share` → `\\server\share`
        let mut out = vec![SEP, SEP];
        out.extend_from_slice(&rest[4..]);
        out
    } else if rest.len() >= 2
        && rest[1] == b':' as u16
        && rest[0] < 128
        && (rest[0] as u8).is_ascii_alphabetic()
    {
        // `\\?\C:\...` → `C:\...`
        rest.to_vec()
    } else {
        // `\\?\Volume{...}` 等没有等价的普通 DOS 形式。
        return path;
    };
    PathBuf::from(OsString::from_wide(&plain))
}

/// `"<exe>",0` —— 协议 `DefaultIcon` 与右键动词 `Icon` 的注册表值。
fn icon_value(exe: &str) -> String {
    format!("{},0", quoted(exe))
}

/// `"<exe>" "%1"` —— 协议 `shell\open\command` 的注册表值。
fn protocol_command(exe: &str) -> String {
    format!("{} {}", quoted(exe), quoted("%1"))
}

/// `"<exe>" --autostart` —— HKCU `Run` 的注册表值。
fn autostart_command(exe: &str) -> String {
    format!("{} --autostart", quoted(exe))
}

/// `"<exe>" --path "<arg>"` —— 右键动词 `command` 的注册表值（arg 是 `%1` / `%V`）。
fn context_menu_command(exe: &str, arg: &str) -> String {
    format!("{} --path {}", quoted(exe), quoted(arg))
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
    set_value(&icon, None, &icon_value(&exe))?;

    let command = create_key(&format!("{ROOT}\\shell\\open\\command"))?;
    set_value(&command, None, &protocol_command(&exe))?;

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
        set_value(&key, Some(AUTOSTART_VALUE), &autostart_command(&exe))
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
    let task_manager_enabled = approved.is_none_or(|bytes| {
        bytes.len() < 8 || bytes[bytes.len() - 8..].iter().all(|b| *b == 0)
    });
    Ok(task_manager_enabled)
}

// ---- 资源管理器右键「在此搜索」（票 #123，#120 定案第 5 条）----
//
// 两棵键都写在 HKCU 的 Software/Classes 下（当前用户、无需管理员）：
//   Directory 的 shell 动词 rsTxtSearcher            右键目录本体，参数 "%1"
//   Directory/Background 的 shell 动词 rsTxtSearcher  目录内空白处，参数 "%V"
// 各含 MUIVerb / Icon / MultiSelectModel 与 command 子键的 (Default)。票面
// 「shell 下 command 子键的 (Default)」即动词键下的 command 子键（与 #121 的
// shell/open/command 同构）；#120 定案按整棵 rsTxtSearcher 删除，故 command
// 直接挂在动词键之下。只删自己的两棵键，不碰 Directory 下其它动词。

/// 目录本体右键动词键（相对 `HKEY_CURRENT_USER`）。raw string：注册表路径里的
/// 反斜杠不需要转义，与 ROOT 的运行时值一致。
const CTX_DIR: &str = r"Software\Classes\Directory\shell\rsTxtSearcher";
/// 目录内空白处右键动词键。
const CTX_BG: &str = r"Software\Classes\Directory\Background\shell\rsTxtSearcher";

/// 给一段文本包上双引号（REG_SZ 里的 exe / 路径参数）。引号用 char 变量拼，
/// 避免 Rust 字符串字面量的转义层；exe 与参数带引号后，含空格 / 中文 / UNC /
/// C: 盘根路径都不会在命令行里被拆词。
fn quoted(text: &str) -> String {
    let c = '"';
    format!("{c}{text}{c}")
}

/// 删整棵键；键不存在（ERROR_FILE_NOT_FOUND）视为成功（幂等）。与
/// `remove_all` 的区别：后者把「键不存在」当错误（留给卸载器判定），这里
/// 关开关可能重复调用，按成功处理才不会阻断 config_set 落盘。
fn delete_tree(subkey: &str) -> Result<(), String> {
    let path = wide(subkey);
    let status = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, path.as_ptr()) };
    if status == ERROR_SUCCESS || status == ERROR_FILE_NOT_FOUND {
        return Ok(());
    }
    Err(format!("RegDeleteTreeW({subkey}) failed with {status}"))
}

/// 写一棵右键动词键：动词键上的 MUIVerb / Icon / MultiSelectModel，以及
/// `command` 子键的 (Default)。`RegCreateKeyW` 递归补齐中间键、覆盖写幂等。
fn write_menu(root: &str, verb: &str, icon: &str, command: &str) -> Result<(), String> {
    let key = create_key(root)?;
    set_value(&key, Some("MUIVerb"), verb)?;
    set_value(&key, Some("Icon"), icon)?;
    set_value(&key, Some("MultiSelectModel"), "Single")?;
    let cmd = create_key(&format!(r"{root}\command"))?;
    set_value(&cmd, None, command)
}

/// 开 / 关资源管理器右键「在此搜索」（票 #123）。
///
/// `enabled=false` → 删两棵键（键不存在按成功，幂等）；`true` → 覆盖写
/// （幂等）。`MUIVerb` 随 `lang`（"zh" / "en"）取「在此搜索」/ "Search here"：
/// 切语言保存时 `config_set` 用新语言重新调用本函数覆盖。exe 与 `%1` /
/// `%V` 都带引号；`--path` 只预填路径筛选、不自动搜索（`launch::from_args`
/// → `main.ts` `applyLaunchSearch`）。全部写 HKCU，无需管理员。
pub fn context_menu_apply(enabled: bool, lang: &str) -> Result<(), String> {
    if !enabled {
        delete_tree(CTX_DIR)?;
        delete_tree(CTX_BG)?;
        return Ok(());
    }
    let verb = if lang == "zh" { "在此搜索" } else { "Search here" };
    let exe = exe_path()?.to_string_lossy().into_owned();
    let icon = icon_value(&exe);
    write_menu(CTX_DIR, verb, &icon, &context_menu_command(&exe, "%1"))?;
    write_menu(CTX_BG, verb, &icon, &context_menu_command(&exe, "%V"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_verbatim_prefix_rebases_drive_path() {
        assert_eq!(
            strip_verbatim_prefix(PathBuf::from(
                r"\\?\C:\Program Files\rsTxtSearcher\rstxt-app.exe"
            )),
            PathBuf::from(r"C:\Program Files\rsTxtSearcher\rstxt-app.exe")
        );
    }

    #[test]
    fn strip_verbatim_prefix_rebases_unc_path() {
        assert_eq!(
            strip_verbatim_prefix(PathBuf::from(r"\\?\UNC\server\share\rstxt-app.exe")),
            PathBuf::from(r"\\server\share\rstxt-app.exe")
        );
    }

    #[test]
    fn strip_verbatim_prefix_leaves_other_forms_alone() {
        for text in [
            r"C:\rsTxtSearcher\rstxt-app.exe",
            r"\\server\share\rstxt-app.exe",
            r"\\.\pipe\rstxt",
            r"\\?\Volume{6f0af0e0-0000-0000-0000-100000000000}\rstxt-app.exe",
            "relative\rstxt-app.exe",
        ] {
            let path = PathBuf::from(text);
            assert_eq!(
                strip_verbatim_prefix(path.clone()),
                path,
                "{text} should be unchanged"
            );
        }
    }

    /// #192 / #263：三处注册表写入都从 `exe_path()` 取 exe，路径不得再带 `\\?\`。
    #[test]
    fn exe_path_has_no_verbatim_prefix() {
        let exe = exe_path().expect("current_exe");
        assert!(exe.is_absolute(), "exe path is not absolute: {exe:?}");
        let text = exe.to_string_lossy();
        assert!(
            !text.starts_with(r"\\?\"),
            "exe path still carries the verbatim prefix: {text}"
        );
    }

    #[test]
    fn registry_values_never_contain_verbatim_prefix() {
        let exe = exe_path()
            .expect("current_exe")
            .to_string_lossy()
            .into_owned();
        for value in [
            icon_value(&exe),
            protocol_command(&exe),
            autostart_command(&exe),
            context_menu_command(&exe, "%1"),
            context_menu_command(&exe, "%V"),
        ] {
            assert!(
                !value.contains(r"\\?\"),
                "registry value still contains the verbatim prefix: {value}"
            );
        }
    }

    /// 引号 / `%1` / `%V` / `--autostart` 的结构必须原样保留（票面明确不改）。
    #[test]
    fn registry_value_shapes_are_unchanged() {
        let exe = r"C:\Program Files\rsTxtSearcher\rstxt-app.exe";
        assert_eq!(
            icon_value(exe),
            r#""C:\Program Files\rsTxtSearcher\rstxt-app.exe",0"#
        );
        assert_eq!(
            protocol_command(exe),
            r#""C:\Program Files\rsTxtSearcher\rstxt-app.exe" "%1""#
        );
        assert_eq!(
            autostart_command(exe),
            r#""C:\Program Files\rsTxtSearcher\rstxt-app.exe" --autostart"#
        );
        assert_eq!(
            context_menu_command(exe, "%V"),
            r#""C:\Program Files\rsTxtSearcher\rstxt-app.exe" --path "%V""#
        );
    }
}
