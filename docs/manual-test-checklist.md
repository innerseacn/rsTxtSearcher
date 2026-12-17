# 手测清单（manual test checklist）

> 用法：勾选框逐项手测；每项写清「怎么测」和「期望」。测到问题 → 在 map #25 下新开 bug 票（标题格式：`手测 bug：<现象>`），不要在旧票里追记。
> 环境准备：`RSTXT_HOME=/tmp/rstxt-manual npm run tauri dev`（**用临时数据目录**，别污染真实 `~/.rstxt/`）；
> 语料在 `fixtures/corpus/`（PDF 用 `scripts/generate-pdf-fixtures.py` 重新生成，生成器不要放进语料目录）。
> 归档说明（2026-12-02）：已通过条目已移出本文件，仅保留待办项；完整快照（含全部 `[x]` 通过项）见 `docs/manual-test-checklist-archive.md`。
> 套件脚本（backend_coverage 的 116 个稳定身份 A.1/B.46 等按节内序号定位、coverage、gui_coverage、windows_coverage）一律以快照文件为事实源，本文件不参与身份定位。批量标记非逐项人工复测，未做的实测仍以快照里的原始「怎么测/期望」为准。

最后更新：2026-10-22（#116 应用命令行参数 `--search/--ext/--path` + `rstxt://` URL scheme + 单实例转发：B 区新增 4 条复测条目（冷启动预填 / 重复启动不新起进程 / URL 两场景 / 非法 URL 提示）；#106 CLI/MCP 只读双轨：`rstxt-agent` 子命令 + 手写 JSON-RPC stdio，B 区新增复测条目；#98 失败上报增强：不支持格式按扩展名聚合 + 逐文件时间戳 + CSV 导出（Phase A）：双分区面板 + 下钻分页 + 两分区各自导出 CSV + 扫描汇总行，B 区新增复测条目，并修订 #97 条目③「静默跳过」的口径（改为出现在「不支持格式」分区）；#99 运行期 watcher 开关「实时监控文件变化」（配置持久化 + 秒级开关 + 重启保持 + 旧配置默认开启）：B 区新增复测条目；#93 计数行下界口径「≥ N · 结果过多，请细化查询」+ zh/en 双语：B 区新增复验条目；#88 设置抽屉 720px + 全分区折叠 + TOC 展开跳转：B 区新增复测条目；#76 T9 结果内排除：6 维度排除极性 + `≠ ` chip 前缀，B 区新增复测条目；#86 取消结果行悬浮预览：B 区「悬停片段弹层（#40）」与「snippet 按需 IPC（#74/T7）」两条作废；#75 T8 语法速查面板 `?` + 人话解释：B 区新增复测条目；#73 结果筛选器：工具栏 + 展开面板 + 条件 chips（6 维度）+ 扩展名分组定稿 + `SearchOptions.{mtime,categories,dir}`/`SearchReq.filters` 退役；#71 全量结果集 + 全客户端排序 + 删无限滚动 + #54/#55 保存重启异步化 + #60-#67 自动化测试轮：排序下推/数据目录改址/csv-tsv/PDF去截断/高亮/预览截断/语法模式/过滤设置 + #81 跳过隐藏文件管到根级 .dotfile + #72 查询语言删 `ext:` 原子 + #83 全局字体换系统栈 + #84 符号链接扫描根去重）

自动化覆盖（本项后端部分，UI 呈现仍需手测）：`crates/service/tests/symlink_roots.rs` 四个用例 —— `symlinked_root_yields_one_registry_row_per_file_across_walk_and_notify`（walk + notify 同一文件恰好一行）、`deleting_through_a_symlinked_root_leaves_no_registry_row`（删除不留行）、`rescan_of_a_symlinked_root_stays_idempotent`（重扫一致 + 清扫删掉轮次间删掉的文件）、`a_legacy_duplicate_row_is_swept_by_the_next_full_scan`（旧版本写入的重复行由下轮全量扫掉，无数据迁移）。单跑：`cargo test --offline -p rstxt-service --test symlink_roots`。



## B. 正在开发，合并后按此复测







已由 cargo 测试覆盖（不再手测，#67）：
  - ① 时间档位**已改由前端客户端谓词承担**（票 #73）：后端 `SearchOptions.mtime` / `SearchReq.filters` 退役，`crates/core/tests/time_filter.rs` 与 `ipc.rs::time_filter_preset_bounds_map_to_inclusive_mtime_range` 随之删除；本地时区切日语义原样搬进 `frontend/src/filters.ts`（`startOfLocalDay`）。前端无测试运行器 → 该语义改为手测，条目在 B 区「结果筛选器 6 维度（#73）」的第 ⑤ 项（含 macOS 非 UTC 时区的 0:00–8:00 边界）。
  - ② skip_hidden 关闭后隐藏目录内容进入索引、重扫一致 — `crates/service/tests/hidden_files.rs`：`skip_hidden_on_prunes_hidden_directories_from_hits_and_registry`、`skip_hidden_off_admits_hidden_dir_contents_and_rescan_stays_identical`（含二次重扫 hits/registry 完全一致）、`skip_hidden_off_admits_a_hidden_nested_file_inside_a_visible_dir`。
  - ③ 根级 `.dotfile` 同样受开关约束（#81 修复，原 #67 留下的偏差）— 同文件：`hidden_root_dotfile_follows_skip_hidden`（开 → 不进 hits/注册表、关 → 进、再开 → 被下轮清扫掉）、`notify_events_for_hidden_paths_never_reach_the_index`（notify 增量事件走同一套规则，正对照 `live.txt` 先命中证明 watcher 活着）。

  第 3 档近 60 天滚动窗口即预期语义（#80 已关闭不修），手测不用管它（根级 `.dotfile` 的偏差已由 #81 修掉，不再是「不随本项手测结论」）。











