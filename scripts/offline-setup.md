# 离线环境准备清单（PLAN Step 0）

> 状态：2026-10-01 本机（macOS 26.7.1 / Apple Silicon）验证全部通过，Step 0 收尾完成。

## Rust 工具链

### 有网安装（当前采用）

```sh
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y \
  --default-toolchain stable --profile minimal
rustup component add rustfmt clippy
```

### 本机固定版本（Step 0 记录）

| 项 | 值 |
|---|---|
| active toolchain | `stable-aarch64-apple-darwin`（default） |
| rustc | `1.98.1 (48a229cea 2026-09-01)` |
| cargo | `1.98.1 (797e8a9bc 2026-08-05)` |
| profile | minimal + rustfmt + clippy |

### 断网 fallback（备而不用，URL 已实测 200）

- **方式 A（推荐）**：在有网机器完成 rustup 安装后，整目录拷贝 `~/.rustup/` 与 `~/.cargo/` 至目标机相同路径，目标机无需任何下载。
- **方式 B（官方 tarball）**：
  - rustup-init：`https://static.rust-lang.org/rustup/dist/aarch64-apple-darwin/rustup-init`
  - standalone dist（含 `install.sh`）：`https://static.rust-lang.org/dist/rust-1.98.1-aarch64-apple-darwin.tar.xz`

### 验证

临时目录 hello-world：`cargo new` → `cargo build` → 输出 `Hello, world!` ✓

## crates 离线策略（vendor）

- **刷新规则（2026-10-01 Q5 修订）**：触发条件二选一——① **新增/变更依赖时（必须；source 替换常开，不刷新则新 crate 装不进离线构建）**；② **checkpoint / 发版前（全量刷新 + 验证）**。无依赖变更的日常开发不刷新。
- **刷新流程（依赖变更时）**：临时移走 `.cargo/config.toml` → `cargo add` / `cargo fetch`（在线） → `cargo vendor vendor` → 放回配置 → `cargo build --offline` 验证。
- **入库**：`vendor/` 与 `Cargo.lock` 一并提交入 git（离线规格要求"整目录拷入"）。
- **执行记录（2026-10-01）**：
  - `cargo vendor vendor` → 458 crates，原始 655 MB，gzip 压缩后 ≈ 77 MB（git pack 口径）
  - 体积构成：约 350 MB 为 Windows 专属 crate（`windows`/`winapi`/`webview2-com-sys` 等），跨平台规格下保留，不裁剪
  - 源替换：仓库根 `.cargo/config.toml`（`source.crates-io` → `replace-with = "vendored-sources"`）
  - 验证：`cargo build --offline` ✓、`cargo test --offline` ✓（3 个占位测试）
  - 2026-10-01（Step 2 T6 依赖变更刷新）：新增 `tantivy 0.26.2` / `jieba-rs 0.11` / `rusqlite 0.40`(bundled) → 530 crates、758 MB
  - 2026-10-01（Step 3 T11 依赖变更刷新）：新增 `chardetng 1.0.0`(core_detect) / `encoding_rs 0.8.42`(multiversion_no_op, simdutf8) → 535 crates、762 MB；`cargo add -p rstxt-parsers`（范围修订：chardet→chardetng 经用户批准）
  - 2026-10-01（Step 4 T14 依赖变更刷新）：新增 `walkdir 2.5.0` / `notify 8.2.0`(+fsevent-sys, inotify, kqueue, notify-types) / `toml 1.1.6` / `serde 1.0.229`(derive) → 551 crates、837 MB；`cargo add -p rstxt-service`

## npm 离线策略

- **结论（已验证）**：npm cache 快照路径可行——有网 `npm install` 后，`rm -rf node_modules && npm ci --offline` 通过（20 packages；node 26.9.0 / npm 11.19.1）。
- `package-lock.json` 提交入 git；`node_modules/` 不入库。**只用 npm**：本仓库没有 pnpm-lock.yaml，`pnpm install` 会把 pnpm 形态的 node_modules 剪掉 `.bin/tsc`；恢复用 `npm ci --offline`。
- 完全断网备选（PLAN 原案）：整目录拷贝 `node_modules/`，或零构建静态 HTML。
- **网络经验**：npm registry 直连可能长时间无输出/超时（本机实测 5 min 超时）；带 `HTTPS_PROXY=socks5h://127.0.0.1:$PORT`（ally 隧道）后 20 s 完成。crates.io / rust-lang.org 直连可用。

## 2026-10-01 · Step5 T18 增量（vendor 刷新）

- 新增：`tauri-plugin-dialog` 2.8.1（cargo，Q5 流程）+ `@tauri-apps/plugin-dialog` 2.8.1（npm）
- `cargo vendor` 后总量 **838 MB**；npm 侧 `package-lock.json` 更新（cache 快照随之刷新）
- 验证：`cargo build --offline`、`cargo test --offline`（109 绿）、`npm run build`

## 2026-11-01 · Windows 11 + WSL2 开发环境（ADR-0006）

### Windows 宿主（原生 MSVC 构建）

```powershell
winget install --id Rustlang.Rustup --exact --source winget
winget install --id OpenJS.NodeJS.LTS --exact --source winget
winget install --id Python.Python.3.13 --exact --source winget --scope user
# VS Build Tools 需要管理员/UAC；winget 静默安装可能返回 0x8000ffff，失败就用官方安装器手动装
winget install --id Microsoft.VisualStudio.2022.BuildTools --exact --source winget `
  --override "--quiet --wait --norestart --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"
