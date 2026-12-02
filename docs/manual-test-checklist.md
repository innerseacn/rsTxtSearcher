# 手测清单（manual test checklist）

> 用法：勾选框逐项手测；每项写清「怎么测」和「期望」。测到问题 → 在 map #25 下新开 bug 票（标题格式：`手测 bug：<现象>`），不要在旧票里追记。
> 环境准备：`RSTXT_HOME=/tmp/rstxt-manual npm run tauri dev`（**用临时数据目录**，别污染真实 `~/.rstxt/`）；
> 语料在 `fixtures/corpus/`（PDF 用 `scripts/generate-pdf-fixtures.py` 重新生成，生成器不要放进语料目录）。
> 归档说明（2026-12-02）：已通过条目已移出本文件，仅保留待办项；完整快照（含全部 `[x]` 通过项）见 `docs/manual-test-checklist-archive.md`。
> 套件脚本（backend_coverage 的 116 个稳定身份 A.1/B.46 等按节内序号定位、coverage、gui_coverage、windows_coverage）一律以快照文件为事实源，本文件不参与身份定位。批量标记非逐项人工复测，未做的实测仍以快照里的原始「怎么测/期望」为准。

最后更新：2026-10-22（#116 应用命令行参数 `--search/--ext/--path` + `rstxt://` URL scheme + 单实例转发：B 区新增 4 条复测条目（冷启动预填 / 重复启动不新起进程 / URL 两场景 / 非法 URL 提示）；#106 CLI/MCP 只读双轨：`rstxt-agent` 子命令 + 手写 JSON-RPC stdio，B 区新增复测条目；#98 失败上报增强：不支持格式按扩展名聚合 + 逐文件时间戳 + CSV 导出（Phase A）：双分区面板 + 下钻分页 + 两分区各自导出 CSV + 扫描汇总行，B 区新增复测条目，并修订 #97 条目③「静默跳过」的口径（改为出现在「不支持格式」分区）；#99 运行期 watcher 开关「实时监控文件变化」（配置持久化 + 秒级开关 + 重启保持 + 旧配置默认开启）：B 区新增复测条目；#93 计数行下界口径「≥ N · 结果过多，请细化查询」+ zh/en 双语：B 区新增复验条目；#88 设置抽屉 720px + 全分区折叠 + TOC 展开跳转：B 区新增复测条目；#76 T9 结果内排除：6 维度排除极性 + `≠ ` chip 前缀，B 区新增复测条目；#86 取消结果行悬浮预览：B 区「悬停片段弹层（#40）」与「snippet 按需 IPC（#74/T7）」两条作废；#75 T8 语法速查面板 `?` + 人话解释：B 区新增复测条目；#73 结果筛选器：工具栏 + 展开面板 + 条件 chips（6 维度）+ 扩展名分组定稿 + `SearchOptions.{mtime,categories,dir}`/`SearchReq.filters` 退役；#71 全量结果集 + 全客户端排序 + 删无限滚动 + #54/#55 保存重启异步化 + #60-#67 自动化测试轮：排序下推/数据目录改址/csv-tsv/PDF去截断/高亮/预览截断/语法模式/过滤设置 + #81 跳过隐藏文件管到根级 .dotfile + #72 查询语言删 `ext:` 原子 + #83 全局字体换系统栈 + #84 符号链接扫描根去重）

自动化覆盖（本项后端部分，UI 呈现仍需手测）：`crates/service/tests/symlink_roots.rs` 四个用例 —— `symlinked_root_yields_one_registry_row_per_file_across_walk_and_notify`（walk + notify 同一文件恰好一行）、`deleting_through_a_symlinked_root_leaves_no_registry_row`（删除不留行）、`rescan_of_a_symlinked_root_stays_idempotent`（重扫一致 + 清扫删掉轮次间删掉的文件）、`a_legacy_duplicate_row_is_swept_by_the_next_full_scan`（旧版本写入的重复行由下轮全量扫掉，无数据迁移）。单跑：`cargo test --offline -p rstxt-service --test symlink_roots`。



## B. 正在开发，合并后按此复测







