# 手测清单（manual test checklist）

> 用法：勾选框逐项手测；每项写清「怎么测」和「期望」。测到问题 → 在对应 map 下新开 bug 票（标题格式：`手测 bug：<现象>`），不要在旧票里追记。
> 环境准备：`RSTXT_HOME=/tmp/rstxt-manual npm run tauri dev`（**用临时数据目录**，别污染真实 `~/.rstxt/`）；语料在 `fixtures/corpus/`（PDF 用 `scripts/generate-pdf-fixtures.py` 重新生成，生成器不要放进语料目录）。
> 归档说明：本文件只保留待办项；历史快照（含全部已通过项）见 `docs/manual-test-checklist-archive.md`。套件脚本一律以快照文件为事实源，本文件不参与身份定位。
> 最后更新：2026-12-19（精简：删除已完成项、纯 UI 项和已归档章节）。

## B. 正在开发，合并后按此复测

- [ ] **#299 扫描件 PDF / 无文本层 / 图片组（非 UI：旧库清空重建至 v4 + 扫描/索引语义）**：Windows 原生 release 产物（`npm run tauri build`；devUrl 不算）用临时 `RSTXT_HOME` 扫一份扫描件 PDF 与一份空白 PDF（`fixtures/corpus/pdf/image_only.pdf` 与 `blank_no_images.pdf` 可作样本），并另拿一个 `user_version` 1–3 的旧库启动：它会把 `files` / `unsupported_ext` / `unsupported_file` 三张表清空重建为 v4，旧行不保留，随后从磁盘全量重扫再确认搜索。期望：①扫描件 PDF 按**文件名仍可搜**、正文为空；②「未索引文件」→ 图片组出现该行并标注「扫描件 / 无文本层」，chip 计数与下钻行数一致（翻页不重不漏）；③空白 PDF 不出现在图片组；④两份 PDF 都不出现在 coverage 账本，图片组无 jpg/png 被误标；⑤旧库旧行不保留，重建后行数与磁盘实际文件一致、搜索正常，非 PDF 文件的 `no_text_layer` 恒 0。

- [ ] **#323 第一个 CPU 离线 OCR 插件（RapidOCR / ocr-rapidocr，非 UI：在线补齐、离线全打包、Windows 渲染路径、派生失败账本）**：Windows 原生 release 用临时 `RSTXT_HOME`，先确认设置页出现 `ocr-rapidocr`；① 默认在线补齐：尚未补齐时状态显示缺失组件，勾选启用先弹「临时联网 + 锁定 URL 下载 + SHA-256 校验」确认，拒绝则零请求且不启用，确认后补齐成功可启用并保存（服务重启）；断网/哈希错/网络中断要有明确错误与可重试入口；② 离线全打包：用 `scripts/package-ocr-offline.py` 产出的目录，经设置页「导入离线包」按钮（或等同的幂等拷贝）装入 `<RSTXT_HOME>/plugins/ocr-rapidocr/` 后全程断网启用/扫描/识别零请求，结果与在线补齐一致；③ 扫含中文 PNG 与扫描件 PDF：文字可搜且预览/片段来自派生 shard，PDF 经插件内 pypdfium2 渲染文本层即可读；④ 失败/超限时失败面板、CSV、coverage 中 `fail_detail` 带 `[ocr-rapidocr]` 且 `files_failed` 与 `unsupported_file` 不相加，卸载不动数据目录。触发词：OCR 插件 / ocr-rapidocr / 在线补齐 / 离线打包 / 派生文本 / pypdfium2。改动文件：`plugins/ocr-rapidocr/`、`scripts/package-ocr-offline.py`、`crates/plugins/src/host.rs`、`crates/app/src/ipc/plugins.rs`、`crates/app/src/ipc/settings.rs`、`crates/app/src/lib.rs`、`frontend/src/components/SettingsPanel.vue`、`frontend/src/i18n.ts`。