- [ ] **#299 扫描件 PDF / 无文本层 / 图片组（非 UI：user_version 3→4 迁移 + 扫描/索引语义）**：Windows 原生 release 产物（`npm run tauri build`；devUrl 不算）用临时 `RSTXT_HOME` 扫一份扫描件 PDF 与一份空白 PDF（`fixtures/corpus/pdf/image_only.pdf` 与 `blank_no_images.pdf` 可作样本），并另拿一个 user_version 3 的旧库先启动升级再扫。期望：①扫描件 PDF 按**文件名仍可搜**、正文为空；②「未索引文件」→ 图片组出现该行并标注「扫描件 / 无文本层」，chip 计数与下钻行数一致（翻页不重不漏）；③空白 PDF 不出现在图片组；④两份 PDF 都不出现在 coverage 账本，图片组无 jpg/png 被误标；⑤迁移后旧库既有行与计数无回归，非 PDF 文件的 `no_text_layer` 恒 0。

## C. 待办（暂缓，等条件）

- [ ] UI 截图审计轮（等本清单 A/B 全绿后再排）
- [ ] 性能基准：1 万文件首屏 <1s、增量增删改正确性（测试数据够了再开票）

## D. 手测环境注意事项

- 改址相关测试务必带 `RSTXT_HOME` 起进程，避免写到真实数据目录。
- 生成器/脚本放 `scripts/`，**不要**丢进 `fixtures/corpus/`（会被索引搜到，污染结果）。
- vendor 相关改动后跑一次 AGENTS.md 的自检：`comm -23 <(find vendor -type f|sort) <(git ls-files vendor|sort)` 应无输出。
- `rstxt://` URL scheme（#116）**只在打包产物里注册**：Tauri 没有 scheme 配置项，只能把 `CFBundleURLTypes` 并进 bundle 的 Info.plist（`crates/app/Info.plist`）。所以 `npm run tauri dev` 下 scheme 不生效，验 URL 相关手测项必须先 `npm run tauri build` 打出 `.app` 再测。
## E. Windows 原生首跑（2026-11，ADR-0006）