- [ ] **搜索改提交制（回车 /「搜索」按钮才发查询）** — `RSTXT_HOME=/tmp/rstxt-manual npm run tauri dev`。怎么测：① 逐字输入一个词，**输入过程中不发查询**（状态栏耗时不变、不闪「加载中」、结果行保持原样，原先每个字触发一次 300ms 去抖查询）；② 回车 → 只发一次查询、结果更新；③ 再改几个字点新增的「搜索」按钮 → 同样只发一次；④ 把输入框删空 → **立即**回到空态「输入关键词开始搜索…」且无加载态（老行为保留，空查询分支不发 IPC）；⑤ 输入草稿后点 模糊/精准 → 按输入框当前文字（而非上次提交的词）重新查一次；⑥ 设置里切英文保存 → 按钮变「Search」、aria-label/tooltip 同步。
  期望：只有 回车 /「搜索」按钮 / 切换搜索模式 三条路径会发查询；按钮在深浅两套主题下都清晰可读（accent 底 + 面板色字）。
- [ ] **坏扫描根不再阻断启动（写入 `watcher.log`）** — 配置里保留一个解析不了的扫描根（已删掉的路径，或 `chmod 000` 的父目录，如 `/Users/innersea/case`）：① 应用**照常启动、窗口出现**（此前直接在 setup 阶段 panic `Failed to setup app: ... io: No path was found. about [...]`，窗口根本不出来）；② `~/.rstxt/logs/watcher.log` 追加一行 `cannot watch <root>: No path was found. ... (skipped)`，终端 dev 输出同步打印；③ 好根仍能搜到内容、文件改动仍实时更新。
  期望：坏根只记日志 + 跳过，好根索引与监听一切正常（自动化：`cargo test --offline -p rstxt-service` 里 `unwatchable_root_is_skipped_and_logged_not_fatal` / `unwatchable_scan_root_does_not_block_service_start`）。

  已由 cargo 测试覆盖（不再手测，#67）：
  - ① 时间档位**已改由前端客户端谓词承担**（票 #73）：后端 `SearchOptions.mtime` / `SearchReq.filters` 退役，`crates/core/tests/time_filter.rs` 与 `ipc.rs::time_filter_preset_bounds_map_to_inclusive_mtime_range` 随之删除；本地时区切日语义原样搬进 `frontend/src/filters.ts`（`startOfLocalDay`）。前端无测试运行器 → 该语义改为手测，条目在 B 区「结果筛选器 6 维度（#73）」的第 ⑤ 项（含 macOS 非 UTC 时区的 0:00–8:00 边界）。
  - ② skip_hidden 关闭后隐藏目录内容进入索引、重扫一致 — `crates/service/tests/hidden_files.rs`：`skip_hidden_on_prunes_hidden_directories_from_hits_and_registry`、`skip_hidden_off_admits_hidden_dir_contents_and_rescan_stays_identical`（含二次重扫 hits/registry 完全一致）、`skip_hidden_off_admits_a_hidden_nested_file_inside_a_visible_dir`。
  - ③ 根级 `.dotfile` 同样受开关约束（#81 修复，原 #67 留下的偏差）— 同文件：`hidden_root_dotfile_follows_skip_hidden`（开 → 不进 hits/注册表、关 → 进、再开 → 被下轮清扫掉）、`notify_events_for_hidden_paths_never_reach_the_index`（notify 增量事件走同一套规则，正对照 `live.txt` 先命中证明 watcher 活着）。

  第 3 档近 60 天滚动窗口即预期语义（#80 已关闭不修），手测不用管它（根级 `.dotfile` 的偏差已由 #81 修掉，不再是「不随本项手测结论」）。











## C. 待办（暂缓，等条件）

- [ ] UI 截图审计轮（等本清单 A/B 全绿后再排）
- [ ] 性能基准：1 万文件首屏 <1s、增量增删改正确性（测试数据够了再开票）

## D. 手测环境注意事项

