# Windows 原生成品、WSL2 开发壳与延迟平台能力

2026-11-01 定案（grilling 轮，用户逐项拍板）。背景：项目原先在 macOS 上开发；现在要在 Win11 + WSL2 机器上继续开发，最终成品仍需包含 macOS 版。本轮只解决 Windows 首跑与开发拓扑，macOS 安装包/签名后置。

## 决策

1. **Windows 是原生成品（Windows native build）**：交付物是 Win32 + WebView2 桌面应用，索引 Windows 盘符与普通 UNC 路径。WSL2 只作为开发壳（`WSL2 开发壳`），用于 Rust 测试、clippy、脚本和前端构建；不发布 Linux 版，也不把 WSLg 里的 Linux GUI 当作 Windows 成品。
2. **双检出（Dual checkout）**：Windows 侧检出 `D:\dev\rsTxtSearcher` 负责 `npm run tauri dev` 与原生 MSVC 构建；WSL 侧保留 `~/work/rsTxtSearcher` 负责 Linux 测试与前端构建。两边通过 git 同步，不跨文件系统构建（`\\wsl$\` / `/mnt/c` 上的 cargo 构建不作为常规路径）。
3. **Windows 首版范围**：扫描、搜索、预览、托盘常驻、全局热键、单实例转发。**延迟平台能力（Deferred platform capability）**：`rstxt://` URL scheme 与开机自启在 Windows 首版不做，设置页隐藏自启开关；后端命令与 config 字段保留，macOS 继续使用。
4. **macOS 代码保留、构建后置**：本阶段不删除、不改变 macOS 专属入口（`Info.plist`、`RunEvent::Opened`、LaunchAgent 自启）。不跑 macOS CI、不做 macOS 安装包/签名；等用户在 Mac 机器上验证，再进入 Mac 发布阶段。
5. **发布目标（后置）**：Windows 10 1809+ x64，NSIS per-user；macOS 12+ universal（arm64 + x86_64），`.dmg`。MSI、签名/公证本轮不做。
6. **Windows 路径同一性（v1）**：注册表/索引键仍使用**配置拼写**做显示与主键，但 Windows 上的前缀比较改为大小写不敏感（修盘符大小写、junction 解析差异）；不引入文件 ID（卷序列 + 文件索引）。`skip_hidden` 继续按点前缀判定，不读 Windows hidden 属性；默认排除名单补 `$RECYCLE.BIN` 与 `System Volume Information`。
7. **Windows 原子替换**：`write_pointer` 与迁移时的 `config.toml` 覆盖改用 `MoveFileExW(MOVEFILE_REPLACE_EXISTING)`；Windows 上 `std::fs::rename` 不覆盖已存在目标，不能继续用。
8. **CI 范围**：Ubuntu + Windows 每次 push/PR 跑 `npm ci && npm run build`、`cargo build/test/clippy --offline`；macOS job 后置；release workflow 暂不建立。

## Considered Options

- **Windows 从 WSL 交叉编译（cargo-xwin）**：否。编译能过也不等于能可靠产出 NSIS/MSI、WebView2 运行时与签名链；原生 Windows 构建是可验证的主路径。
- **单检出放在 Windows 盘、WSL 通过 `/mnt/c` 构建**：否。9p/DrvFs 上的 cargo 构建明显变慢，且权限/大小写行为与原生 Linux 不同；双检出的同步成本可由 git 消化。
- **只保留 WSL 里的 Linux 版，不发布 Windows 原生版**：否。用户要的是 Windows 成品；Linux 版只在 CI/开发中做回归。
- **Windows 首版补齐 `rstxt://` 与开机自启**：否。URL scheme 需要 Windows 注册表或 deep-link 插件，自启需要额外手测；先把可交互的 Windows 开发版跑通，再按 ticket 补。
- **用文件 ID 做 Windows 路径同一性**：否（v1）。需要额外 Win32 调用与迁移；先修大小写/junction 这两个高频差异，长路径和硬链接等边界留到后续。
- **现在就做 Windows/macOS 安装包与签名**：否。功能开发优先；签名证书与 macOS runner 成本不应阻塞首跑。
- **macOS 阶段完全冻结、允许编译破坏**：否。保留 cfg 分支与现有入口，避免 Mac 阶段一次性修大量回归。

## Consequences

- `crates/core` 新增 Windows 专用 `windows-sys` 依赖（已在 `vendor/`，只增加依赖边，不新增 crate）；`Cargo.lock` 记录 `rstxt-core` 对 `windows-sys 0.59.0` 的依赖。
- 新增 `.gitattributes`：源码 LF、`vendor/** -text` 保护 cargo vendor checksum；Windows 检出需 `core.autocrlf=false`。
- `docs/agents/domain.md` 与 `GLOSSARY.md` 记录术语；`AGENTS.md` 环境段落改为 WSL2 + Windows 双环境；手测清单新增 Windows 首跑区。
- 没有 macOS CI 意味着 macOS 编译回归只能在 Mac 上发现；本阶段靠保留 cfg 分支和不触碰 macOS 入口控制风险。
- Windows 安装包、`rstxt://`、开机自启、签名/公证、macOS CI/安装包各自留独立 ticket；本 ADR 不把它们纳入首跑。
- 与 ADR-0005 的关系：ADR-0005 的「macOS 优先、Windows/Linux 入口隐藏或禁用」在本阶段更新为「Windows 原生成品、托盘/热键/单实例启用，URL scheme/自启延迟」。

## 后续状态（2026-11-07，票 #121 / #122 / #123 / #126）

本 ADR 的决策正文是 2026-11-01 的历史快照，不予改写；下面只记录其后续兑现情况，供读者对齐现状（当前口径以 `AGENTS.md` 为准）。

- 决策 3 与 Considered Options「Windows 首版补齐 `rstxt://` 与开机自启：否」所列的三项延迟能力，已由独立执行票在 Windows 侧落地：#121 注册 `rstxt://` 协议键（仅 release 构建）并用 `parse_argv` 统一 URL/argv 漏斗；#122 用 HKCU `Run` 值实现开机自启，设置页自启开关不再隐藏（显隐改由后端 `platform()` 决定）；#123 实现 Explorer 右键「在此搜索」两棵 HKCU 键（`Config.context_menu` 默认开）；#126 落地 per-user NSIS 打包（`tauri.windows.conf.json`）、离线工具链预置与卸载钩子。
- 因此「设置页隐藏自启开关」「Windows 首版不做」不再是当前事实；决策 3 / 决策 9 / 决策 21 / 决策 32 / 决策 33 描述的是当时的范围取舍，不是现状。GLOSSARY 的「延迟平台能力」词条同理保留作为历史术语。
- 这些实现绝大多数位于 `#[cfg(windows)]` 模块（`shell_integration.rs` / `context_menu.rs` 的 Windows 分支 / NSIS 钩子），WSL 的三闸（cargo test/clippy/npm build）不编译也不链接它们；Windows 原生构建、注册表读写、安装/升级/卸载、菜单显示仍属 Windows 手测，历史验收记录见 `docs/manual-test-checklist-archive.md` E/L 区，不能由 WSL 绿灯推定验收通过。
- 决策 32「各自留独立 ticket」的排布已兑现；ADR-0005 决策 3 的「macOS 优先、Windows/Linux 入口隐藏或禁用」也随上述票在 Windows 侧解除。
