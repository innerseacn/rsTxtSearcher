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

- **刷新规则**：`vendor/` 仅在 **checkpoint / 发版前** 刷新（日常开发走在线源，避免全量 vendor 的耗时与噪音）。
- **入库**：`vendor/` 与 `Cargo.lock` 一并提交入 git（离线规格要求"整目录拷入"）。
- **执行记录（2026-10-01）**：
  - `cargo vendor vendor` → 458 crates，原始 655 MB，gzip 压缩后 ≈ 77 MB（git pack 口径）
  - 体积构成：约 350 MB 为 Windows 专属 crate（`windows`/`winapi`/`webview2-com-sys` 等），跨平台规格下保留，不裁剪
  - 源替换：仓库根 `.cargo/config.toml`（`source.crates-io` → `replace-with = "vendored-sources"`）
  - 验证：`cargo build --offline` ✓、`cargo test --offline` ✓（3 个占位测试）

## npm 离线策略

- **结论（已验证）**：npm cache 快照路径可行——有网 `npm install` 后，`rm -rf node_modules && npm ci --offline` 通过（20 packages；node 26.9.0 / npm 11.19.1）。
- `package-lock.json` 提交入 git；`node_modules/` 不入库。
- 完全断网备选（PLAN 原案）：整目录拷贝 `node_modules/`，或零构建静态 HTML。
- **网络经验**：npm registry 直连可能长时间无输出/超时（本机实测 5 min 超时）；带 `HTTPS_PROXY=socks5h://127.0.0.1:$PORT`（ally 隧道）后 20 s 完成。crates.io / rust-lang.org 直连可用。