- 改址相关测试务必带 `RSTXT_HOME` 起进程，避免写到真实数据目录。
- 生成器/脚本放 `scripts/`，**不要**丢进 `fixtures/corpus/`（会被索引搜到，污染结果）。
- vendor 相关改动后跑一次 AGENTS.md 的自检：`comm -23 <(find vendor -type f|sort) <(git ls-files vendor|sort)` 应无输出。
- `rstxt://` URL scheme（#116）**只在打包产物里注册**：Tauri 没有 scheme 配置项，只能把 `CFBundleURLTypes` 并进 bundle 的 Info.plist（`crates/app/Info.plist`）。所以 `npm run tauri dev` 下 scheme 不生效，验 URL 相关手测项必须先 `npm run tauri build` 打出 `.app` 再测。
## E. Windows 原生首跑（2026-11，ADR-0006）

- [ ] **工具链与基线（触发词：Windows / toolchain / 首跑）** — 在 Windows 侧检出 `D:\dev\rsTxtSearcher`（不是 `\\wsl$\` 路径），确认 `cargo -V`、`node -v`、`npm -v` 可用，`where link.exe` 指向 MSVC 的链接器（不是 Git 的 GNU link）；先跑 `cargo test --offline --workspace`、`cargo clippy --offline --all-targets -- -D warnings`、`npm ci && npm run build` 三条基线。
  期望：三条全绿；Windows 上 4 个 symlink 测试为 Unix-only，故 `cargo test` 计数为 439（Linux/macOS 为 443）。若 `link.exe` 报 GNU 版本，说明 VS Build Tools 的 VCTools workload 没装好，先修工具链，不要改代码绕过。
- [ ] **开发窗口 + 扫描/搜索/预览（触发词：Windows / tauri dev / 首跑）** — PowerShell 里 `$env:RSTXT_HOME='D:\tmp\rstxt-win'; npm run tauri dev`；设置页加一个临时根（放中英文 txt/md 各一个），点「立即扫描」，搜中文与英文词，点结果看预览。
  期望：窗口正常打开、中文不方框；扫描完成后能命中中英文；预览正文与行号正常；托盘出现。
- [ ] **托盘状态与关窗（触发词：Windows / 托盘 / 关窗）** — 扫描时悬停托盘图标看 tooltip；点窗口关闭按钮；再从托盘菜单打开窗口。
  期望：tooltip 显示「索引中 / 已完成 / 空闲 / 待处理 N」之一，不是固定 `rsTxtSearcher`；关窗只隐藏到托盘、进程不退；托盘「打开窗口」能恢复。
- [ ] **全局热键 + 单实例（触发词：Windows / 热键 / 单实例）** — 默认 `Ctrl+Shift+Space` 唤起并聚焦搜索框；先输入 `abc` 不提交，切到别的窗口再按热键，确认输入还在；再启动第二个实例（同一条命令）。
  期望：热键唤回并聚焦 `#q`，输入不丢；第二实例不新开窗口、不增加进程，已有窗口被唤到前台。