# 然后在 Visual Studio Installer 里补 Windows 11 SDK (10.0.22621.0)
rustup default stable-x86_64-pc-windows-msvc
git config --global core.autocrlf false
```

- 检出放 `D:\dev\rsTxtSearcher`，不要从 `\\wsl$\` 或 `/mnt/c` 直接构建。
- 验证：`cargo -V`、`node -v`、`npm -v`、`where link.exe`（必须是 MSVC `link.exe`，不是 Git 的 GNU link）。
- 打开新的 PowerShell 让 PATH 生效；当前安装后旧 shell 可能仍找不到 `cargo/node`。

### WSL2（开发壳，不产出 Windows 安装包）

```sh
sudo apt-get update
sudo apt-get install -y --no-install-recommends \
  pkg-config build-essential libwebkit2gtk-4.1-dev libgtk-3-dev \
  libayatana-appindicator3-dev librsvg2-dev libssl-dev
# 安装真正的 Node 26（当前 `node` 可能指向 Bun shim）
# 本机 2026-11-01 已装到 ~/.local/node-v26.13.0：
export PATH="$HOME/.local/node-v26.13.0/bin:$PATH"
npm ci
cargo test --offline -p rstxt-core -p rstxt-service -p rstxt-agent -p rstxt-parsers
```

- WSL 的 app crate 测试需要上述 GTK/WebKit 开发包；未安装时只跑非 app crate。
- 前端验证：`npm run build`；Node 26 是 CI 基线。

### 打包工具：NSIS 工具链离线预置（Windows 安装包，#126）

`vendor/` 只覆盖 cargo 依赖，`npm ci --offline` 的 cache 覆盖前端依赖；**Windows NSIS 工具链是唯一没被 vendored 的构建输入**。Tauri CLI 2.12.1 首次在 Windows 上 `npm run tauri build` 会下载 `nsis-3.11.zip` 与 `nsis_tauri_utils.dll` 解到 `%LOCALAPPDATA%\tauri\NSIS\`；只要该目录里 13 个必需文件齐全、且 `nsis_tauri_utils.dll` 的 SHA1 匹配，bundler 命中缓存即**零下载**，断网也能重复出包。预置一次的可执行步骤：

1. 在有网机器取两个文件（下载时 bundler 用 SHA1 校验；预置命中缓存后只对 dll 复核 SHA1）：
   - `https://github.com/tauri-apps/binary-releases/releases/download/nsis-3.11/nsis-3.11.zip`（SHA1 `EF7FF767E5CBD9EDD22ADD3A32C9B8F4500BB10D`）
   - `https://github.com/tauri-apps/nsis-tauri-utils/releases/download/nsis_tauri_utils-v0.5.3/nsis_tauri_utils.dll`（SHA1 `75197FEE3C6A814FE035788D1C34EAD39349B860`）
2. 在目标 Windows 机上把 `nsis-3.11.zip` 解开，将 `nsis-3.11/` 内全部内容铺成 `%LOCALAPPDATA%\tauri\NSIS\`（`makensis.exe` 在根，`Bin/`、`Stubs/`、`Include/`、`Plugins/` 同级）。
3. 把 `nsis_tauri_utils.dll` 放到 `%LOCALAPPDATA%\tauri\NSIS\Plugins\x86-unicode\additional\nsis_tauri_utils.dll`。
4. 核对 CLI 2.12.1 `NSIS_REQUIRED_FILES` 的 13 个文件齐全（命中缓存只看存在性，只有该 dll 额外校验 SHA1）：`makensis.exe`、`Bin/makensis.exe`、`Stubs/lzma-x86-unicode`、`Stubs/lzma_solid-x86-unicode`、`Plugins/x86-unicode/additional/nsis_tauri_utils.dll`、`Include/MUI2.nsh`、`Include/FileFunc.nsh`、`Include/x64.nsh`、`Include/nsDialogs.nsh`、`Include/WinMessages.nsh`、`Include/Win/COM.nsh`、`Include/Win/Propkey.nsh`、`Include/Win/RestartManager.nsh`。升级 Tauri 后若要跟新版 NSIS，删整目录重铺（目录里无版本标记文件）。
5. 断网验收：Windows 检出上先 `npm ci --offline && npm run tauri build` 出一次包，再**断网**重跑 `npm run tauri build`，两次都应产出 `crates/app/target/release/bundle/nsis/*_x64-setup.exe`；断网那次不触发任何下载。

补充：`NSIS_PATH` 在 Windows 宿主上被忽略（仅用于非 Windows 宿主签名时的插件拷贝）；`bundle.useLocalToolsDir: true` 可把工具改放 `target/.tauri/NSIS/`。Windows 上 `bundle.targets` 已由 `tauri.windows.conf.json` 收敛为 `["nsis"]`，故不会拉 MSI/WiX 3.14、也不依赖系统 VBSCRIPT 可选功能。本票 `webviewInstallMode: downloadBootstrapper` 构建期零下载（下载发生在用户安装时）；`offlineInstaller` 构建期强制 HEAD，断网机做不出来，需要时在联网 CI 上另出变体。