- 已知限制（不在本轮验收）：>260 字符长路径、被 Office 独占锁定的文件（显示 failed 行即可）、`\\wsl$\` / WSL 内文件索引、UNC 网络盘的实时监控。
- [x] **E-12（#263 / #192 定案 A）右键/协议/自启注册表值不含 `\\\\?\\` 前缀**：应用内切换一次右键开关（或语言）让 `context_menu_apply` 重写后，读 `HKCU\\Software\\Classes\\Directory\\shell\\rsTxtSearcher\\command` 与 `...\\Directory\\Background\\shell\\rsTxtSearcher\\command`，值应为 `"<普通绝对路径>\\rstxt-app.exe" --path "%1"` / `"%V"`；右键 `D:\\work\\材料\\旧工作总结` → 显示更多选项 → 在此搜索不再弹「Windows 无法访问指定设备、路径或文件」并正常打开；只读检查 `HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Run\\rsTxtSearcher` 与 `HKCU\\Software\\Classes\\rstxt\\shell\\open\\command` 亦无前缀。
  验证记录（2026-12-10，用户本人 Windows 原生实机 + 只读脚本 scripts/verify-e12-192.ps1，证据 D:\tmp\rstxt-192-e12\e12-summary.txt / e12-full.log）：两棵 command 均 PASS 且无 \\?\ 前缀（Directory = "D:\dev\rsTxtSearcher\target\debug\rstxt-app.exe" --path "%1"，Background 对应 %V）；右键 D:\work\材料\旧工作总结 →「显示更多选项」→「在此搜索」用户实机回报 PASS，不再弹「无法访问指定设备、路径或文件」；rstxt 协议键 PASS 且无前缀（当前指向临时验证构建 D:\tmp\rstxt-verify-target\release\rstxt-app.exe，与 #192 无关）。HKCU\...\Run\rsTxtSearcher 为 MISSING —— 自启当前关闭、没有值可验，按「无前缀」记 N/A；用户 2026-12-10 明确指示在此状态下勾选本项并关闭 #192，非 agent 代填 PASS。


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

- [ ] **#257 Windows junction 拼写下的就地库归属**：把一个就地库根配成 junction 路径，再在同一目标的真实拼写下搜索 / 预览其中一个文件 —— 结果与预览都必须由就地库服务、不回退主库；主库侧若有旧行应已被清掉。触发词：就地库 / junction / 归属。
- [ ] **#275 Windows verbatim `\\?\` 前缀下的就地库归属**：junction 配就地库根，事件 / 预览路径用普通拼写（`canonicalize` 返回 `\\?\D:\...` 逐字路径时），搜索与预览必须由就地库服务、不回退主库；最长匹配仍按配置拼写长度。触发词：就地库 / junction / 归属 / verbatim。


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


## AO. 就地索引 per-root toggle + 双向切换数据语义（#250 / #249 定案 C）

> #250 按 #249 终裁 C 落地：设置页「扫描根目录」每行加「就地索引」toggle（轨道 36×20px / 滑块 14px / 开态 accent 实底、无冗余图标），保存时由开关派生 `local_index_roots`；允许双向切换，每次切换有确认 + 重启提示，不迁移索引、各自全量重建。`config_set` 改收原始 JSON 载荷以区分「字段缺失 → 沿用旧列表」与「显式 `[]` → 真清空」，前端 `Config` 与 `buildNext()` 都补字段做双层保险；`local_index_roots` 仍不进 `scan_relevant`（保存后必须重启才生效）。后端边界仅 `crates/app/src/ipc.rs`，前端边界 `frontend/src/ipc.ts` / `settings.ts` / `i18n.ts`，未改 service/core 索引逻辑。全局→隐私沿用既有首轮全量清扫，隐私→全局保留 `<root>/.rstxt-index/` 不自动删。`RSTXT_HOME=/tmp/rstxt-manual npm run tauri dev`（Windows 原生检出 `D:\dev\rsTxtSearcher`，临时数据目录）。GS 闸门（`cargo test` / `cargo clippy` / `npm run build`）与 IPC 自动测试只证明代码绿，**不声称已真机验证**；本节 checkbox 未逐项 PASS 前不得关 #250 / #249。

- [x] **① 全局 → 隐私（触发词：就地索引 / 切换 / local_index_roots / 重启；改动文件 `frontend/src/settings.ts`、`crates/app/src/ipc.rs`）** — 先在「扫描根目录」添加一个已有全局索引的目录，确认搜索能命中；点该行「就地索引」开关到开，确认弹窗出现且写明「重启后清除全局副本」，点确认 → 保存设置 → 重启应用。
  期望：`<root>/.rstxt-index/{index,meta.db}` 生成；全局 `meta.db` 的 `files` / `unsupported_file` 两表都不再有该 root 的行；同一关键词的命中来自就地库；保存后提示「重启应用后生效」而非立即切换。
- [x] **② 隐私 → 全局（触发词：就地索引 / 关闭 / 保留 / .rstxt-index；改动文件 `frontend/src/settings.ts`、`frontend/src/i18n.ts`）** — 在①基础上把该行开关关掉，确认弹窗写明「就地索引留在目录内、不再使用、切回复用、彻底删除请自行删该目录」，确认 → 保存 → 重启。
  期望：全局库重新出现该 root 的命中；`<root>/.rstxt-index/` 仍在但不再被读取；再次打开开关并重启会复用旧就地库（无需重头抽取）。
- [x] **③ 保存不丢字段 / 取消勾选真清空（触发词：config.toml / 改存储路径 / 显式空列表；改动文件 `frontend/src/settings.ts`、`frontend/src/ipc.ts`、`crates/app/src/ipc.rs`）** — 打开设置核对 `config.toml` 已有 `local_index_roots`；分别走「保存设置」和「更改存储位置」前的保存，回看 `config.toml`；再把所有开关关掉保存一次。
  期望：两条保存路径都不清空列表；最后一次保存 `local_index_roots = []`（不是保留旧值）；IPC 层自动测试覆盖「缺字段保留 / 显式 `[]` 清空」两条路径。
- [x] **④ 确认与重启文案 zh/en（触发词：就地索引 / 切换 / 重启 / i18n；改动文件 `frontend/src/i18n.ts`、`frontend/src/settings.ts`）** — 在 zh / en 两种语言下各点一次开、关，并查看根分区说明。
  期望：开 / 关两个方向的确认文案、标题、按钮与「保存后需重启应用生效」都正确本地化；文案只说「索引 + meta.db 建在 `.rstxt-index/`、随目录复制/删除、应用不自动识别隐私内容」，不出现「不索引」或「正文自动不外泄」。
- [x] **⑤ 开关观感（触发词：就地索引 / toggle / 36×20；改动文件 `frontend/src/settings.ts`）** — 在 Windows 原生设置页看已配置的两个扫描根行，开关开 / 关各一。
  期望：轨道 36×20px、滑块 14px、开态 accent 实底且滑块右移，不叠加对勾 / 锁图标；键盘 Tab 可达、Enter / Space 切换并触发确认，取消时开关保持原状。

## AP. 启动自愈：空索引 + 陈旧 registry 基线（就地索引搜不到，2026-12-04）

> 启动自愈（#259 起收敛为 `DerivedPair::repair_all`，三类稳定码）：schema 匹配但 Tantivy 索引 0 文档、而 `meta.db` 仍有 `status=indexed` 行时，把 index/ 与 meta.db 一起 wipe，让启动扫描全量重建；`index/` 整个丢失但 meta.db 残留 indexed 基线的情形同样 wipe 基线。core 单元测试 + service 端到端测试（含红→绿）只证明代码绿，**不声称已真机验证**。本节 checkbox 未逐项 PASS 前不得视为已验证。

- [ ] **① 就地库空索引自愈（触发词：就地索引 / 搜不到 / .rstxt-index / 重启；改动文件 `crates/core/src/schema.rs`）** — Windows 原生检出 `D:\dev\rsTxtSearcher` 以 `RSTXT_HOME=D:\tmp\rstxt-manual` 重新编译启动（本次含 Rust 改动，不能靠 HMR），用 `D:\work\材料` 当前状态（`index/meta.json` 的 `segments=[]`、meta.db 有 204 条 indexed）直接重启，等首轮全量扫描结束，再搜此前搜不到的词。
  期望：启动时 `logs/startup.log`（或终端）出现「empty index with a stale files baseline」；`<root>/.rstxt-index/index/` 重建出 segment 文件、meta.db 重建，同一关键词的命中来自就地库，不再全是 0 命中。
- [ ] **② 不误伤合法空库（触发词：全 failed / 空索引 / 不重扫；改动文件 `crates/core/src/schema.rs`）** — 用一个所有文件都解析失败的扫描根（meta.db 只有 `status=failed` 行、索引 0 文档），重启两次。
  期望：不触发 wipe，启动日志不出现上述自愈行，重复启动不做全量重扫。
- [ ] **③ 派生对修复三入口收敛 + startup.log 码口径（触发词：无索引 / 陈旧基线 / 主库首启重建 / 就地库 index 丢失 / startup.log；改动文件 `crates/core/src/schema.rs`、`crates/service/src/service.rs`、`crates/app/src/ipc.rs`）** — Windows 原生检出 `D:\dev\rsTxtSearcher` 重新编译启动（Rust 改动不能靠 HMR）：(a) 删掉 `%RSTXT_HOME%\index\` 保留 meta.db → 重启后主库全量重建，`%RSTXT_HOME%\logs\startup.log` 出现 `no-index-stale-baseline: …` 行；(b) 删掉 `<就地根>\.rstxt-index\index\` 保留其 meta.db → 重启后就地库重建，`<就地根>\.rstxt-index\logs\startup.log` 出现同名 code 行；(c) 把某个就地根改名/删除后重启 → 只跳过、不报错、绝不把该根写进全局库，其它库照常启动。
  期望：三类修复各写一行 `<code>: <message>`（`no-index-stale-baseline` / `schema-drift` / `empty-index-stale-baseline`），`config.toml` 不被改写、旧目录不自动删；一致时严格 no-op（不重建、不写日志）。

## AQ. 结果计数行（#260 / #254 定案）

- [ ] 护栏截断 + 结果筛选同开：计数行「已取 N / 命中 M 条」，N = 后端取回条数（不是筛选后显示行数），M = 命中总数；再切换本地排序，N/M 不变、只有结果行变化。触发词「已取」「命中」。
- [ ] 结果筛选生效但未截断：「筛选后 N / 共 M 条」，N = 显示行数，M = 取回行数。
- [ ] 验证预算耗尽：「≥ N · 结果过多，请细化查询」，N = 下界。
- [ ] 中/英切换后以上文案随语言变化且数字不变。

## AR. 预览命中一致性（#262 / #256 定案 B）

- [ ] **① 命中 walk + n/m（触发词：预览 / F3 / Shift+F3 / 上下箭头 / n/m；改动文件 `frontend/src/preview-tools.ts`、`frontend/src/main.ts`）** — 打开多命中文本文件，用 ⌃/⌄ 与 F3/Shift+F3 逐条走；环移动、`n/m` 分母等于可见命中数、到底回绕首条。
- [ ] **② 打开自动定位首命中（触发词：预览 / 自动定位 / 首命中）** — 搜索后打开含命中文件，打开即滚到第一条且 `n/m` = 1/N。
- [ ] **③ innerTerm 查找同步（触发词：预览内再搜索 / innerTerm / 查找）** — 查找与外层命中重叠的子串，外层命中拆两段且 `n/m` 分母同步；清空恢复。
- [ ] **④ 表格逐单元格命中 + 短语跳转（触发词：表格预览 / csv / 逐单元格 / 短语）** — 表格每单元格独立计数、短语面板按行合并后跳转行号正确。

## AS. 配置保存后果表（#261 / #255 定案）

- [ ] **① 设置页保存提示文案（触发词：设置 → 修改扫描根 / 语言 / 就地库 → 保存）** — 改扫描语义显示「已保存，服务已按新设置重启」；切换就地库显示「已保存，重启应用后生效」；其余显示「已保存」。
- [ ] **② Windows 根路径大小写 parity（触发词：设置 → 就地索引勾选 → 把某根写成不同大小写再保存）** — 不出现重启应用提示；WSL 无法验证真机 Windows 行为。

## AT. 阶段耗时埋点（#277 / #264 定案 D）

> 定案 D（#264，2026-12-08 grill）：本轮**只做埋点，不实现并行**；A/B/C 待数据到手后另开决策票。零新依赖，阶段用 `Instant` 累计；`RSTXT_PROFILE` 存在且非 `0` 即开、启动时读一次，关时计时代码完全不执行。阶段 = walk / admit / extract / `indexer.upsert_shards` / registry / commit / progress emit，extract 按 `category_for_path` 的 `Category` 细分；每阶段记 Duration + 次数 + 最慢 Top-10（path + 耗时）。出口 `<数据目录>/logs/scan-profile.log`，首行 run id（时间戳+pid）、app 版本、平台、`include_roots` 原样拼写。Windows 原生检出 `D:\dev\rsTxtSearcher`，`RSTXT_HOME=D:\tmp\rstxt-manual`。GS 闸门只证明代码绿，**不声称已真机验证**；本节 checkbox 未逐项 PASS 前不得关 #277。

> 2026-12-08 自动实测：Windows 原生 **release** 二进制（`D:\tmp\rstxt-verify-target\release\rstxt-app.exe`，内嵌 `frontend/dist`，从当前 WSL 源码复制到 `D:\tmp\rstxt-verify-src\` 后 MSVC 构建，未改动 `D:\dev\rsTxtSearcher`）。三轮由 `D:\tmp\rstxt-verify-src\run-handtests.ps1` 驱动，原始输出 `D:\tmp\rstxt-handtest-results.txt`。debug 二进制会去连 `localhost:1420` 的 Vite dev server，独立运行时窗口报拒绝连接——那是 dev 约定，release 内嵌前端无此问题。

- [x] **① 真实语料日志（触发词：RSTXT_PROFILE / scan-profile.log / 阶段耗时；样本 `D:\work\材料`）** — 设 `RSTXT_PROFILE=1` 启动应用，等首轮全量扫描结束，打开 `D:\tmp\rstxt-manual-real\logs\scan-profile.log`。
  期望：末尾追加一轮完整记录，首行含 run id（时间戳+pid）、app 版本、平台与 `include_roots` 原样拼写；七个阶段各有 Duration + 次数 + 最慢 Top-10（path 与耗时）；extract 段按 `Category` 细分，维度名与类目表一致，不出现自造格式标签。
  实测：`run=1796663322291-24240 … platform=windows-"x86_64" roots=["D:\\work\\材料"] status=complete`；walk/admit/extract/index/registry/commit/emit 七阶段与 `extract[text|word|sheet|slides|pdf]` 五类目全在，Top-10 路径含中文原文；meta.db `files=207 failed=3 unsupported=8`。
- [x] **② 生成 500 文件样本同口径（触发词：生成样本 / 500 文件 / `D:\tmp\rstxt-profile\`）** — 在 Windows 原生检出跑 `python3 scripts/generate-profile-corpus.py`（默认输出 `D:\tmp\rstxt-profile\`），得到 500 个混合类目文件（text/code/csv/xlsx/xls/docx/doc/pptx/ppt/pdf + 少量数 MB 大文件），把它配成扫描根，同样带 `RSTXT_PROFILE=1` 跑一轮。
  期望：日志结构与①逐字段一致、run id 不同；两轮日志可并排对比；样本由生成器可复现。
  实测：`run=1796663567204-5276 … status=complete`，与①字段集合一致、run id 不同；500 文件全索引（`files=500 failed=0 unsupported=0`），`extract[code|text|sheet|word|slides|pdf]` 六类目齐全；生成器同参数二次运行 SHA256 汇总一致。
- [x] **③ env 开关关闭零副作用（触发词：RSTXT_PROFILE / 关闭 / 零开销）** — 去掉 `RSTXT_PROFILE` 再跑一轮同目录扫描。
  期望：不新增 `scan-profile.log` 记录；进度条 / 计数 / 失败账 / 搜索结果与开埋点时一致（埋点不改变用户可见行为）。
  实测：`D:\tmp\rstxt-manual-quiet\logs\scan-profile.log` 不存在；`rstxt-agent stats` 与②逐字段相同（`files_indexed=500`、`by_category` 六类目同值、`files_failed=0`、`unsupported_total=0`）；`search profiling --mode precise` 两轮 `total=250`、前 5 条 hits 逐字节相同。**headless proxy 声明**：计数/失败账/搜索结果经 agent CLI 只读核对，进度条观感未逐帧肉眼观察（②日志 `emit:n=21` 证明 emit 阶段仍在跑）。

## AU. SQLite 批提交重跑 profile（#278 / #264 定案 E）

> 定案 E（#264，2026-12-08 二次 grill）：profile 实测 registry 占 43%/65%，根因是每文件 SQLite 自动提交付 fsync；先修写路径、重跑埋点，再开新决策票定 A/B/C。用户裁定 `synchronous=NORMAL` + 200-op 批事务；WAL 实测会让 `rstxt-agent` 只读打开 meta.db 时创建 -wal/-shm，违反 #106 数据目录零写入契约，故弃用。Windows 原生 **release** 二进制从当前 WSL 源码复制到 `D:\tmp\rstxt-verify-src\` 后 MSVC 构建（路径 `target\release\rstxt-app.exe`），两轮由 `run-278-profile.ps1` 驱动，原始输出 `D:\tmp\rstxt-278-profile-results.txt`；候选二次复测 `run-278-profile-gen2.ps1` / `D:\tmp\rstxt-278-profile-results2.txt`。

- [x] **① 真实语料候选轮（触发词：RSTXT_PROFILE / 批事务 / `D:\work\材料`）** — `RSTXT_HOME=D:\tmp\rstxt-278-real`、`RSTXT_PROFILE=1` 跑首轮全量扫描。
  期望：日志七阶段齐全，run id 与基线 `1796663322291-24240` 不同；registry 阶段的 fsync 开销消失；计数不回归。
  实测：`run=1796735785551-2292 status=complete`，`files=207 failed=3 unsupported=8` 与基线一致；registry 1357.7→23.9ms，admit 274.5→76.1ms；commit 83.7→191.8ms（SQLite 批提交并入该阶段）；总耗时 3124→2296ms（-26.5%）。
- [x] **② 生成 500 文件候选轮（触发词：生成样本 / 批事务 / `D:\tmp\rstxt-profile`）** — `RSTXT_HOME=D:\tmp\rstxt-278-gen` 同口径跑一轮，并用 `D:\tmp\rstxt-278-gen2` 复测一次。
  期望：字段集合与基线 `1796663567204-5276` 一致、run id 不同；`files=500 failed=0 unsupported=0` 不回归。
  实测：`run=1796736029681-23144` 与 `1796736320232-18532` 均 `status=complete`，`files=500 failed=0 unsupported=0`；registry 3168.3→30.9/24.0ms，admit 172.9→90.8ms；commit 898.1→2813.6/3226.1ms（批提交计入）；总耗时 4910→3648/3912ms（-25.7%/-20.3%）。**验收口径未达标**：`registry+admit+commit` 三段合计真实语料 -83%，生成集仅 -21%~-31%（批提交本身变贵），未到票面 ≥50% 目标；数字如实留作后续 A/B/C 决策票证据。 最终产物（错误路径加固后重新 MSVC 构建）复测 `run=1796737081469-2984`：registry 29.4ms、admit 74.7ms、commit 3216.4ms、总耗时 4109.7ms（-16.3%），证据 `D:\tmp\rstxt-278-profile-results3.txt`，与上述同量级。

## AV. PERSIST journal 重测（#280 / #279 定案 D）

> #280 按裁定把 `Registry::open` 改为 `journal_mode=PERSIST` + `synchronous=NORMAL`，并新增守卫：应用自身的 `meta.db` 与 -journal/-wal/-shm 边车文件永不作语料（否则数据目录位于扫描根内时，覆盖报告会出现幽灵 `db-journal` 行）。WAL 仍因 #106 弃用。`cli_mcp` 只读契约 e2e 保持绿。Windows-native release 从当前 WSL 源码复制到 `D:\tmp\rstxt-verify-src\` 构建，runner `run-280-profile.ps1`，证据 `D:\tmp\rstxt-280-profile-results.txt`。
- [x] **① 只读契约与覆盖账不回归** — `cli_search_preview_stats_failures_are_json_and_read_only` 与 `coverage_report` 六项全绿；新增单测断言 `journal_mode=persist`、只读打开不改 journal 字节/mtime、db 边车文件不进语料。闸门：665 passed / clippy 0 / npm 71/71 / vendor 零变化，基线 664/663→665/664。
- [x] **② 两轮 profile 重测与停止判定** — 真实语料 `run=1796739313713-25872`：总耗时 2296→1868.4ms（-18.6%），commit 191.8→194.1ms（无改善）；生成 500 `run=1796739560383-15220`：总耗时 4109.7→4034.5ms（-1.8%），commit 3216.4→3145.2ms（无改善），落在 #278 两轮 3648/4110ms 区间内。
  **停止**：#280 验收口径（相对 #278 候选总耗时再降 ≥30%、三段合计再降 ≥50%）未达成，按票面「无改善即停、不得静默改 TRUNCATE/WAL/COMMIT_EVERY」条款停止；数字转作 #279 后续 A/B/C 决策证据，不得写成 PASS。

## AW. commit 子阶段归因（#282 / #281 定案 D）

> #282 在 `commit_timed` 内分别计时 Tantivy 与 SQLite 提交，日志新增 `commit_tantivy` / `commit_sqlite` 两个 token，原 `commit` 保留为总计；7 个既有 Stage 名与 `RSTXT_PROFILE` 开关语义不变。Windows-native release 从当前 WSL 源码构建，runner `run-282-profile.ps1`，证据 `D:\tmp\rstxt-282-profile-results.txt`。
- [x] **① 埋点正确性与零开销** — 开启时一行同时含 `commit` / `commit_tantivy` / `commit_sqlite` 且子阶段之和 ≤ 总计（单测断言）；关闭时整份 `scan-profile.log` 不生成。闸门：665 passed / clippy 0 / npm 71/71 / vendor 零变化，基线保持 665/664。
- [x] **② 两轮归因结论** — 生成 500 `run=1796741021117-20984`：commit 3263.9ms = `commit_tantivy` 3249.3ms（3 次）+ `commit_sqlite` 14.6ms（3 次），Tantivy 占 **99.6%**；总耗时 4025.3ms，计数 `files=500 failed=0 unsupported=0`。真实 207 `run=1796740775449-24956`：commit 274.8ms = tantivy 264.2 + sqlite 10.6，Tantivy 占 96%；计数 `files=207 failed=3 unsupported=8`，该轮 extract 2440.8ms 波动较大，不据此判断总耗时。
  **结论**：#278/#280 针对 SQLite 写路径的两轮优化（批事务、PERSIST）没有碰到 commit 的真正成本；后续 A/B/C 必须围绕 Tantivy 提交（频率/段合并/写入量）而不是 SQLite journal。数字转作新 A/B/C 决策票证据。

## AX. 提交频率 1000 与可见性（#284 / #283 定案 D）

> #284 把 `COMMIT_EVERY` 200→1000，500/207 文件样本各只提交一次；watcher drain 仍每批 `commit()`，事件可见性须保持。闸门 665 passed / clippy 0 / npm 71/71 / vendor 零变化，基线保持 665/664。Windows-native release 从当前 WSL 源码构建，runner `run-284-profile.ps1`，证据 `D:\tmp\rstxt-284-profile-results.txt`。
- [x] **① profile 重测（agent 自动）** — 两样本集 `RSTXT_PROFILE=1`，与 #282 基线逐字段对比。
  实测：生成 500 `run=1796743588998-3976`，`commit_tantivy` n=3→1、3249.3→2815.4ms，总耗时 4025.3→3713.5ms（-7.7%）；真实 207 `run=1796743343639-1260`，n=2→1、264.2→187.0ms，总耗时 2814.6→1802.4ms（-36%，但该轮 extract 2440.8→1539.4ms 波动大，不可全部归因）。计数 500/0/0 与 207/3/8 均不回归。
  **验收口径未达标**：生成集总耗时仅 -7.7%，远低于 #284 票面 ≥30%；单次 Tantivy commit 从 1083ms 涨到 2815ms，说明成本随文档数线性增长（约 5.6ms/文档），降频率只省掉每次提交的固定开销。不得写成 PASS；数字转作新 A/B/C 决策票证据。
- [x] **② 扫描期间搜索可见性窗口（触发词：COMMIT_EVERY / 全量扫描中搜索 / `D:\work\材料`）** — 在 Windows 原生应用配 `D:\work\材料` 触发首扫，扫描中每几百文件搜一次刚入库的词。期望新文件最多延迟 1000 个可见，不丢；watcher 改动仍秒级可搜。
  真机勾验：用户 2026-12-08 报告**通过**——扫描期间新文件最多延迟约 1000 个可见且不丢，watcher 改动秒级可搜（用户自报观测，未附具体数值/日志）。

## AY. Tantivy writer 2 线程 / 64MB（#286 / #285 定案 D）

> #286 只改 `crates/service/src/service.rs:287` 与 `:932` 两处生产构造点（`Indexer::new(index, 2, 64_000_000)`），测试 / agent / app 构造点不动。runner `run-286-profile.ps1`（含 `PeakWorkingSet64` 采样），证据 `D:\tmp\rstxt-286-profile-results.txt` / `...results2.txt`。闸门 665 passed / clippy 0 / npm 71/71 / vendor 零变化，基线 665/664。
- [x] **① 两轮 profile 可复现改善（触发词：writer / 线程 / 内存预算 / `D:\tmp\rstxt-profile`）** — 同 #284 基线逐字段对比。
  实测：生成 500 `run=1796745178140-10312` 总耗时 3713.5→2134.6ms（-42.5%）、`commit_tantivy` 2815.4→1323.6ms；复测 `run=1796745434830-25052` 总耗时 1937.7ms（-47.8%）、`commit_tantivy` 1196.6ms。真实 207 `run=1796744932288-26408` 总耗时 1802.4→1657.3ms（-8.1%，extract 波动主导）、`commit_tantivy` 187.0→118.7ms。计数 500/0/0 与 207/3/8 不回归。
  峰值工作集：生成集 191–208MB、真实集 109MB（#284 未采样，无同口径基线，仅记录绝对值）。
  **达标**：生成集相对 #284 候选总耗时两轮均降 ≥30%，票面目标达成；真实集降幅受 extract 波动影响较小，不单独作为达标依据。
- [x] **② 可见性与内存代价真机确认** — AX ② 的扫描期间可见性窗口与 watcher 即时可搜已由用户真机勾验通过；64MB 预算常驻内存代价同场确认。
  真机勾验：用户 2026-12-08 报告**内存代价可接受**（用户自报观测，未附具体数值；agent 侧采样峰值为生成集 191–208MB、真实集 109MB，见 AY ①）。

## AZ. writer 并行度实验（用户追加「继续增加并行度」）

- [x] **① 线程/预算曲线（agent 自动）** — 同一生成 500 样本、runner `run-*-profile.ps1`、证据 `D:\tmp\rstxt-{4t,8t128}-profile-results.txt`。
  实测：2t/64MB 1937.7–2134.6ms（tantivy 1196.6–1323.6ms，峰值 208MB）→ 4t/64MB 1623.7ms（634.8ms，峰值 212MB）→ 8t/128MB 1525.3ms（484.6ms，峰值 251MB）。8t/64MB 因 Tantivy 每线程 arena ≥15MB 的约束在启动期 panic（无 profile 行），不可用。
  **结论**：4t/64MB 是收益/内存拐点；8t/128MB 仅再省约 6% 时间却多 39MB 峰值。用户已裁定**保留 4t/64MB**，代码已固定为该配置并提交推送（`444b6e8a`）。

## BA. 抽取并行 / 提交串行实测（#287 / #264 终裁 A）

> #287 曾把 admit 留在主线程、extract 交 worker 有界队列、结果回主线程单点写，并加过两个并发守卫测试；实测无收益后**用户裁定回退并行实现**，仅保留 extract/store 拆分。回退后闸门 665 passed / clippy 0 / npm 71/71 / vendor 零变化，基线复原 665/664。runner `run-287-profile.ps1` / `run-287w2-profile.ps1`，证据 `D:\tmp\rstxt-287-profile-results*.txt`。
- [x] **① 两轮 profile（agent 自动）** — 生成 500 `run=1796822018104-25280`：总耗时 1623.7→1282.3ms（-21.0%），extract 826.2→830.8ms（无加速），commit 640.0→434.0ms；真实 207 `run=1796821776148-23896`：总耗时 1630.8→1792.4ms（+9.9%），extract 1493.5→1675.4ms（变慢）。计数 500/0/0 与 207/3/8 不回归。
  **验收口径未达标**：票面要求总耗时两轮均降 ≥30%，实测生成集 -21%、真实集反增 9.9%；extract 阶段未加速，2 worker 复测同样无加速。不得写成 PASS；用户已裁定回退并行实现。 2 worker 复测：生成集 `run=1796823054494-1540` 总 1428.7ms、extract 862.9ms；真实集 `run=1796822810739-25820` 总 1556.5ms、extract 1456.0ms。worker 数从 4 降到 2 仍无 extract 加速，证明瓶颈不在 worker 数；证据 `D:\tmp\rstxt-287w2-profile-results.txt`。 交替 A/B 复测（同一二进制，`RSTXT_EXTRACT_WORKERS` 0/4，顺序 S/P/S/P/S/P，丢弃 S1 冷启动离群）：热轮总耗时 串行 1425.1ms vs 并行 1392.6ms（-2.3%），extract 656.3 vs 664.1ms（+1.2%），commit 643.7 vs 702.9ms（+9.2%），峰值 +15–20MB；证据 `D:\tmp\rstxt-ab-results.txt`。确认并行抽取无收益。
- [x] **② 取消行为（agent 自动守卫）** — 原并发守卫测试已证明 stop 在批次边界停住并 drain 已派发结果；实现回退后该语义由既有 #55 串行取消测试覆盖，无遗留悬挂事务。

## BB. 搜索链路分阶段埋点（#290 / #265 定案 A）

#290 只埋点 + 实测，不改交互：250ms 遮罩与提交制保持不动。后端 `RSTXT_SEARCH_PROFILE` 开启时写 `<数据目录>/logs/search-profile.log`（每库 parse / recall_rank / collect + merge），前端 `?profile=1` 或 localStorage `rstxt-search-profile` 开启时以 `[search-profile]` console 行记录提交→IPC 响应、project+patch 落地、renderAll；关闭时零额外计时与零日志。闸门 669 passed / clippy 0 / npm build 绿 / node --test 74/74 / vendor 零变化，基线 665/664→669/668。
- [x] **① 埋点开关与四段数字可观测（触发词：搜索顿挫感 / RSTXT_SEARCH_PROFILE / ?profile=1）** — Windows 原生 release 下同时开后端与前端 gate，跑一次单库查询与一次多库（本地库 ≥1）查询：核对 `search-profile.log` 每个库都有 parse / recall_rank / collect 与 merge 行，DevTools console 有 submit_to_ipc / render_table / render_changed / project_and_patch / result_painted / preview_deferred 等 `[search-profile]` 行（#293 拆分后）；关 gate 后不产生新日志行、无 `[search-profile]` 输出。此 checkbox 只验证埋点可观测，不验证响应流畅度——后者留待数据落地后的优化票。
  agent 自动化验证（2026-12-09，WSL headless proxy，非 Windows 实机 / 非 DevTools）：`node --test frontend/test/search-profile.test.ts` 3/3 —— `?profile=1` 开启 gate 后 `profileLog` 实测输出 `[search-profile] submit_to_ipc=…us hits=20 total=30` / `project_and_patch=…us` / `render_all=…us` 等行，无 flag 时默认关闭；`cargo test --offline -p rstxt-app search_profile` 3/3 —— env gate 仅无值/`"0"` 关闭、`log_path_at` 落在 `<data dir>/logs/search-profile.log`、`write_to` 样本行含 run/ver/os/q_len/mode/libs/hits/total/wall_ms/merge_us 与 lib0 的 parse/recall_rank/collect 全 token；`cargo test --offline -p rstxt-core profiled_multi` 证明 profiled 结果与 plain 逐字段一致且每库阶段耗时非零。
  Windows 原生 release 实机验证（2026-12-09，临时 tree `D:\tmp\rstxt-290-verify-src` + `D:\tmp\rstxt-verify-target\release\rstxt-app.exe`，MSVC；双库语料 `D:\tmp\rstxt-290-corpus/{main,local}`；Orca 驱动 WebView2 输入「关键词」并点搜索，触发真实 IPC）：
  - 开 gate（单库）：`run=1796829954601` `ver=0.1.0 os=windows q_len=9 mode=precise libs=1 hits=0 total=0 wall_ms=2 merge_us=0 | lib0=2376us:parse=2us,recall_rank=1150us,collect=856us`。
  - 开 gate（多库，本地库 ≥1）：`run=1796830318976` `libs=2 hits=4 total=4 wall_ms=2 merge_us=0 | lib0=2425us:parse=2us,recall_rank=1453us,collect=812us | lib1=166us:parse=3us,recall_rank=117us,collect=42us`；UI 计数行「共 4 条 · 2 ms · 按相关度排序」与 `wall_ms=2` 一致，4 条命中分别来自 main 与 local 两库。
  - 关 gate（移除 `RSTXT_SEARCH_PROFILE` 重启）后再搜一次：UI 显示「共 4 条 · 0 ms」但 `D:\tmp\rstxt-290-home\logs\search-profile.log` 仍为 2 行、无新增 —— 端到端确认关 gate 零输出。
  **仍未覆盖**：DevTools console 的 `[search-profile]` 实拍；前端 console 行由上面的 WSL headless 测试 3/3 验证，未在 Windows GUI 中人工查看。



## BC. 扩展索引插件宿主 seam（#319 / #324 定案）

- [ ] **① 自动发现、默认关闭、启用后重建索引（触发词：插件 / plugins / 设置页启用 / 服务重启 / 派生文本；改动文件 crates/plugins/、crates/parsers/src/lib.rs、crates/service/src/scanner.rs、crates/service/src/service.rs）** — Windows 原生 release 用临时 RSTXT_HOME 与一个自研 sidecar 插件目录 RSTXT_HOME/plugins/<id>/（manifest.toml + 可执行文件），先不启用：图片与扫描 PDF 不产生派生文本、不写 files 行也不写 coverage；设置页勾选启用后保存（提示「已保存，服务已按新设置重启」），再扫一张含中文的 PNG 与一份扫描件 PDF。期望：OCR 文字可精确/模糊搜到、命中片段来自派生 shard、预览显示派生文本，且结果仍是一文件一行；查询阶段不启动插件进程，RSTXT_HOME/logs/plugins.log 无新增行。
- [ ] **② 插件诊断不进 #98 账本（触发词：plugins.log / 握手 / protocol_version / 失败面板）** — 把 manifest 的 protocol_version 改成与宿主不一致后启用并扫描：期望 RSTXT_HOME/logs/plugins.log 出现 faulted 诊断行，「失败与覆盖度」面板不出现该图片/扫描件的失败行、coverage 计数不增加；修回版本并重启后可正常派生。