- [ ] **Release Windows OCR 离线包下载与内网导入（非 UI：发布产物）**：从 `v*` Release（GitHub 与 cnb.cool 镜像）下载 `ocr-rapidocr-<VERSION>-windows-x86_64-offline.zip` 及同名 `.sha256`，核对摘要；解压后应得到单个插件目录（根含 `manifest.toml`、`components.json`、`runtime/.installed/*.sha256`），在 Windows 原生 release 用临时 `RSTXT_HOME` 经设置页「导入离线包」选择该文件夹，全程断网启用并扫描含中文 PNG，期望校验通过、导入成功、零外网请求且识别结果与在线补齐一致。触发词：OCR 离线包 / release 产物 / 内网导入。改动文件：`.github/workflows/release.yml`、`scripts/package-ocr-offline.py`。

- [ ] **Release macOS arm64 OCR 离线包下载与内网导入（非 UI：发布产物）**：从 `v*` Release（GitHub 与 cnb.cool 镜像）下载 `ocr-rapidocr-<VERSION>-macos-arm64-offline.zip` 及同名 `.sha256`，核对摘要；解压后应得到单个插件目录（根含 `manifest.toml`、`components-macos-arm64.json`、`runtime/.installed/*.sha256`），在 macOS Apple Silicon 原生 release 用临时 `RSTXT_HOME` 经设置页「导入离线包」选择该文件夹，全程断网启用并扫描含中文 PNG，期望校验通过、导入成功、零外网请求且识别结果与在线补齐一致。触发词：OCR 离线包 / macOS / release 产物 / 内网导入。改动文件：`.github/workflows/release.yml`、`scripts/package-ocr-offline.py`。

- [ ] **插件卸载：持久标记 + 目录删除 + 索引保留（非 UI：config.toml 新增字段 / 插件目录删除 / 服务重启）**：用临时 `RSTXT_HOME` 先把 `ocr-rapidocr` 补齐（在线或离线包）并启用、扫过含中文 PNG。设置页插件卡点「卸载插件…」：① 确认框列明删除范围（插件目录 + 运行组件 + 启用状态与设置项）与保留项（已索引的 OCR 文字、其他插件、索引库），未勾选确认项时确认按钮不可点；有待识别文件时框内出现警示；② 确认后插件卡片消失、提示释放空间，`<RSTXT_HOME>/plugins/ocr-rapidocr/` 整个目录被删除，config.toml 出现 `plugins_uninstalled` 标记且 `[plugins.ocr-rapidocr]` 段消失；③ **重启应用后插件不再出现、也不被重新下发**（核心：删目录不会复活）；④ 已索引 PNG 的 OCR 文字仍可搜到（索引未动）；⑤ 重新在线补齐/导入离线包后插件恢复且标记清除，可再次启用。故障场景：插件进程占用文件时删除失败要有明确错误、可重试、不留半删状态。触发词：插件 / 卸载 / 残留 / plugins_uninstalled。改动文件：`crates/service/src/config.rs`、`crates/app/src/ipc/plugins.rs`、`crates/app/src/ipc/settings.rs`、`crates/app/src/ipc.rs`、`crates/app/src/lib.rs`、`frontend/src/components/SettingsPanel.vue`、`frontend/src/ipc.ts`、`frontend/src/i18n.ts`。
  - Mac 侧已部分验证（2027-01-02，`sandbox.excludedCommands` 绕沙箱后跑 debug 二进制）：预置 `[plugins_uninstalled]` 标记 + 仅含 manifest 的插件目录启动，目录保持原样、未被重新下发完整骨架（③ 的下发跳过分支）；对照组（无标记全新目录）正常启动。①②④⑤ 的完整 UI 流程与 Windows 文件占用路径仍待真机手测。

## #329 插件管理页：精确重抽旧文件（非 UI：索引重抽）

- [x] **#329 启用/改参后「补识别旧文件」精确重抽（触发词：插件 / 补识别旧文件 / plugins.log / 旧文件；改动文件 `crates/plugins/src/host.rs`、`crates/plugins/src/manifest.rs`、`crates/service/src/scanner/extract.rs`、`crates/service/src/service/queries.rs`、`crates/app/src/ipc/plugins.rs`、`crates/app/src/ipc/settings.rs`、`crates/app/src/lib.rs`）**：Windows 原生 release 用临时 `RSTXT_HOME`，先把 `ocr-rapidocr` 离线包补齐并关闭；扫含中文 PNG 与扫描件 PDF 的目录（此时图片进「未索引文件」图片组、扫描件 PDF 标「扫描件 / 无文本层」），另放一份普通文本与一份有文本层 PDF 作对照。再打开设置页「插件」节勾选启用、改参数并点「保存设置」，期望出现「有旧文件待识别」提示条与「补识别旧文件」按钮，且卡片显示「本次启动以来」处理/成功/失败/累计耗时与 `plugins.log` 最近错误摘要。扫描进行中按钮禁用、进度条可见。点「补识别旧文件」后期望：仅图片与无文本层 PDF 被重新识别并可搜到 OCR 文字，普通文本与有文本层 PDF 的索引/正文不变、不重建全库；再次点保存不再出现提示条。故障场景（人为破坏 sidecar 触发 `faulted:` / 引擎报错 `engine_error:`）期望计数失败数增加、错误摘要出现在卡片，点「打开日志文件」能打开 `<RSTXT_HOME>/logs/plugins.log`。