- [ ] **自启可用（触发词：Windows / autostart / 开机自启 / 静默启动 / 任务管理器禁用）** — 用 **release 构建**的安装包装好后（`rstxt://` 协议只在 release 构建注册、dev 版不写协议键；本票的自启 Run 值由设置页勾选即时写入、无 debug 门，dev 版同样会写），打开设置页「服务」分区。怎么测：① Windows 设置页应出现「开机自启」勾选框（显隐依据为后端 `platform()` 命令，非 `navigator.userAgent`）；勾选 → 即时生效 → 注册表 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` 出现值名 `rsTxtSearcher`、值形如 `"<exe 绝对路径>" --autostart`（exe 带引号、指向当前安装 exe、永不写 HKLM）；② 取消勾选 → Run 值消失，且 `HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run` 的同名值一并被删；③ 在任务管理器「启动」页手动把 rsTxtSearcher 设为「禁用」→ 重开设置页 → 「开机自启」勾选框如实显示为关（读回系统真实状态，不是缓存）；④ 注销后重新登录（或重启开机）→ 应用随 `--autostart` 静默自启：不弹主窗口、托盘出现、按全局热键 / 点托盘「打开窗口」能唤出窗口，扫描照常；从开始菜单手动启动仍正常显示主窗口。
  期望：① Windows 与 **macOS 仍出现**「开机自启」开关（macOS 走 `tauri-plugin-autostart`，行为不变；显隐依据后端 `platform()`，一次 IPC 失败也回落为显示、不把开关藏掉）；② Run 值带引号且指向当前 exe、关闭后消失、关闭顺带清 StartupApproved 同名值；③ 任务管理器手动禁用后读回为关；④ 自启不弹窗、托盘/热键/扫描照常、手动启动照常显示窗口。后端 `autostart_get/set` 命令保留、不报错。
- [ ] **Windows 路径大小写 + 增删改（触发词：Windows / 路径 / 大小写 / junction）** — 根用 `c:\...` 小写盘符配置，实际磁盘路径为 `C:\...`；扫描后在同一文件上做改名、编辑、删除，各等一轮 watcher。
  期望：同一文件只出现一行（不因盘符/大小写产生重复行）；改名/编辑/删除后结果正确更新，删除后无幽灵行；不出现重复的 registry 行。
- [ ] **CRLF + UTF-16LE BOM（触发词：Windows / CRLF / UTF-16）** — 放一个 CRLF 的 `crlf.txt`（含可搜中文）和一个 UTF-16LE 带 BOM 的 `utf16.txt`；扫描后搜中文并预览。
  期望：两者都能命中；预览行尾不显示 `\r`；UTF-16 内容正常解码（BOM-less UTF-16 仍按 binary 跳过，属已知策略）。
- [ ] **默认排除 + 存储迁移（触发词：Windows / RECYCLE.BIN / relocate）** — 根下放 `$RECYCLE.BIN` 与 `System Volume Information` 各一个文件；再在设置页把存储路径改到一个**已有 config.toml** 的目录，重启后确认配置被新目录覆盖且指针指向新目录。
  期望：两个系统目录不进入结果/覆盖度；迁移成功、旧目录保留；启动后索引在新目录重建。
- 已知限制（不在本轮验收）：>260 字符长路径、被 Office 独占锁定的文件（显示 failed 行即可）、`\\wsl$\` / WSL 内文件索引、UNC 网络盘的实时监控。


## F. 扫描问题归类（2026-11-01 真实语料修复，#127–#130）


## G. 预览行号常驻（2026-11-01 横向滚动修复，#135）


## H. 加密文件密码解锁（#130，2026-11-01）


## I. 统一滚动条样式（#138，2026-11-01）


## J. 预览自动换行（#139，2026-11-01）



## L. Windows 安装包（#126）

> 全部在 **Windows 原生检出 `D:\dev\rsTxtSearcher`** 上 hands-on 完成（WSL 侧只产出配置与文档，不产安装包）；产物路径 `crates/app/target/release/bundle/nsis/*_x64-setup.exe`。打包前先按 `scripts/offline-setup.md`「NSIS 工具链离线预置」铺好 `%LOCALAPPDATA%\tauri\NSIS`。安装器 per-user（`installMode: currentUser`），不弹 UAC。







## P. 扫描间隔并入服务分区 TOC 6→5（#171）

## M. 搜索结果区 / 预览区可拖动分隔条（#162）


## R. 未索引文件页「重新解析本组」（#173）


## N. 全局热键设置改为按键录制（#169）

## Q. 设置页 / 未索引文件页点击外部自动收起（#172）


## O. 全局热键前置冲突检测（#170）


## S. 筛选单一入口 hover 展开 / 锁定态视觉（#184 / #199/#208 / #246）

> 定案 A（#183，2026-11-11）：桌面 hover 打开 + 点击锁定（pin）+ 6px 几何桥接/移出宽限；#199/#208 把三胶囊重排为单一入口 `#f-toggle`（浮层内三个标签切名称/类型/时间，一次只开一个浮层）；#246 把锁定态从 2px 淡环改为 **accent 实底 + panel 字**（原型 A 的锁标按 2026-12-02 Windows 手测反馈去掉，实底是唯一区分信号），与未锁定 / hover / `.on` / 浮层展开 / `focus-visible` 五种视觉互不可混淆。零 Rust / 零 config / 零 ipc / 零 per-OS 分支。手感参数集中在 `frontend/src/main.ts` 一处具名常量（`HOVER_INTENT_MS=120` / `CLOSE_GRACE_MS=200` / `BRIDGE_PX=6` / `BREAKPOINT_PX=768`），不散落魔数；值降级为具名常量，手感由本节覆盖。`RSTXT_HOME=/tmp/rstxt-manual npm run tauri dev`（Windows 原生检出 `D:\dev\rsTxtSearcher`）。




## T. 深色主题 `--fg` 令牌根治（#196 / 承接 #195）

> 改动文件 `frontend/src/styles.css`（顶部两套深色板补 `--fg` + `color: var(--fg)`，原因徽标补 `prefers-color-scheme` 覆盖）。`RSTXT_HOME=/tmp/rstxt-manual npm run tauri dev`（Windows 原生 WebView2 实测）。两套主题路径都要覆盖：设置里显式选「深色」，以及选「跟随系统」并把系统切到深色。`npm run build` 绿不能单独证明可读性，必须在原生窗口看实际对比度。

## U. 未索引面板「扫描中」Busy 反馈 + 加密组空态 hint（#197）


## V. 隐私就地索引 阶段1 存储布局（#210）

> 定案 A（#201）：标记 root 的正文与失败账本都留在 `<root>/.rstxt-index/{index,meta.db}`，复制目录即带走索引、删除目录即索引消失。本阶段只建库 / 建配置 / 建排除规则；查询路由（阶段 2）、agent 双轨（阶段 3）、边界手测（阶段 4）尚未落地，故下列「正文不进全局库」须等后续阶段完成后才能最终勾选。`RSTXT_HOME=/tmp/rstxt-manual npm run tauri dev`（Windows 原生检出 `D:\dev\rsTxtSearcher`）。数据落盘位置属自动化难判定项，须人工勾验。


## W. 隐私就地索引 阶段2 查询与报告 fan-out（#211）

> 承接阶段 1（#210）的 `<root>/.rstxt-index/{index,meta.db}`。本阶段把单一 `IndexReader` 改为主库 + N 就地库的 ReaderSet：搜索 fan-out 后按 path 归并去重、预览按 path 定位库、失败 / 覆盖率报告读主 + N 就地 meta.db 合并。无就地库时行为与改动前逐项一致。WSL 闸门（`cargo test` / `clippy`）只证明代码绿，不能证明 Windows 原生窗口的实际结果；下列观感 / 正确性须人工勾验。注意：阶段 1 仍把就地 root 的正文写进全局库，跨库同 path 不重复依赖本阶段的按 path 去重；「正文不进全局库」的最终边界由阶段 4（#213）收口。


## X. agent 只读双轨支持多就地库（#212 / #201 阶段 3）

> 承接阶段 1（#210）的 `<root>/.rstxt-index/{index,meta.db}` 与阶段 2（#211）的 ReaderSet 归并。`DataPaths` 从 `config.toml` 的 `local_index_roots` 只读推导就地库目录，`rstxt-agent` CLI / MCP 的 `search`（及 `preview` 按 path 定位）fan-out 到主库 + N 就地库；全程只用 `open_index_reader` / `ReadOnlyRegistry`，无 `create_dir_all` / 无写 mtime / 无 `data-dir.log`。`stats` / `failures` 仍只读主库 `meta.db`（输出形状不变，本阶段不并多库账本）。零写 / 数据落盘属自动化难判定项，须人工勾验；WSL 闸门（`cargo test` / `clippy`）只证明代码绿，不证明 Windows 原生窗口实际结果。



## Y. 隐私就地索引 阶段4 删除/移动/watcher 一致性与边界手测（#213 / #201 阶段 4 收口）

> 定案 A（#201）的收口阶段。阶段 1（#210）建库、阶段 2（#211）查询/报告 fan-out、阶段 3（#212）agent 双轨已落地；本阶段补齐**写入隔离**——就地 root 的正文/失败账本只进 `<root>/.rstxt-index/{index,meta.db}`，全局库一个行都不建（含只读跳过的 root，绝不回退全局），watcher 按路径把增删事件路由到对应就地库，目录删除=就地索引随目录消失。`RSTXT_HOME=/tmp/rstxt-manual npm run tauri dev`（Windows 原生检出 `D:\dev\rsTxtSearcher`）。隐私与数据落盘位置属自动化难判定项，须人工勾验；WSL 闸门（`cargo test` / `clippy`）只证明代码绿，不证明 Windows 原生窗口的实际结果。V/W/X 三节的 checkbox 仍按各自阶段口径勾验，本节负责收口语义。


## AB. Excel 大小上限 50 MiB + 超限本地化提示含 WPS 建议（#217）

> 定案（#204，2026-11-20 用户选第 2 块）：xlsx / xls / WPS `.et` 表格文件的字节闸从 128 MiB 降到 50 MiB（= 52,428,800 bytes，`>` 判定，恰好 50 MiB 可入库），超限给出本地化提示并建议用 WPS 重新保存压缩。字符闸（20 M 字）、超时（120 s）、doc/ppt 的 `ole.rs` 128 MiB 闸都不动；后端 `fail_detail` 仍是英文诊断文本（进 meta.db 与 CSV 不变）。`RSTXT_HOME=/tmp/rstxt-manual npm run tauri dev`（Windows 原生检出 `D:\dev\rsTxtSearcher`）。观感 / 文案与真实 50 MB 表格的入库行为属自动化难判定项，须人工勾验；WSL 闸门只证明代码绿。


## AA. 探查判定层 阶段 1/4：无扩展名 Office 容器判定（#215 / #203 阶段 1）

> 定案 A 的首张执行票。本阶段只做**判定能力**：新增集中「裸 CFB stream→format」映射（`Workbook`/`Book`→xls、`WordDocument`→doc、`PowerPoint Document`→ppt）+ 无扩展名文件的受限探查入口 `rstxt_parsers::probe::detect(path)`；ZIP 需带 OPC `[Content_Types].xml` 与具体 main part 才判 xlsx/docx/pptx。**不改** scanner 入库路由（阶段 2）、agent（阶段 3）、`category_for_path`/`is_extractable`/`admit` 纯路径语义。判定能力由 parsers 单测完全覆盖（银行无扩展名 xls/doc/ppt/xlsx 命中 + MSI CFB / ZIP 非 OOXML / 截断 / ELF 全 None），CLI 侧阶段 3 才接。**本阶段无 hands-on 手测项**；真实语料下的边界确认留到阶段 4。


## AC. 行内原因详情 `.fail-detail` 放宽两行裁切（#214 / #202 定案 B）

> 定案 B（#202，2026-11-20 用户在原型里指认被裁元素=②行内文件原因详情）。`frontend/src/styles.css` 的 `.fail-detail` 原 `max-height:32px; overflow:hidden`（≈两行 `--fs-xs`）会裁掉长 `fail_detail`（解析错误详情 / 加密诊断）；本次去掉该上限并在该规则内加 `line-height:1.5`、`overflow-wrap:anywhere`，让长文案整段换行可读、超长 token 不横向溢出。`.fail-hint` / `.fail-action-bar` / 按钮 / 抽屉宽度 / 其它 `.fail-*`、`failures.ts` DOM、i18n 文案均未改。现有 `fail_detail`（`too large` / `parse: …`）太短不触发，需造长测试数据复现。`RSTXT_HOME=/tmp/rstxt-manual npm run tauri dev`（Windows 原生检出 `D:\dev\rsTxtSearcher`）。折行观感 / 窄窗口不裁 / 按钮不遮挡属自动化难判定项，须人工勾验；WSL 闸门（`npm run build` / `npm run test:csv`）只证明代码绿，**不声称已验证**。本节 checkbox 未逐项 PASS 前不得关票。


## AD. 表格预览表头固定 + 前端探查/手动覆盖（#216 / #205 定案 A）

> 定案 A（#205，2026-11-20，四子决策全取推荐）。纯前端零 Rust / IPC / config 改动：`detectHeaderRow(rows)` 前端纯函数从 `session.rows` 启发式探查表头（有文本标签且紧随数值数据行，空表/全数值/无数值证据回退第 1 行，可在工具行手动覆盖）；`PreviewSession` 按 (path, sheet) 在会话内记表头行号（不写 config、不做 sidecar、不在设置页露出）；工具行 `#preview-header-row` 第 N 行输入覆盖自动结果、即时重渲染保滚动；表头 `<tr class="pv-header">` 的 td `sticky top` + 左上角 `.pv-rowno` 交叉单元格 `sticky left+top` 更高 z-index，增量 append 表头不闪跳。`RSTXT_HOME=/tmp/rstxt-manual npm run tauri dev`（Windows 原生检出 `D:\dev\rsTxtSearcher`）。sticky 观感 / 探查准确度 / 左右横滚交叉单元格遮挡 / 滚动位置保持属自动化不可判定项，须在 Windows 原生窗口人工勾验；WSL 闸门（`npm run build` / `npm run test:csv`）只证明代码绿，**不声称已验证**。本节 checkbox 未逐项 PASS 前不得关票。


## AE. 入库确定进度条（#209 / #200 定案 A）

> 定案 A（#200，2026-11-20 原型已确认，调度为用户覆盖的「并行预扫描」）：扫描启动时并行开一趟轻量 walk 统计**候选文件数**（复用 `should_descend` / `should_skip_file` 同一套排除规则，只读目录项、不读内容、不调 `update_if_changed`），主扫描照旧从 t=0 边遍历边累加 `files_seen` 并每 200ms emit。`files_total: Option<u64>` 三层 DTO（`ScanProgress` / `ProgressOut` / `Progress`）同名同型：`None`/`null` = 预扫描未定/已取消 → 进度条保持 indeterminate 跑马灯 + 原计数文字；`Some(n)` = 候选数（含 unchanged，**可能高估本次真正入库数**，文案不写「待入库 N 个」）→ 切确定式填充（`seen/total` clamp 0–100%）+ `N/M` + 百分比 + ETA（改用候选数分母，首扫也给 ETA）。空目录是 `Some(0)` → 直接 100%。不变量：不倒退、不冲过 100%、`done=true` 无条件隐藏（主扫描先完成场景）、预扫描取消/失败退回 indeterminate 不卡死。`files_failed` / `files_unsupported` / `files_errors` 分账、`AdmitMode::Idempotent`、`watcher.rs` 单文件路径、`#55` 停止语义均未改。`RSTXT_HOME=/tmp/rstxt-manual npm run tauri dev`（Windows 原生检出 `D:\dev\rsTxtSearcher`）。两形态切换观感、填充比例是否正确、ETA 观感、取消手感均属自动化不可判定项，须在 Windows 原生窗口逐项人工勾验；WSL 闸门（`cargo test` / `cargo clippy` / `npm run build` / `npm run test:csv`）只证明代码绿，**不声称已验证**。本节 checkbox 未逐项 PASS 前不得关票。


## AG. 抽屉对称退场动画（#218 / #194 定案 A）

> 定案 A（#194，2026-11-18）为三类抽屉补对称退场：关闭先加 `.closing` 播退场，`animationend`（`EXIT_MS=180ms` 定时器兜底）后才 `hidden=true` / `aria-expanded=false`，退场途中再点同一开关立即反向重开；统一复用 `frontend/src/main.ts` 的 `closeWithExit`，不写第二套助手。本票只把已由 #208 落地在窄屏浮层的契约扩展到设置 / 失败抽屉：`frontend/src/styles.css` 补 `drawer-out` + `#settings-view.closing` / `#failures-view.closing`，`frontend/src/main.ts` 的 `wireNav` / `wireFailures` 两条关闭路径接入助手并各有 `settingsCloseSeq` / `failuresCloseSeq` 作废代次；#208 的 `.fp-pop.closing` / `fp-sheet-down` 与 `setFilterOpen` 窄屏退场/竞态逻辑不动，`isDrawerOutside` 判定、齿轮 / badge 的 hover/pin（#183/#190 领地）、i18n、任何 Rust / IPC / config / 测试基线均不动。**证据缺口（如实注明）**：定案第 3 条要求「先做 standalone 静态交互原型、原型确认后再出执行票」，原型从未制作；本票由用户知情直接下令开出，未履行原型 gate，实现者自行以静态原型或等价方式确认退场方向 / 时长 / 缓动与竞态手感，不声称原型已由用户确认。`RSTXT_HOME=/tmp/rstxt-manual npm run tauri dev`（Windows 原生检出 `D:\dev\rsTxtSearcher`）。退场方向 / 时长 / 缓动对称、快速再开竞态手感、`.active` / `aria-expanded` 退场期不误报属自动化不可判定项，须在 Windows 原生窗口人工勾验；WSL 闸门（`npm run build` / `npm run test:csv` / `cargo test` / `cargo clippy`）只证明代码绿，**不声称已验证**。本节 checkbox 未逐项 PASS 前不得关票。


## AH. 索引根互不相交配置闸门（#221 / #219）

> #221 把「所有索引根两两互不为祖先目录」做成配置期硬约束：保存设置与服务启动两处闸门执行校验，冲突时列出根对并拒绝，不自动修根、不留慢路。`load()` 保持宽松，热键 / 托盘 / 右键菜单等旁路读旧配置的行为不变。GS 闸门（`cargo test` / `cargo clippy` / `npm run build` / `npm run test:csv`）只证明代码绿，**不声称已验证**。本节 checkbox 未逐项 PASS 前不得关票。


## AI. 无就地库单库快路（#222 / #219）

> #222 让默认配置（**没有配置任何就地索引库**）的一次搜索直接走单库查询，跳过跨库合并（per-path HashMap/HashSet、全量排序、overlap 扣减）。这是性能改动，用户可见语义必须逐字节不变。GS 闸门 + 合成基准只证明代码绿、耗时下降，**不声称已真机验证**；本节 checkbox 逐项 PASS 前不得关票。


## AJ. 隔离库多库合并快路（#223 / #219）

> #223 在「所有索引根两两互不为祖先」（#221 闸门，见 AH 节）成立的前提下，让每个库只取自己护栏内的 top-20k，命中按 (score, mtime) 合并后取窗口，`total` 直接求和；去掉跨库 per-path 去重 / overlap 扣减 / 全量枚举。**这是性能改动，用户可见语义必须逐字节不变**。本会话未新增 agent / IPC 接线测试（用户限制测试 seam 在 `search_with_total_multi` 纯函数），桌面 / agent 一致性与只读零写只作了一次性核验尝试，真正验收留在本节人工勾验。GS 闸门 + 合成基准只证明代码绿、耗时下降，**不声称已真机验证**。本节 checkbox 未逐项 PASS 前不得关票。


## AK. 根身份原语收敛 rootset（#230 / #225 定案 A）

> #230 把三份路径身份谓词（`config::same_root` / `scanner::same_root` / `ipc::root_contains`）收敛到 core `rootset` 深模块，统一逐分量折叠；不相交校验仍在保存 / 启动两闸门，配置期拒绝、零运行时回退。GS 闸门只证明代码绿，**不声称已真机验证**；本节 checkbox 未逐项 PASS 前不得关票。


## AL. 配置/就地库派生收敛 LibraryLayout（#231 / #226 定案 A）

> #231 把 `<root>/.rstxt-index` 派生与最小 TOML 读取收进 core `LibraryLayout`，core 手写 parser 删除；service `load` 仍把坏配置冒泡为 `Err`，agent 显式降级为空就地库。GS 闸门只证明代码绿，**不声称已真机验证**；本节 checkbox 未逐项 PASS 前不得关票。


## AM. 预览命中投影纯函数（#234 / #229 定案 A）

> #234 把命中投影抽成 `preview-tools.ts` 的纯函数 `previewHits`，n/m 计数、直方图、命中列表三处消费同一结果，DOM 只保留滚动定位。node 测试与构建全绿只证明投影与基线一致，**不声称已真机验证**；本节 checkbox 未逐项 PASS 前不得关票。


## AN. LibrarySet 统一库归属与预览策略（#232 / #227 定案 A）

> #232 把 reader 归属与预览路由收进 core `LibrarySet`，显式归属、不回退；agent 从「遍历取第一个有正文」改为按路径路由。GS 闸门只证明代码绿，**不声称已真机验证**；本节 checkbox 未逐项 PASS 前不得关票。

