# Step 6 系统集成边界：托盘常驻 + 热键唤起 + 自启插件 + `rstxt://` URL scheme + 单实例转发

2026-10 定案（票 #108，grilling 轮，用户逐项拍板）。背景：原始方案 Step 6 列了五项系统集成——托盘图标（含索引状态✓）/ 全局热键唤出 / 开机自启 / 目录右键「在此搜索」/ 应用命令行参数。票 #107 是本轮的 map。

## 决策

1. **本期范围**：做托盘图标、全局热键唤出、开机自启、应用命令行参数（`--search` / `--ext`）。**不做** Finder 右键 appex —— 代之以注册的 **`rstxt://` URL scheme**（`rstxt://search?q=…&path=…&ext=…`），让其他应用/脚本能唤起搜索，Finder 端集成留到以后。
2. **依赖策略**：允许为 Tauri 官方插件新增 vendored crate（`tauri-plugin-global-shortcut` / `tauri-plugin-autostart` / `tauri-plugin-single-instance`），并按 `AGENTS.md` 跑 vendor 完整性自检 + CI 验证。托盘用 Tauri v2 内置 `tray-icon`（`vendor/` 已有该 crate，启用 feature 即可，不新增依赖）。
3. **平台口径**：macOS 优先。Windows/Linux 上对应入口隐藏或禁用，**代码保留 cfg 分支不写死**，跨平台时再补实现。
4. **单实例 + 转发**：命令行参数与 URL scheme 唤起时，若应用已在运行，用 `tauri-plugin-single-instance` 把参数**转发给已有实例**，由该实例聚焦窗口并执行；不允许多实例并行。
5. **托盘形态**：托盘**常驻**（菜单栏项），关闭窗口 = 隐藏到托盘，托盘菜单提供 打开窗口 / 暂停扫描 / 立即扫描 / 退出应用。状态用**菜单标题文字**表达（空闲 / 索引中 / 已完成 / 待处理 N），不用多套模板图。macOS 菜单栏标题长度受限，状态用短词。
6. **全局热键**：默认 **`CommandOrControl+Shift+Space`**，统一用 Tauri `global-shortcut` 的 accelerator 串语法（`CommandOrControl` / `Shift` / `Space`…），设置页可改；触发语义 = 唤起窗口 + 聚焦搜索框（窗口已开则聚焦已有窗口并把光标放进搜索框，不清空已有输入）。`Config.hotkey` 现默认空串（`crates/service/src/config.rs` 的测试断言「unset until Step6 wires it」），本期接上。
7. **开机自启**：用 `tauri-plugin-autostart`（macOS 写登录项、Linux 写 `.desktop`、Windows 写 Run 键），设置页给开关，开关状态从系统读回（用户手改也能反映）。
8. **与 #106 的分界**：应用自身的命令行参数**只做「唤起 UI + 预填查询/目录/扩展名」**；脚本化只读查询一律用独立二进制 `rstxt-agent`（已有 JSON 输出 + MCP）。两者不重叠。

## Considered Options

- **Finder appex（FinderSync 扩展）**：被否——需要独立 Xcode target、独立 bundle、签名与安装引导，成本与 CI 风险都高；原始方案里本来就标为「可选」。替代路径 = `rstxt://` URL scheme（用户已在决策轮拍板）。
- **只做「访达右键复制路径 → 应用内粘贴」**：被否——不够一键，放弃 URL scheme 的通用调用价值。
- **URL scheme 只支持 `rstxt://search?q=…`**（不带 path/ext）：被否——目录与扩展名限定是搜索器的高频动作，CLI 侧也已有 `--ext` 的对应物，统一成一个 search 动作 + 三个可选参数。
- **不引入任何新 crate（严格 vendor 零变化）**：被否——手写 macOS Carbon 热键只覆盖 macOS，自启/单实例无内建等价物；官方插件纯 Rust、可 vendor、CI 可验。
- **托盘用多套模板图标区分状态**：被否——需新增 PNG/icns 资源且受 macOS 模板图着色规则约束；菜单标题文字零资源成本。
- **托盘临时出现（仅扫描中/失败时）**：被否——与「后台常驻、随时热键唤起」的 Step 6 目的冲突。
- **热键只唤起窗口不碰搜索框焦点**：被否——用户拍板要「唤起 + 聚焦搜索框」。
- **不设默认热键（必须用户先配置）**：被否——功能默认不可见，不手测就发现不了；定 `CommandOrControl+Shift+Space` 避开常见键位。
- **自启只做引导文案（不写系统位置）**：被否——`tauri-plugin-autostart` 是官方方案，且能读回真实状态。
- **多实例（每次启动各开窗口）**：被否——与托盘常驻 + 索引目录争用（meta.db 写入互斥）；且脚本化调用时用户拿不到结果。
- **只在冷启动生效、运行中直接退出**：被否——脚本化调用体验差。
- **应用也提供 `--json` 只读输出**：被否——与 #106 的 `rstxt-agent` 功能重叠；`rstxt-agent` 已有 JSON 输出 + MCP 双轨。

## Consequences

- `crates/app/Cargo.toml` 会新增三个官方插件依赖，`vendor/` 与 `Cargo.lock` 随之变化 —— 必须跑 `comm -23 <(find vendor -type f|sort) <(git ls-files vendor|sort)` 自检 + CI 验证（`.cargo/config.toml` 用 vendored sources，crates-io 已被替换）。
- `Config.hotkey` 从「空串 = 未设置」变成「有默认值」，`crates/service/src/config.rs` 里的断言 `cfg.hotkey == ""` 需随本期更新为新默认值语义。
- 关闭窗口不再退出应用 → 前端与窗口生命周期语义变化（隐藏而非销毁），退出只从托盘菜单发生。
- 应用需要注册 `rstxt://` URL scheme（macOS 需 `Info.plist` 里的 `CFBundleURLTypes`，Tauri 侧在 `tauri.conf.json` 配置），冷启动时也要处理「启动即带 URL/参数」的情形。
- 四个实现面（托盘 / 热键 / 自启 / 参数+URL）**共用 `crates/app/src/lib.rs` 与根 `Cargo.toml`** → 必须串行或先做骨架票隔离文件冲突（见 map #107 的排布）。
- 术语与既有约定见 `GLOSSARY.md`；本轮只落决策，实现另开执行票。

## 后续状态（2026-11-07）

本 ADR 的决策正文是 2026-10 的历史快照，不予改写。决策 3「macOS 优先，Windows/Linux 上对应入口隐藏或禁用」已两次更新：ADR-0006（2026-11-01）改为 Windows 原生成品、托盘/热键/单实例启用；随后 #121 / #122 / #123（2026-11-07）在 Windows 侧补齐 `rstxt://` 协议注册、HKCU 开机自启与 Explorer 右键菜单，对应入口不再隐藏或禁用。当前口径见 `AGENTS.md` 与 ADR-0006 的「后续状态」段。

## 后续状态（2026-11-19）

决策 5「状态用菜单标题文字表达」已调整：菜单栏图标旁不再显示状态标题文字（`crates/app/src/tray.rs` 不再调用 `set_title`），索引状态改由**悬停 tooltip** 表达（空闲 / 索引中 / 已完成 / 待处理 N，zh/en 跟随 `config.language`），1s 刷新线程与状态映射机制保留。理由：用户希望菜单栏只留图标、去掉旁边的文字，同时保留悬停可读的状态。硬去掉，不加 config 开关。Windows 托盘本无标题，行为不变。改动由 #198 跟踪，历史手测项见 `docs/manual-test-checklist-archive.md`。