- [ ] **#347 插件待重抽状态持久化与四态标签（非 UI：config.toml 新增字段 / 补识别旧文件 / 重启）**：Windows 原生 release 用临时 `RSTXT_HOME`，启用并改动一个内置插件（如 `ocr-rapidocr`）的参数后保存，确认「有旧文件待识别」提示条 +「补识别旧文件」按钮与「启用待重抽」单一颜色标签出现；关闭设置重开、再重启应用后提示条/按钮/状态仍在且默认分区不被强制跳转；扫描中按钮禁用；点「补识别旧文件」成功后清除，失败或 Busy 不清、其他插件不受影响；禁用插件后清除。触发词：插件 / 待重抽 / 补识别旧文件 / 重启。改动文件：`crates/service/src/config.rs`、`crates/service/src/service/queries.rs`、`crates/app/src/ipc/settings.rs`、`crates/app/src/ipc/plugins.rs`、`frontend/src/components/SettingsPanel.vue`、`frontend/src/ipc.ts`、`frontend/src/i18n.ts`、`fixtures/config/transition-vectors.json`。

## C. 待办（暂缓，等条件）

- [ ] 性能基准：1 万文件首屏 <1s、增量增删改正确性（测试数据够了再开票）

## D. 手测环境注意事项

- 改址相关测试务必带 `RSTXT_HOME` 起进程，避免写到真实数据目录。
- 生成器/脚本放 `scripts/`，**不要**丢进 `fixtures/corpus/`（会被索引搜到，污染结果）。
- vendor 相关改动后跑一次 AGENTS.md 的自检：`comm -23 <(find vendor -type f|sort) <(git ls-files vendor|sort)` 应无输出。

## Y. 隐私就地索引 阶段4 删除/移动/watcher 一致性与边界手测（#213 / #201 阶段 4 收口）

> 定案 A（#201）的收口阶段。阶段 1（#210）建库、阶段 2（#211）查询/报告 fan-out、阶段 3（#212）agent 双轨已落地；本阶段补齐**写入隔离**——就地 root 的正文/失败账本只进 `<root>/.rstxt-index/{index,meta.db}`，全局库一个行都不建（含只读跳过的 root，绝不回退全局），watcher 按路径把增删事件路由到对应就地库，目录删除=就地索引随目录消失。`RSTXT_HOME=/tmp/rstxt-manual npm run tauri dev`（Windows 原生检出 `D:\dev\rsTxtSearcher`）。隐私与数据落盘位置属自动化难判定项，须人工勾验；WSL 闸门（`cargo test` / `clippy`）只证明代码绿，不证明 Windows 原生窗口的实际结果。

- [ ] **#257 Windows junction 拼写下的就地库归属**：把一个就地库根配成 junction 路径，再在同一目标的真实拼写下搜索 / 预览其中一个文件 —— 结果与预览都必须由就地库服务、不回退主库；主库侧若有旧行应已被清掉。触发词：就地库 / junction / 归属。
- [ ] **#275 Windows verbatim `\\?\` 前缀下的就地库归属**：junction 配就地库根，事件 / 预览路径用普通拼写（`canonicalize` 返回 `\\?\D:\...` 逐字路径时），搜索与预览必须由就地库服务、不回退主库；最长匹配仍按配置拼写长度。触发词：就地库 / junction / 归属 / verbatim。

## AP. 启动自愈：空索引 + 陈旧 registry 基线（就地索引搜不到，2026-12-04）

