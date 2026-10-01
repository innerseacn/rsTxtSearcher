# 离线环境准备清单（PLAN Step 0）

> 状态：2026-10-01 本机（macOS 26.7.1 / Apple Silicon）验证通过。本文档随 Step 0 收尾持续补全（vendor / npm 节见下）。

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
- 待 Step 0 收尾补充：vendor 命令、`.cargo/config.toml` 源替换、`--offline` 验证结果。

## npm 离线策略

- 待 Step 0 收尾补充：验证结论（npm cache 路径 `npm ci --offline`）。