> 启动自愈（#259 起收敛为 `DerivedPair::repair_all`，三类稳定码）：schema 匹配但 Tantivy 索引 0 文档、而 `meta.db` 仍有 `status=indexed` 行时，把 index/ 与 meta.db 一起 wipe，让启动扫描全量重建；`index/` 整个丢失但 meta.db 残留 indexed 基线的情形同样 wipe 基线。core 单元测试 + service 端到端测试（含红→绿）只证明代码绿，**不声称已真机验证**。本节 checkbox 未逐项 PASS 前不得视为已验证。
- [ ] **① 就地库空索引自愈（触发词：就地索引 / 搜不到 / .rstxt-index / 重启；改动文件 `crates/core/src/schema.rs`）** — Windows 原生检出 `D:\dev\rsTxtSearcher` 以 `RSTXT_HOME=D:\tmp\rstxt-manual` 重新编译启动（本次含 Rust 改动，不能靠 HMR），用 `D:\work\材料` 当前状态（`index/meta.json` 的 `segments=[]`、meta.db 有 204 条 indexed）直接重启，等首轮全量扫描结束，再搜此前搜不到的词。
  期望：启动时 `logs/startup.log`（或终端）出现「empty index with a stale files baseline」；`<root>/.rstxt-index/index/` 重建出 segment 文件、meta.db 重建，同一关键词的命中来自就地库，不再全是 0 命中。
- [ ] **② 不误伤合法空库（触发词：全 failed / 空索引 / 不重扫；改动文件 `crates/core/src/schema.rs`）** — 用一个所有文件都解析失败的扫描根（meta.db 只有 `status=failed` 行、索引 0 文档），重启两次。
  期望：不触发 wipe，启动日志不出现上述自愈行，重复启动不做全量重扫。
- [ ] **③ 派生对修复三入口收敛 + startup.log 码口径（触发词：无索引 / 陈旧基线 / 主库首启重建 / 就地库 index 丢失 / startup.log；改动文件 `crates/core/src/schema.rs`、`crates/service/src/service.rs`、`crates/app/src/ipc.rs`）** — Windows 原生检出 `D:\dev\rsTxtSearcher` 重新编译启动（Rust 改动不能靠 HMR）：(a) 删掉 `%RSTXT_HOME%\index\` 保留 meta.db → 重启后主库全量重建，`%RSTXT_HOME%\logs\startup.log` 出现 `no-index-stale-baseline: …` 行；(b) 删掉 `<就地根>\.rstxt-index\index\` 保留其 meta.db → 重启后就地库重建，`<就地根>\.rstxt-index\logs\startup.log` 出现同名 code 行；(c) 把某个就地根改名/删除后重启 → 只跳过、不报错、绝不把该根写进全局库，其它库照常启动。
  期望：三类修复各写一行 `<code>: <message>`（`no-index-stale-baseline` / `schema-drift` / `empty-index-stale-baseline`），`config.toml` 不被改写、旧目录不自动删；一致时严格 no-op（不重建、不写日志）。

## BC. 扩展索引插件宿主 seam（#319 / #324 定案）

- [ ] **① 自动发现、默认关闭、启用后重建索引（触发词：插件 / plugins / 设置页启用 / 服务重启 / 派生文本；改动文件 crates/plugins/、crates/parsers/src/lib.rs、crates/service/src/scanner.rs、crates/service/src/service.rs）** — Windows 原生 release 用临时 RSTXT_HOME 与一个自研 sidecar 插件目录 RSTXT_HOME/plugins/<id>/（manifest.toml + 可执行文件），先不启用：图片与扫描 PDF 不产生派生文本、不写 files 行也不写 coverage；设置页勾选启用后保存（提示「已保存，服务已按新设置重启」），再扫一张含中文的 PNG 与一份扫描件 PDF。期望：OCR 文字可精确/模糊搜到、命中片段来自派生 shard、预览显示派生文本，且结果仍是一文件一行；查询阶段不启动插件进程，RSTXT_HOME/logs/plugins.log 无新增行。
- [ ] **② 插件诊断不进 #98 账本（触发词：plugins.log / 握手 / protocol_version / 失败面板）** — 把 manifest 的 protocol_version 改成与宿主不一致后启用并扫描：期望 RSTXT_HOME/logs/plugins.log 出现 faulted 诊断行，「失败与覆盖度」面板不出现该图片/扫描件的失败行、coverage 计数不增加；修回版本并重启后可正常派生。

## Vue 3 前端迁移（重构分支，待 Windows 真机手测；2026-12-19 验证延后）

> 自动检查已通过：前端 `tsc + vite build`、82 个纯函数测试，以及无头浏览器 mock 下的主界面/预览/设置/失败面板基本交互。以下为需要在 Windows 原生窗口、真实 IPC 与真实语料上确认的条目（未勾之前不视为真机验证通过）。

- [ ] **① 主搜索界面（Vue 3 `App.vue`）** — 输入关键词回车/点搜索出结果；表头排序三态并回顶；结果很多时滚动正常；精准/模糊切换、正则置灰；清空输入立即清空；语法错误红色提示；正常查询显示查询结构并可展开/收起；`?` 帮助弹层与示例搜索、点外/Esc 关闭；文件名/目录筛选防抖；筛选面板悬停/点击锁定/点外/Esc/窄屏遮罩关闭；类型分组、扩展名多选（搜索/全选/清空）、时间预设与起止、排除开关、chips 删除与清空全部；分隔条拖动/双击居中/键盘与窄屏布局；状态栏状态与失败徽章。
- [ ] **② 预览窗（Vue `PreviewPane.vue`）** — 点击结果打开文本/表格预览；搜索词黄色高亮、`⌃/⌄`、F3/Shift+F3；预览内查找绿色高亮、计数、上下与清除；命中/分布/共现工具面板与跳转；表格表头行设置；自动换行开关与持久化；打开文件/所在目录及其失败提示；滚动到底继续加载；PDF 文本层提示；无内容/错误占位；切换结果时旧响应不串页。
- [ ] **③ 设置面板（Vue `SettingsPanel.vue`）** — 打开/关闭、TOC 折叠展开与滚动高亮；扫描根增删、就地索引开关确认；排除目录/模式 textarea、跳过隐藏文件；存储目录显示/打开、旧目录/残留指针行、改址（取消/同路径/保存失败/延后重启锁定）；主题/语言/热键输入、录制、清除与冲突预检提示；监控开关、扫描间隔、右键菜单、插件启用与选项；立即扫描与状态刷新；开机自启切换与失败提示；保存成功提示、dirty 状态与保存后重建表单不丢提示。
- [ ] **④ 未索引/失败面板（Vue `FailuresPanel.vue`）** — 徽章打开/关闭、扫描中 Busy 文案、五个分组 chip 与计数；切换分组下钻、分页、空组提示；行信息（失败时间/修改时间/大小/原因/详情/扫描件 PDF 标注）；打开文件/所在目录；加密行解锁弹窗（空密码、错密码、成功、忙碌、Esc 取消）；解析组重新解析与结果行；导出 CSV 成功/取消/失败提示及路径按钮；关闭后重开不残留上次结果行。
- [ ] **⑤ 跨面板** — 语言切换同时刷新主界面/预览/设置/失败面板；主题切换即时生效；关闭重启后语言/主题/扫描设置/自动换行保留；窄窗口下筛选抽屉、设置与失败抽屉的打开/关闭/滚动互不影响。

## #345 索引进度条取消（方案 C）

> 非 UI 索引行为变更：取消只停当前这一轮，已入库保留、跳过删除清理，watcher 与定时调度照常。用临时 `RSTXT_HOME` 手测，触发词：取消索引 / 取消扫描 / 进度条 / 继续扫描；改动文件 `crates/service/src/`、`crates/app/src/ipc/`、`frontend/src/App.vue`。

- [ ] **#345 扫描中取消、已入库可搜、继续扫描补齐** — `RSTXT_HOME=D:\tmp\rstxt-cancel` 配一个大目录（数千文件）启动应用，扫描进行中点 `#progress-bar` 右端「取消」，并在取消前删除一个已入库文件。期望：无确认框，文字变「正在取消索引…」且按钮禁用；最终事件后进度条消失，状态栏约 8 秒显示「索引已取消 · 已入库 N 个文件，剩余文件下次扫描继续」+「继续扫描」，N 与该轮实际入库数一致；已入库文件立即可搜；点「继续扫描」后补齐剩余文件并清理刚才删除的文件；取消后新建/改动文件仍被 watcher 入库；重启无残留状态。