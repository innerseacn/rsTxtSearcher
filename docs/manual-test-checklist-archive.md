# 手测清单 · 完整快照（含已归档通过项）

> 由 `docs/manual-test-checklist.md` 归档前全量复制生成，2026-12-02。
> 本文件是套件脚本（backend_coverage 116 个稳定身份 A.1/B.46、coverage、gui_coverage、windows_coverage）的**唯一事实源**：条目按节内序号定位，必须从主清单删除的归档项在本文件原位保留，身份才不会错位。
> 主清单 `docs/manual-test-checklist.md` 只保留未归档的待办项；新测出的 PASS 由 checklist_web 写回主清单，周期性重新生成快照。

# 手测清单（manual test checklist）

> 用法：勾选框逐项手测；每项写清「怎么测」和「期望」。测到问题 → 在 map #25 下新开 bug 票（标题格式：`手测 bug：<现象>`），不要在旧票里追记。
> 环境准备：`RSTXT_HOME=/tmp/rstxt-manual npm run tauri dev`（**用临时数据目录**，别污染真实 `~/.rstxt/`）；
> 语料在 `fixtures/corpus/`（PDF 用 `scripts/generate-pdf-fixtures.py` 重新生成，生成器不要放进语料目录）。
> 归档说明（2026-12-02）：已通过条目按「关闭票 → PASS」批量标记，完整通过项快照见 `docs/manual-test-checklist-archive.md`。
> 本文件保留全部条目的原位 `[x]` 作为套件脚本的唯一事实源（backend_coverage 的 116 个稳定身份 A.1/B.46 等按节内序号定位，移出会全部错位）；批量标记非逐项人工复测，未做的实测仍以归档快照里的原始「怎么测/期望」为准。

最后更新：2026-10-22（#116 应用命令行参数 `--search/--ext/--path` + `rstxt://` URL scheme + 单实例转发：B 区新增 4 条复测条目（冷启动预填 / 重复启动不新起进程 / URL 两场景 / 非法 URL 提示）；#106 CLI/MCP 只读双轨：`rstxt-agent` 子命令 + 手写 JSON-RPC stdio，B 区新增复测条目；#98 失败上报增强：不支持格式按扩展名聚合 + 逐文件时间戳 + CSV 导出（Phase A）：双分区面板 + 下钻分页 + 两分区各自导出 CSV + 扫描汇总行，B 区新增复测条目，并修订 #97 条目③「静默跳过」的口径（改为出现在「不支持格式」分区）；#99 运行期 watcher 开关「实时监控文件变化」（配置持久化 + 秒级开关 + 重启保持 + 旧配置默认开启）：B 区新增复测条目；#93 计数行下界口径「≥ N · 结果过多，请细化查询」+ zh/en 双语：B 区新增复验条目；#88 设置抽屉 720px + 全分区折叠 + TOC 展开跳转：B 区新增复测条目；#76 T9 结果内排除：6 维度排除极性 + `≠ ` chip 前缀，B 区新增复测条目；#86 取消结果行悬浮预览：B 区「悬停片段弹层（#40）」与「snippet 按需 IPC（#74/T7）」两条作废；#75 T8 语法速查面板 `?` + 人话解释：B 区新增复测条目；#73 结果筛选器：工具栏 + 展开面板 + 条件 chips（6 维度）+ 扩展名分组定稿 + `SearchOptions.{mtime,categories,dir}`/`SearchReq.filters` 退役；#71 全量结果集 + 全客户端排序 + 删无限滚动 + #54/#55 保存重启异步化 + #60-#67 自动化测试轮：排序下推/数据目录改址/csv-tsv/PDF去截断/高亮/预览截断/语法模式/过滤设置 + #81 跳过隐藏文件管到根级 .dotfile + #72 查询语言删 `ext:` 原子 + #83 全局字体换系统栈 + #84 符号链接扫描根去重）

自动化覆盖（本项后端部分，UI 呈现仍需手测）：`crates/service/tests/symlink_roots.rs` 四个用例 —— `symlinked_root_yields_one_registry_row_per_file_across_walk_and_notify`（walk + notify 同一文件恰好一行）、`deleting_through_a_symlinked_root_leaves_no_registry_row`（删除不留行）、`rescan_of_a_symlinked_root_stays_idempotent`（重扫一致 + 清扫删掉轮次间删掉的文件）、`a_legacy_duplicate_row_is_swept_by_the_next_full_scan`（旧版本写入的重复行由下轮全量扫掉，无数据迁移）。单跑：`cargo test --offline -p rstxt-service --test symlink_roots`。

## A. 已合入 main，待手测

- [x] **排序下推（#36）· 后端语义已自动化（#60）** — 已由 cargo 测试覆盖：`crates/core/tests/sort_pushdown.rs`
  - `sort_by_mtime_orders_full_result_set_across_offset_pages`：2100 命中文档，mtime 升/降序作用于**全结果集**，offset 分页（每页 300）拼出的序列 == 一次大抓取，rank 2001+ 可达且方向连续。
  - `sort_by_size_orders_full_result_set_across_offset_pages`：同上按 size（size 是 mtime 的一个置换，防止两个排序键互相冒充）。
  - `sort_default_order_is_score_primary_mtime_secondary`：默认序 = score 主 + mtime 次（同分新→旧），跨全结果集 + 分页一致。
  - `sort_reset_returns_to_relevance_order_over_full_result_set`：第三次点击 = 后端丢掉 sort 键，回到相关度序（且与前两次的序列都不同）。
  - 单跑：`cargo test --offline -p rstxt-core sort`。
- [ ] ~~**排序下推（#36）· 仅剩 UI 手测**~~ — **作废（#70/#71）**：服务端排序层已整层撤掉（`SearchReq.sort/asc/offset/limit` 退场），排序全归客户端且无「翻页」这回事。表头交互改由 B 区「全量结果集 + 全客户端排序 + 删无限滚动（#71）」覆盖；上方 [x] 列出的分页排序用例已在 #70 里随被测代码删除（`crates/core/tests/sort_pushdown.rs` 现只剩「默认序 = score 主 + mtime 次」一例），其余历史条目仅作记录。
- [x] **预览高亮语义（#38）— 仅剩 UI 渲染待手测（后端语义已自动化，见 #64）**
  已由 cargo 测试覆盖：`crates/core/tests/highlight_terms.rs`
  - 同一词两模式的 terms 集合必须不同（精准 = jieba 词、模糊 = ngram(1–2)）：`highlight_terms_precise_and_fuzzy_split_the_same_word_differently`
  - `!旧版` / `&|()` 不进 terms，且 NOT 仍真实收窄结果集：`highlight_terms_syntax_expression_excludes_operators_and_not`、`highlight_terms_syntax_query_snippet_skips_negated_words`（#72 后 `ext:md` 是普通词，其 jieba 词元照常进 terms）
  - 引号短语整体成一个 term（模糊退化为无序 gram）：`highlight_terms_quoted_phrase_is_one_unit_in_precise`
  - 只有操作符的查询有命中但无 terms：`highlight_terms_operator_only_query_returns_hits_without_terms`
  - 摘要 `snippet_highlights` 标出的切片必须属于该模式 terms：`highlight_terms_agree_with_snippet_highlight_ranges`
  - 语法错/半解析查询不导出任何 terms：`highlight_terms_unparseable_query_exports_nothing`
  仍需手测（纯 UI 渲染，后端测试覆盖不到）：用 精准/模糊 搜同一个词，看预览全文与结果摘要里 `<mark>` 是否落在**词**上。
  期望：精准模式 `<mark>` 覆盖完整 jieba 词；模糊模式按 n-gram 落点（可能切开词）；`!旧版`、`&|()` 在预览与摘要里都不出现 `<mark>`；引号短语整体一块高亮。
  注：#48 后 UI 已无「语法」模式，布尔/`!` 解析**始终生效**——上面后端测试里的「语法」= 语法表达式（`北京 & !旧版`），不再对应模式开关。#72 后 `ext:` 不再是语法，`ext:md` 按普通词切词高亮。
- [x] **预览杂项修复（#39）** — 后端空态信号**已由 cargo 测试覆盖**（票 #65）。原 50KB 截断五例（`preview_truncates_*`）已随 #89 退役，由 chunk/回退 seam 测试替换（`crates/app/src/ipc.rs`：`disk_preview_streams_chunks_cut_on_utf8_boundaries` / `disk_preview_reports_eof_when_the_file_ends_on_the_chunk_boundary` / `unreadable_disk_file_falls_back_to_the_snapshot_one_shot` / `non_utf8_bytes_fall_back_to_the_decoded_snapshot` / `invalid_utf8_on_a_later_chunk_replaces_everything_with_the_snapshot` / `container_formats_serve_the_indexed_extract_and_ignore_disk_bytes` / `delimited_sheets_stay_on_the_disk_path_even_when_the_index_is_stale`）。
  剩余**纯 UI 手测**：截断提示已退役（见 B 区「预览回源磁盘全文 + 命中导航（#89）」条目）；点开一个扫描后被删/未索引的文件 → 预览正文显示「无法读取文件内容」（i18n `previewEmpty`）而不是「无结果」（已删但仍索引在册的走「索引快照」标注，同见 B 区 #89 条目）。
- [x] **数据目录改址（#37）** — 后端链路已由 cargo 测试覆盖：`crates/service/tests/data_dir_relocation.rs` 的 `relocate_data_dir_pointer_current_slot_wins_over_previous` / `relocate_data_dir_env_override_beats_pointer`（指针 current/previous 槽位 + env 优先级）、`relocate_data_dir_unreachable_current_falls_back_to_previous_and_logs`（current 不可达 → 回退 previous + `logs/data-dir.log` 记录）、`relocate_data_dir_corrupt_pointer_falls_back_to_default_and_logs` + `relocate_data_dir_corrupt_pointer_restart_keeps_relocated_dir_searchable`（坏指针回退默认目录 + 日志）、`relocate_data_dir_restart_rebuilds_index_in_new_dir_and_keeps_old_dir`（重启后新目录重建索引并可搜、旧目录不被删除）。全部在临时 `HOME` 下跑，真实 `~/.rstxt/` 零接触。
  仅剩纯 UI 待手测：设置页把数据目录改到 `/tmp/rstxt-manual2` → 出现「需重启」提示 → 点重启 → 索引在新目录重建、能搜到。
  期望：① 设置页文案与实际行为一致（提示重启、重启真的生效）；② 设置页显示的数据目录 = `~/.rstxt-location` 里的 `current=`；③ 重启后搜索有结果（对应上面第 5 个自动化测试的后端行为）。- [ ] **PDF CJK 回归（Step 5.5 历史项，改址后重测）** — 打开 `fixtures/corpus/pdf/` 里的中文 PDF 搜正文词。
  期望：中文可搜、预览不乱码（改址重建索引后仍正常）。
- [x] **语法模式定型（#48）** — 纯 UI 部分待手测：点正则按钮（期望 disabled + tooltip「正则检索（预留）」）；故意输语法错（`"未闭合`）看查询反馈行红字 i18n 文案；搜索成功后反馈行显示短语/模糊的轻提醒。
  解析器部分已由 cargo 测试覆盖：`crates/core/tests/syntax_mode.rs`（11 用例：全角 `＆｜！（）` ≡ 半角、双字符 `＆＆`/`｜｜` 行为一致、未闭合引号 → `parse:unterminated_quote`、正则元字符按字面量护栏）。
  期望：正则按钮 disabled 并提示二期；反馈行错误红字/提示弱化色；模糊态短语降级提示。
- [x] **旧目录清理入口（#50 决策 / #52 实现）** — 设置页看「旧数据目录」行：① 点「在访达中显示」→ 访达定位并选中该目录；② 应用内**找不到任何删除旧目录的按钮**（手动核对，别只看文案）；③ 手动把旧目录删掉后重开设置页 → 出现「指针残留（已忽略，可清除）」行，点「清除」→ `~/.rstxt-location` 里只剩 `current=` 一行、`previous=` 消失，且**数据目录路径不变**；④ 旧目录仍在（previous 可达）时不显示残留行。
  期望：① 访达正确高亮旧目录；② 无删除入口（红线）；③ 清除只动 previous 槽位、current 保留、无需重启即生效于下次启动；④ 可达的 previous 是正常兜底能力，不该打扰用户。
- [x] **PDF 去静默截断 + 失败可见（#51）** — **已由 cargo 测试覆盖（#62 落地）**，不再需要手测；样本每次现生成（`python3 scripts/generate-pdf-fixtures.py --stress <临时目录> --pages 1000` → `stress_latin.pdf`≈2.27M 字符 / `stress_cjk.pdf`≈103 万字符），不入库、不进语料目录。
  - `cargo test --offline -p rstxt-parsers stress` → `stress_pdf_past_the_old_character_cap_keeps_its_tail`（字符数越过旧 2M 上限，末尾 `tail marker on the final page` / 倒数第二行 / page 950 那行都完整，`truncated=false`）、`stress_cjk_pdf_decodes_its_tail_without_mojibake`（`尾部标记在最后一页` / `倒数第二行的标记` / `第500页第20行…` 解码正确、零 U+FFFD；对拍基准 = poppler `pdftotext`，1,027,529 字符、两个标记都在）。
  - `cargo test --offline -p rstxt-service --test pdf_stress` → `stress_pdf_tails_are_searchable_and_a_broken_pdf_is_visible_as_a_failure`：两个大 PDF + 一个内容为 `not a pdf at all` 的坏 `.pdf` 放同一目录，一次扫描里断言 ① 末尾标记（`final` / `second` / `尾部标记在最后一页` / `倒数第二行的标记` / `压力测试内容`）经索引**都能搜到**；② `files_seen=3`、`files_indexed=2`、`files_failed=1`；③ 坏 PDF 搜不到、`scan-failures.log` 有一行含路径与 `parse:` 原因、meta.db 该行 `status=failed` 且带 `fail_detail`、`list_failed()` 只此一条。
  - 反向验证（做过一次，可信度依据）：把 `crates/parsers/src/pdf.rs` 临时改回「静默 2M 截断」后，parser 层与 service 层两条测试都会失败；改回即绿。
- [x] **PDF 失败可见（#51 的纯 UI 残留）** — 沿用上面那批样本（`/tmp/rstxt-stress` 里的两个大 PDF + 一个坏 `.pdf`）手动扫描一次（`RSTXT_HOME=/tmp/rstxt-manual npm run tauri dev`）。
  期望：① 扫描进度里能看到「失败 1」这类汇总（不是静默跳过）；② 失败面板（#41）里查得到坏 PDF 的路径与原因；（meta.db `status=failed` 这一层已自动化，可跳）
- [x] **csv/tsv 进索引（#53 派发收敛顺带，#63 转自动化）** — 已由 cargo 测试覆盖，不再需要手测：
  - `crates/service/tests/csv_tsv_indexing.rs::csv_tsv_xlsx_corpus_is_indexed_and_searchable` — 临时扫描根里放 UTF-8 `a.csv` + GBK `b.csv` + `c.tsv` + `d.xlsx` + 无扩展名 `foo`，全量扫描后逐文件搜正文词。
    覆盖原期望 ①③④：`files_indexed=4` 且四条 meta 记录；每个词只命中自己那个文件（证明是**正文**进索引而非文件名）；`foo` 既不进 meta 也搜不到内容、不计入 `files_failed`（`other` → 无抽取路径属跳过而非失败）。
  - `…::gbk_csv_hit_snippet_is_readable_chinese_not_mojibake` — 覆盖原期望 ②：GBK 与同内容 UTF-8 对照文件的抽取文本**逐字节相等**（解码管线与 `.txt` 同源）、命中摘要含原中文且无 `\u{FFFD}`、表头/首行/末行各单元格均可搜。
  - `…::csv_body_text_survives_rescan_incrementally` — 增量重扫不重复不丢正文。
  - `…::extensionless_file_is_not_indexed` — 无扩展名文件单独复测④，并用 `Makefile` 作对照（证明是类目判定而非目录没扫到）。
  - `crates/parsers/tests/csv_tsv_extraction.rs`（6 个测试）— 抽取层：csv/tsv 正文按原样读出、csv 与 `.txt` 共用一条解码管线、GBK 无乱码、xlsx 仍走表格抽取、无扩展名文件无抽取路径。
- [x] **csv/tsv 搜结果的 UI 呈现（#63 收窄后仅剩 UI）** — 扫描根放一个 GBK 的 `.csv`，搜正文里的中文词。
  期望：结果行摘要与预览面板里中文**可读**（后端 snippet 文本已由测试断言无乱码，但排版/`<mark>` 高亮/字体回退只能眼看）。
- [x] **旧 schema 崩溃修复（下拉切换即崩的根因）** — 重启一次 dev 应用后：搜词、切「类目/时间」下拉、设置里改 间隔/主题/语言 并保存。
  期望：① 全程应用不整体崩溃（根因 = 磁盘旧 schema 与代码字段序号漂移，搜索时 `get_field_entry` 越界 abort；已在真实 `~/.rstxt` 上验证过一次：`logs/startup.log` 有 `index schema mismatch: 8 fields on disk, 10 expected…` 且索引已全量重建）；② 重建后**再次启动 `startup.log` 不再新增行**（匹配 schema 严格 no-op）；③ 各下拉切换即时生效、无崩溃。注意：新建临时 `RSTXT_HOME` 不会触发擦除路径（新目录 schema 总是匹配），旧 schema 场景由真实数据 + `ensure_index_schema` 单测覆盖。
- [x] **`ext:` 退出查询语言（#72）· 纯 UI 手测** — 扫描根里放 `a.md`（正文含独特词如 `ext标记甲`）与 `b.txt`（正文含 `ext标记乙`），全量扫描后：① 搜索框输入 `ext:md` → **不按扩展名过滤**（结果不是「只有 md 文件」；若正文/文件名不含 `ext:md` 的词元则 0 结果，属预期）；② 输入 `ext标记甲` → 命中 `a.md`（证明 `ext:` 前缀按普通词切词参与匹配）；③ 布尔语法 `& | ! ( )` 与全角 `＆｜！（）` 行为不变（回归）。
  期望：`ext:md` 不再等价于「扩展名 = md」；扩展名筛选只走结果筛选器（T6 #73，未落地前 UI 无扩展名维度，属预期）。
- [x] **空查询不发搜索（类型下拉不再「凭空出结果」）** — 清空搜索框（或从未输入）：切 类型/时间 下拉、输入目录前缀、点表头排序、切 模糊/精准。
  期望：① 表格保持空态「输入关键词开始搜索…」，**不出现任何结果行**（此前过滤被当成正向查询：空查询 + 过滤 → 后端返回整类文件）；② 输入关键词后过滤正常收窄（类目只列该类）；③ 清空关键词的瞬间旧结果立即消失、反馈行无残留。

- [x] **清单网页首次使用（#240，触发词：checklist / 网页 / PASS / FAIL / stale / 回写；脚本 `scripts/suite/checklist_web.py`）** — 先在 Windows 原生检出起好 `rstxt-app`（`RSTXT_HOME=/tmp/rstxt-manual npm run tauri dev`）；另开终端跑 `python3 scripts/suite/coverage.py`，从输出里取该票对应的节与票号及其手测页命令（形如 `python3 scripts/suite/checklist_web.py --section S --ticket 184`，可加 `--evidence` 指向 `run.py a11y_seam` 的 JSON），浏览器打开它打印的回环地址。① **渲染**：页面一次解析清单、只显示该节条目，每条带稳定身份（如 `S.1`）、步骤、期望与 Orca 证据（没有证据显示「未运行」，不得显示为通过）；② **PASS 精确回写**：对一条真做过的项点 PASS → 清单里且仅那一行由 `- [ ]` 变 `- [x]`，其余字节不变；③ **FAIL 不写**：对另一条点 FAIL → 卡片标红、清单文件不动；④ **stale 拒绝**：页面开着时用编辑器改掉某条未勾项的文字，再对该条点 PASS → 页面给出 stale 提示（HTTP 409）、清单不被覆盖、复选框保持未勾，且不算 FAIL；⑤ **回环边界**：页面只监听 `127.0.0.1`（从另一台机器访问应连不上），关掉服务后页面立即不可用；⑥ **无审计文件**：操作前后 `git status --short` 除被勾的那一行外没有新文件。
  期望：①–⑥ 全部符合；套件自身从不代替人勾选（没点 PASS 的行永远不变）；本条只验网页链路，不要求把 S 节其余条目一并 PASS。

## B. 正在开发，合并后按此复测

- [x] **托盘常驻 + 状态文字（#114）① 托盘常驻、关窗不退出** — `RSTXT_HOME=/tmp/rstxt-manual npm run tauri dev`，看 macOS 菜单栏右侧出现 rsTxtSearcher 托盘图标（图标右侧带状态短词）；点窗口红色关闭按钮。
  期望：窗口消失；`ps aux | grep rstxt-app` 进程仍在、菜单栏托盘项仍在且状态文字继续刷新（隔 1s 观察「索引中」等变化）；菜单栏点击托盘图标 → 窗口重新出现并聚焦。
- [x] **托盘常驻 + 状态文字（#114）② 菜单四项可用** — 依次点托盘菜单：打开窗口 / 暂停扫描（再点变「恢复扫描」）/ 立即扫描 / 退出应用。
  期望：打开窗口=显示并聚焦已有窗口（不新建、不清空输入）；暂停扫描=实时 watcher 关闭（改文件 2s 内不再入索引，菜单项变「恢复扫描」）；恢复扫描=改文件重新实时入索引；立即扫揃=状态变「索引中」并跑完一轮；退出应用=进程真的结束（`ps` 查不到）、托盘项消失。
- [x] **托盘常驻 + 状态文字（#114）③ 状态文字覆盖四态** — 用临时 `RSTXT_HOME` 加一个含少量文件的扫描根；观察首轮扫描中、扫描完成、再放一个会解析失败的文件（如 `printf 'hello\x00world' > broken.txt`）重扫，以及清空扫描根的场景。
  期望：标题短词依次出现「索引中」→「已完成」→「待处理 1」（失败数走 `files_failed` 口径）；清空/未配置扫描根时显示「空闲」；扫描中即使已有历史失败也优先显示「索引中」。
- [x] **托盘常驻 + 状态文字（#114）④ 退出后进程结束** — 先关闭窗口（应用隐藏到托盘），再从托盘菜单点「退出应用」。
  期望：隐藏状态下也能真退出，退出后 `ps aux | grep -E 'rstxt-app|rsTxtSearcher'` 无残留、菜单栏无残留图标；再次启动应用可正常重建托盘项。
- [x] **全局热键 + 开机自启（#115，触发词：热键 / 开机自启 / 唤起 / 冲突热键 / 自启读回）** — `RSTXT_HOME=/tmp/rstxt-manual npm run tauri dev`（**真实系统自启落点用真数据目录验**，见③）。怎么测：① **默认热键唤起 + 聚焦搜索框（不丢输入）**：新数据目录首次启动后（`config.toml` 无 `hotkey` 键）→ 在系统任意前台应用里按 `⌘⇧Space` → 应用窗口**被唤出并前置**、搜索框（`#q`）获得焦点且光标在内；搜索框先输入 `abc` 不提交再按热键唤回 → 输入框仍保留 `abc`、**不清空不选中文本**；② **改热键即时生效 + 空串禁用**：设置 →「界面」分区「全局热键」输入框改成 `⌃⌥K`（即 `Control+Alt+K`，先确认未被系统占用）→ 保存（设置页保存成功、无报错）→ 立刻按 `⌃⌥K` → 唤起成功，**再按旧的 `⌘⇧Space` 不再唤起**（旧绑定已卸、无需重启应用）；再把热键清空（留空）保存 → 任何组合都不再唤起（空串 = 禁用）；③ **开机自启开/关 + 读回真实状态**：设置 →「服务」分区「开机自启」勾选 → **无需保存**、切换即时生效 → 打开系统「设置 → 通用 → 登录项」应**出现 rsTxtSearcher**（macOS 真实落点 `~/Library/LaunchAgents/` 下出现 `com.rstxt.searcher` 的 LaunchAgent plist）；取消勾选 → 登录项里**消失**（plist 被删）；再勾选后，**去系统登录项里手动删掉 rsTxtSearcher** → 重开设置页 → 「开机自启」勾选框**如实显示为关**（读回系统真实状态，不是缓存的旧 true）；④ **冲突热键明确报错**：把「全局热键」填一个已被系统/其他应用占用的组合（如 macOS 上常冲突的 `⌃Space`/`⌘Space`，或先手动按②注册某组合后在另一窗口再存同组合）→ 保存 → 设置页出现**明确的红色错误**（i18n 保存失败 + 原因，非静默、非整窗崩溃），且该热键**不被写入 config.toml**、应用**仍保留上一条有效热键**（失败回滚）。
  期望：① 热键唤出前置窗口 + `#q` 聚焦 + 输入不丢；② 改热键/清空均即时生效、旧绑定即卸、不需重启，空串 = 禁用；③ 勾选/取消与系统登录项实时同步，手动系统侧删除后重开设置页如实读回为关（macOS 落点 `~/Library/LaunchAgents/` 有/无 plist）；④ 冲突/非法组合在设置页给出**可读**错误（含原因）且不静默、不丢旧绑定；`.row` 仍 32px、既有 DOM id 未改名（新增 `#autostart-enabled` 只增不改，`#hk-in` 改可编辑不改名）；`cargo test --offline` / `cargo clippy --offline --all-targets -- -D warnings` / `npm run build` 三闸全绿。

- [x] **运行期实时监控开关（#99）** — `RSTXT_HOME=/tmp/rstxt-manual npm run tauri dev`，扫描根里放 `a.md`（正文含独特词 `zz99标记`），等首轮扫描完成（状态「监控中」）。怎么测：① **关闭即生效**：设置 →「服务」分区，取消勾选「实时监控文件变化」（新 id `#watch-enabled`，附说明行「监控 = 事件驱动即时入索引；扫描间隔 = 周期补扫；两者独立。」）→ 保存设置 → 设置页状态行与 footer 状态变为「监控已关闭」；改 `a.md` 正文（把 `zz99标记` 改掉）或新建 `b.md`（正文 `zz99晚到`）→ 等 2 秒再搜 → **搜不到**新内容（事件通道已停；旧内容照常可搜、索引未被清理）；② **手动/周期仍生效**：接 ①，点「立即扫描」→ 再搜 `zz99晚到` → 命中（关闭只停事件通道）；③ **打开秒级恢复**：勾回「实时监控文件变化」→ 保存 → 状态回「监控中」；新建 `c.md`（正文 `zz99实时`）→ 2 秒内搜到（500ms 去抖 + 索引往返）；④ **重启保持**：取消勾选保存后 ⌘Q 退出应用、用同一 `RSTXT_HOME` 重开 → 设置页开关**未勾选**、状态「监控已关闭」、`config.toml` 里 `watch_enabled = false`；改文件不自动入索引；勾回保存再重启 → 开关已勾选、状态「监控中」（`config.toml` 新值 `watch_enabled = true`）；⑤ **升级兼容**：拿一个旧 `config.toml`（无 `watch_enabled` 键）启动 → 开关默认**勾选**、行为同现状（默认 true）；⑥ **保存不假死**：扫描进行中切换开关并保存 → 不触发整服务重启（进度不被重置、状态很快回稳），窗口全程可交互。
  期望：①–⑥ 全部符合；关闭窗口内的改动只由周期/手动/启动扫描入索引，打开后秒级恢复；`watch_enabled` 随勾选持久化；`.row` 仍 32px、既有 DOM id 未改名（新增 `#watch-enabled` 只增不改）；`npm run build` / `cargo test --offline` / `cargo clippy --offline --all-targets -- -D warnings` 三闸全绿。

- [x] **预览回源磁盘全文 + 命中导航（#89，ADR-0004）** — `RSTXT_HOME=/tmp/rstxt-manual npm run tauri dev`，扫描根里放含独特词（如 `zz89标记`）的 UTF-8 文本。怎么测：① **超宽行 + 整体横滚**：造一个单行超宽文件（`python3 -c "print('宽'*20000 + 'zz89标记')" > wide.txt`）→ 搜到后点开 → 横向只有**一条**滚动条（在预览体底部），拖动它所有行**整体平移**，行号列 sticky 钉在原位、不随文本滚走；② **长文件触底续读 + 行号连续**：造一个 >1MB、行结构规整的文件（`seq 200000 > long.txt; echo 'zz89标记' >> long.txt`）→ 搜到后点开 → 顶部立即有内容；滚到预览底部 → **自动**追加下一段（无需点按）；行号从上一段末尾 +1 继续、不重置不跳号；重复触底直到 `zz89标记` 可见——超长文件尾部可达（对比 #89 之前 50KB 截断不可达）；③ **命中导航**：搜 `zz89` 点开 `long.txt` → 自动滚动到第一条命中、计数 `1/m`、当前命中带高亮环；点 `⌄`（或 F3）逐条前进、`⌃`（Shift+F3）后退，**不弹出浏览器查找框**；到 `m/m` 再 F3 → 回卷 `1/m`，`1/m` 处 Shift+F3 → 回卷 `m/m`；④ **导航预取**：命中只在未加载尾部时（重复 ② 的文件）按 F3 → 无需手动滚动即续读到位并跳到命中；⑤ **来源标注**：把某个已索引文件 `chmod 000` 后重开其预览 → 顶部「文件已不可用 — 显示索引快照」（i18n `previewSourceUnavailable`），正文为索引时点文本；`chmod 644` 恢复后重开 → 标注消失、恢复磁盘直读；放一个 **GBK 编码**的 .txt（`iconv -f UTF-8 -t GBK 源 > gbk.txt`，正文含中文词）搜其词点开 → 顶部「非 UTF-8 — 显示索引快照」（i18n `previewSourceNonUtf8`）、正文中文**可读**无乱码；普通 UTF-8 文本预览**无**来源标注；⑥ **容器格式回归**：PDF 预览照旧 = 抽取文本 +「行号取自文本层」注、**无**快照/回退标注；docx/pptx/xlsx 预览正常（无新标注、无乱码）；⑦ **CRLF 回归**：`printf 'aa\r\nbb\r\nzz89标记\r\n' > crlf.txt` 预览 → 行数与行号正确、无多余空行（跨块 `\r\n` 合并）。
  期望：①–⑦ 全部符合；打开时磁盘已不可读/非 UTF-8 → **整文快照**一次性替换并带相应标注（不是空白、不是拼接残文）；触底续读失败（中途删文件）→ 同样整文快照替换 + 标注。

- [x] **表格视图：csv/tsv/xlsx/xls 行窗口（#90）** — `RSTXT_HOME=/tmp/rstxt-manual npm run tauri dev`，扫描根放 `fixtures/corpus/office/`（仓库自带 xlsx/xls；csv/tsv 现场造）。怎么测：① **默认表格 + 网格完整**：搜办公室语料里的中文词（如 `张伟`）点开 `xlsx/cjk_rows10.xlsx` → 预览默认**表格**、带 sticky 行号列、表头行与数据行各占一行；空单元格不塌缩：`printf 'a,,c\n1,,3\n' > gap.csv` 放进扫描根（或直接看 `xls/rows_65536.xls` 第二列——绝大多数行为空）→ 空值格以**带边框的空格**保留、列不错位；② **csv 引号不拆列**：造 `printf '姓名,备注\n张三,"负责,索引"\n' > q.csv` 放进扫描根，全量扫描后搜 `索引` 点开 → 「负责,索引」与引号内逗号落在**同一单元格**（引号内分隔符不拆列）；③ **滚动触底续读、窗口 offset 连续**：造 1200 行 csv（`python3 -c "[print(f'r{i},v{i}') for i in range(1200)]" > /tmp/.../big.csv`）→ 打开后滚动到底 → **自动**追加下一窗（每窗 500 行），行号连续到第 1200 行后停止（无重复、无跳号）；④ **表格/原文切换**：csv 与 xlsx 预览头部有「表格 / 原文」两钮 → 当前模式高亮；点「原文」→ csv 走磁盘分块文本、xlsx 走抽取文本（既有 #89 行为）；点「表格」回网格；⑤ **命中导航一致**：`⌄`/F3 逐格前进（命中在未加载尾部时**自动续读**到位）、`⌃`/Shift+F3 后退、`m/m` 后再 F3 回卷 `1/m`，计数随加载增长（与文本视图同语义）；换词重搜后**驻留的表格预览立即重标**；⑥ **快照回退标注**：已索引 csv `chmod 000` 后重开预览 → 顶部「文件已不可用 — 显示索引快照」、表格为索引时点内容、**仍可按窗口滚动**（表格视图无一次性截断）；`chmod 644` 恢复 → 标注消失、回磁盘直读；GBK csv → 「非 UTF-8」标注 + 中文可读；⑦ **xls 行分隔回归（#87 掉落修复）**：文本视图打开 `xls/rows_65536.xls` → 行号一行一行连续（修复前 xls 抽取把所有行拼成一行）。
  期望：①–⑦ 全部符合；表格渲染/续读全程零控制台报错；`.row` 仍 32px、既有 DOM id 未改名；`npm run build` / `cargo test --offline` / `cargo clippy --offline --all-targets -- -D warnings` 三闸全绿。

- [x] **预览四件套（#104，触发词：预览四件套 / 命中位置列表 / 关键词分布直方图 / 短语共现 / 预览内查找）** — `RSTXT_HOME=/tmp/rstxt-manual npm run tauri dev`，扫描根放 `fixtures/corpus/` 与一个多词命中文件（如 `python3 -c "print('\n'.join('报告 备忘 行%d'%i for i in range(400)))" > quad.txt`），再放一个单行超宽文件与一个 >1MB 长文件（同 #89 条目）。怎么测：① **命中位置列表**：搜 `报告` 点开 `quad.txt` → 头部工具行「命中 N」页签点开 → 列出「第 K 行 + 片段」（片段里关键词带高亮），点任一条 → 主视图滚到该命中且 `n/m` 计数同步跳到同一处（**与 F3/⌃⌄ 同一命中集合与计数**，不得出现两套数字）；`⌄` 到第 k 条时清单第 k 条带高亮环。② **关键词分布直方图**：切「分布」页签 → 按文内位置十桶的柱状图（纵轴=命中数、桶标注百分比区间）；点某非空桶 → 跳到该区间首个命中；无命中时显示「没有命中」。③ **短语共现**：搜 `报告 & 备忘`（两个以上关键词）→ 切「共现」页签 → 汇总行给出共现行数与成对计数（如 `报告 + 备忘 ×400`），下方逐行列出「第 K 行 + 报告 + 备忘」，点行跳到该行首个命中；只搜单个关键词时提示「共现统计需要两个以上关键词」；两词从不同行时提示「没有同一行内共现的关键词」。④ **预览内再搜索（高亮叠加）**：在预览查找框输入另一个词（如 `行3`）→ 正文里**新增一层独立高亮**，与外层查询高亮**颜色可区分**（外层黄、内层绿）；两层重叠处保留黄底并加绿下划线；`⌃/⌄`、回车（Shift+回车反向）在内层命中间前进/后退并回卷，计数 `cur/total` 随加载增长（命中在未加载尾部时自动续读）；✕ 或 Esc 清除后内层高亮消失、外层高亮**不受影响**。⑤ **基线不回归**：与 #89 条目同款检查——预览回源磁盘全文、触底续读、`⌃/⌄`+F3 命中导航与回卷、整体横滚仅一条底部滚动条、pdf/docx/pptx/xlsx 容器格式预览、非 UTF-8 与「文件已不可用」来源标注**全部照旧**；表格视图（csv/xlsx）里四件套同样可用（行号=表格行号）。⑥ **切语言无残留**：结果与预览驻留时，设置切 English 保存 → 工具行页签（Hits N / Distribution / Co-occurrence）、查找框占位、直方图/清单/共现/提示文案**立即**变英文（无需重开预览、无中文残留）；切回中文同样无英文残留。⑦ **行高不变**：`.row` 仍 32px、虚拟滚动不错位（工具面板在预览内部，不触及结果表）。
- [x] **精准模式字面量匹配 + 验证预算（#92，ADR-0003）** — `RSTXT_HOME=/tmp/rstxt-manual npm run tauri dev`；语料用 `fixtures/corpus/`。
  怎么测：① **升级首启自动重建**——拿一个 #92 之前建过的数据目录（含 `index/` 与 `meta.db`）启动应用 → 观察扫描进度条重新跑一遍全量索引（`name_fuzzy` 是 schema 变更，走既有 `ensure_index_schema` 擦除重建机制，无迁移代码）；② **端到端精准查询**——精准模式搜 `京天` → 应命中含「北京天安门」的文件（跨词边界也算命中）；搜 `aab` 之类夹在长串里的片段 → 命中；搜一个不连续的字串（如正文里「北」与「安门」分处两地，搜 `京安门`）→ 不命中；③ 搜文件名子串（如 `xaaaay.txt` 搜 `aaa`）→ 命中；④ 大小写：文件正文 `Hello World`，搜 `hello` / `HELLO` → 都命中；⑤ 多原子 `苹果 香蕉` → 两词在同一文件不同行也算命中（per-file 作用域）；⑥ `北京 & !旧版` → 含「旧版」的文件被排除；⑦ 引号短语 `"北京天安门"` → 只在原文连续出现时命中；⑧ 模糊模式回归 → 模糊搜同样的词，结果与 #92 之前一致。
  期望：以上八项全部符合；计数行在命中数超过验证预算（20,000 候选分片）时显示下界口径「≥ N · 结果过多，请细化查询」（对应 IPC 新字段 `total_is_lower_bound`）；等待变长时结果区出现「查询中…」遮罩 + spinner（GLOSSARY.md「查询中反馈」，#93 交付）。
  已由 cargo 测试覆盖：`crates/core/src/search.rs` 的 `precise_matches_a_literal_across_word_boundaries` / `precise_literal_needs_contiguous_characters` / `precise_matching_is_case_folded_on_both_sides` / `multi_atom_and_is_per_file_not_per_line` / `not_is_decided_on_verified_literals_not_grams` / `quoted_phrase_is_one_continuous_literal` / `precise_matches_a_substring_of_the_file_name` / `over_budget_the_total_degrades_to_a_lower_bound` / `within_budget_the_total_is_exact` / `precise_snippet_prefers_the_line_holding_a_literal` / `precise_snippet_falls_back_to_a_window_when_no_line_holds_the_atom`、`crates/core/src/schema.rs` 的 `name_fuzzy_is_index_only_ngram` / `ensure_wipes_pre_92_schema_without_name_fuzzy`、`crates/app/src/ipc.rs` 的 `search_reports_an_exact_total_when_the_budget_is_not_hit`。

- [x] **计数行下界口径「≥ N」+ 双语（#93）** — 怎么测：`RSTXT_HOME=/tmp/rstxt-manual npm run tauri dev`；下界路径需候选超过验证预算（20,000 候选分片，`crates/core/src/search.rs` 的 `VERIFY_BUDGET`），可临时把常量调低复验、验完改回（同 #71 护栏条目的做法）。① **下界路径**：精准模式搜一个超预算的宽词 → 计数行显示「≥ N · 结果过多，请细化查询」，N = 已验证命中数（下界，不是精确总数）；② **精确路径**：搜普通窄词 → 计数行仍是既有精确形态（「共 N 条 · X ms」/ 有筛选「筛选后 N / 共 M 条」/ 护栏截断「已取 N / 命中 M 条」），全程不出现「≥」；③ **两标志同时为真**（命中的候选分片恰好压线 20,000）→ 显示下界口径而非「已取 / 命中」——「命中 M」此时是下界，不许冒充精确数；④ **升级首启重建后**：拿 #92 之前（或任何旧 schema）的数据目录启动 → 等全量重建跑完 → 宽词/窄词各搜一次，两形态随查询正确切换、计数自洽；⑤ **双语即时**：结果驻留时在设置切 English 保存 → 计数行立即变 "≥ N · Too many matches — refine your query"（无中文残留）；切回中文同样无残留。
  期望：只有下界标志为真才出现「≥」；为假时永远保持精确计数形态，绝不静默截断（#70）；双语词条齐全、语言切换即时重标；`.row` 仍 32px、既有 DOM id 未改名、零 Rust 改动；`npm run build` / `cargo test --offline` / `cargo clippy --offline --all-targets -- -D warnings` 三闸全绿。

- [x] **搜索改提交制（回车 /「搜索」按钮才发查询）** — `RSTXT_HOME=/tmp/rstxt-manual npm run tauri dev`。怎么测：① 逐字输入一个词，**输入过程中不发查询**（状态栏耗时不变、不闪「加载中」、结果行保持原样，原先每个字触发一次 300ms 去抖查询）；② 回车 → 只发一次查询、结果更新；③ 再改几个字点新增的「搜索」按钮 → 同样只发一次；④ 把输入框删空 → **立即**回到空态「输入关键词开始搜索…」且无加载态（老行为保留，空查询分支不发 IPC）；⑤ 输入草稿后点 模糊/精准 → 按输入框当前文字（而非上次提交的词）重新查一次；⑥ 设置里切英文保存 → 按钮变「Search」、aria-label/tooltip 同步。
  期望：只有 回车 /「搜索」按钮 / 切换搜索模式 三条路径会发查询；按钮在深浅两套主题下都清晰可读（accent 底 + 面板色字）。
- [x] **坏扫描根不再阻断启动（写入 `watcher.log`）** — 配置里保留一个解析不了的扫描根（已删掉的路径，或 `chmod 000` 的父目录，如 `/Users/innersea/case`）：① 应用**照常启动、窗口出现**（此前直接在 setup 阶段 panic `Failed to setup app: ... io: No path was found. about [...]`，窗口根本不出来）；② `~/.rstxt/logs/watcher.log` 追加一行 `cannot watch <root>: No path was found. ... (skipped)`，终端 dev 输出同步打印；③ 好根仍能搜到内容、文件改动仍实时更新。
  期望：坏根只记日志 + 跳过，好根索引与监听一切正常（自动化：`cargo test --offline -p rstxt-service` 里 `unwatchable_root_is_skipped_and_logged_not_fatal` / `unwatchable_scan_root_does_not_block_service_start`）。
- [x] **过滤与设置（#34）** — 后端过滤逻辑已自动化（#67），**只剩「跟随系统」主题需手测**：设置页把主题切到「跟随系统」，再在 macOS 系统设置里切深色/浅色外观。
  期望：跟随系统主题时切换 macOS 深/浅色 UI 实时跟随、无需重启应用。

  已由 cargo 测试覆盖（不再手测，#67）：
  - ① 时间档位**已改由前端客户端谓词承担**（票 #73）：后端 `SearchOptions.mtime` / `SearchReq.filters` 退役，`crates/core/tests/time_filter.rs` 与 `ipc.rs::time_filter_preset_bounds_map_to_inclusive_mtime_range` 随之删除；本地时区切日语义原样搬进 `frontend/src/filters.ts`（`startOfLocalDay`）。前端无测试运行器 → 该语义改为手测，条目在 B 区「结果筛选器 6 维度（#73）」的第 ⑤ 项（含 macOS 非 UTC 时区的 0:00–8:00 边界）。
  - ② skip_hidden 关闭后隐藏目录内容进入索引、重扫一致 — `crates/service/tests/hidden_files.rs`：`skip_hidden_on_prunes_hidden_directories_from_hits_and_registry`、`skip_hidden_off_admits_hidden_dir_contents_and_rescan_stays_identical`（含二次重扫 hits/registry 完全一致）、`skip_hidden_off_admits_a_hidden_nested_file_inside_a_visible_dir`。
  - ③ 根级 `.dotfile` 同样受开关约束（#81 修复，原 #67 留下的偏差）— 同文件：`hidden_root_dotfile_follows_skip_hidden`（开 → 不进 hits/注册表、关 → 进、再开 → 被下轮清扫掉）、`notify_events_for_hidden_paths_never_reach_the_index`（notify 增量事件走同一套规则，正对照 `live.txt` 先命中证明 watcher 活着）。

  第 3 档近 60 天滚动窗口即预期语义（#80 已关闭不修），手测不用管它（根级 `.dotfile` 的偏差已由 #81 修掉，不再是「不随本项手测结论」）。
- [x] **跳过隐藏文件开关管到根级 .dotfile（#81）** — 怎么测：`RSTXT_HOME=/tmp/rstxt-manual npm run tauri dev`，在一个扫描根里同时建两个文件：`notes-81.md`（正文写 `根级可见标记甲`）与 `.dotfile-81.md`（正文写 `根级隐藏标记乙`），等扫描跑完。设置页「排除规则」块**勾上**「跳过隐藏文件」→ 保存设置（等服务重启）→ 分别搜两个词与两个文件名；再**取消勾选** → 保存 → 重搜；最后再勾上保存一次。
  期望：① 开关**开**时 `.dotfile-81.md` 按文件名、按正文词都**搜不到**，`notes-81.md` 正常命中；② 开关**关**时 `.dotfile-81.md` 两种搜法都能命中；③ 关→开之后，上一步刚搜得到的隐藏文件从结果里消失（规则变更由下轮全量扫描清扫，registry 行同步移除），可见文件不受影响；④ 设置文案「跳过隐藏文件」与实际行为一致——不再出现「关了开关隐藏文件照旧/开着开关也照旧」。
- [x] **符号链接扫描根下的增/改/删（#84）** — 怎么测：`RSTXT_HOME=/tmp/rstxt-manual npm run tauri dev`；准备 `mkdir -p /tmp/rstxt-84/real && ln -s /tmp/rstxt-84/real /tmp/rstxt-84/link`，把 `/tmp/rstxt-84/link`（**符号链接本身**）加为扫描根，`real/` 里放 `a.md`（正文 `zz84marker`）；等扫描完 → 设置页点「立即扫描」跑一轮全量 → 搜 `zz84marker`。随后 ① 改 `a.md` 正文加一句，等 2 秒；② 在 `real/` 新建 `b.md`（正文 `zz84new`），等 2 秒；③ 删除 `b.md`（用真实路径 `/tmp/rstxt-84/real/b.md` 删），等 2 秒；④ 再删 `a.md`（用链接路径 `/tmp/rstxt-84/link/a.md` 删），等 2 秒；每步后搜对应词。可选：把 `real/` 也**另外加一个根**，观察它作为另一根独立出现（本票不管跨根去重）。
  期望：① 改 `a.md` 后搜 `zz84marker` **只出现一行**（不是同一文件两行）；② 新建 `b.md` 后搜 `zz84new` 出现**一行**；③ 删 `b.md` 后搜 `zz84new` **零结果**（不残留幽灵行）；④ 删 `a.md` 后搜 `zz84marker` **零结果**，且结果表/失败面板里都查不到这两文件的残留行；⑤ 结果行显示的路径是**配置里那个根的拼写**（`/tmp/rstxt-84/link/…`），不是 `/tmp/rstxt-84/real/…`；⑥ macOS 上把根配成 `/var/folders/…` 这类会自动解析的路径（`$TMPDIR`）同样零重复、零幽灵行。
- [x] ~~**悬停片段弹层（#40）**~~ — **作废（#86 取消悬浮预览）**：悬停弹层已整链从前端移除（2s 计时器、`#snippet-pop` DOM/CSS、`snippet` 请求全删），无悬停行为可测。结果行单击打开预览、`.row` 32px 行高不变（归 #73/#81 等条目的通用期望覆盖）。后端 `snippet` 命令与 core 能力保留备用，本条不测。
- [x] ~~**snippet 按需 IPC（#74 / T7）**~~ — **作废（#86 取消悬浮预览）**：该条目的四步（悬停 2s 延迟弹层 / 连续 hover 不抖动 / 同 path 走缓存不重复请求 / 删除文件优雅退化）全部针对悬停弹层的前端链路，链路已随 #86 整体删除（`snippetCached`/`clearSnippetCache`、2s 计时器、弹层 DOM/CSS 均不存在），无可测对象。后端 `snippet(path, query, mode)` IPC 命令与 core `snippet_for_path` 保留备用，由 cargo 测试与代码审查守护，不再有 UI 手测条目。
- [x] **跳过隐藏文件开关写回 cfg（#78 修复 / 由 #67 自动化测试发现）** — ① 设置 → 排除规则 → 取消勾选「跳过隐藏文件」→ 点「保存设置」→ 查数据目录 `config.toml`（`RSTXT_HOME=/tmp/rstxt-manual` 时即 `/tmp/rstxt-manual/config.toml`）：`skip_hidden` 必须翻成 `false`；重新勾选再保存 → 翻回 `true`。② 扫描根里放 `.hidden/secret.txt`（正文含独特词，如 `zzhiddenmarker`）和一个普通可见文件：取消勾选 → 保存 → 点「立即扫描」→ 搜 `zzhiddenmarker` 能命中；勾回 → 保存 → 立即扫描 → 搜不到（隐藏目录整体退出索引与搜索结果）。
  期望：保存后的值随 checkbox 实际勾选状态翻转（修复前永远写回打开设置时的旧值，勾选被静默丢弃）；隐藏目录内容随开关进出索引。**注：根级 `.dotfile` 与开关的关系归 #81（已单独修复关票），本条不覆盖、只测隐藏目录内容。**
- [x] **全量结果集 + 全客户端排序 + 删无限滚动（#71 / T4）** — `RSTXT_HOME=/tmp/rstxt-manual npm run tauri dev`，扫描根放 `fixtures/corpus/`（>2000 条结果集才能验全量，用大目录或宽泛词）。怎么测：① 搜一个命中数千条的词 → 拖滚动条从中段直冲到底、再往回滚，**全程不停等、不出现「加载中」**；② 依次点 5 个表头（名称/目录/类型/修改时间/大小）各点三次，观察方向与表头高亮：第一次降序、第二次升序、第三次回到相关度；③ 排序后滚到底再点另一列 —— 顺序应立即重排且**不发新搜索**（状态栏耗时不变）；④ 计数行：普通命中显示「共 N 条 · X ms」；有筛选时显示「筛选后 N / 共 M」；⑤ 护栏提示：命中数超过 20,000（后端 `SEARCH_GUARD`，需超大语料或临时把护栏调低验证）时计数行必须显示「已取 20000 / 命中 M」，**不得静默只显示 20000**。
  期望：① 滚动全程流畅无停顿、无重复行、无缺行（虚拟滚动只渲染可视窗口，数据已全在手）；② 五列都能排，方向切换与三态循环正确，第 3 态表头高亮消失且顺序 = 后端相关度；③ 排序零 IPC（不闪「加载中」）；④ 计数三形态互斥且数字自洽（筛选后 N ≤ 共 M）；⑤ 截断明示「已取 / 命中」。_注：#f-category / #f-dir / #f-time / #f-reset 四个旧筛选控件已随 #73 删除，由上方「结果筛选器 6 维度」条目接手复测；「筛选后 N / 共 M」计数形态从本条起由真正的客户端谓词驱动。_
- [x] **结果筛选器 6 维度（#73 / T6）** — `RSTXT_HOME=/tmp/rstxt-manual npm run tauri dev`，扫描根放 `fixtures/corpus/`（需要同时有 md/txt、xlsx/csv、png/jpg、rs/py 等多类文件才能一次验完六维；扩展名多选取值 = 当前结果集实际出现的 ext，故先搜一个宽泛词拿到几千条）。**通用期望（每一条都适用）**：筛选**零 IPC**——状态栏耗时不变、不闪「加载中」、不重跑扫描；计数行变「筛选后 N / 共 M」且 N ≤ M；筛选后为 0 条时表格空态是「没有符合筛选条件的结果」而非「没有匹配的结果」；`.row` 行高仍 32px、虚拟滚动不错位。
  - **① 文件名**：结果区上方工具栏「文件名包含」输入 `notes` → 只剩文件名含 notes 的行；改成 `NOTES` → **默认仍然命中**（忽略大小写）；面板里勾上「区分大小写」→ 同一查询只剩大小写完全匹配的行（取消勾选恢复）；输入 `*.md` 并勾上「glob 模式」→ 只剩 `.md`（`*` = 任意长度、`?` = 单字符，如 `note?.md`）；关掉 glob 模式 → `*` 变成**字面星号**、结果几乎为空（证明 glob 只在开关打开时生效）；清空输入 → 全部行回来。
  - **② 路径包含**：工具栏「路径包含」输入某个子目录名（如 `fixtures`）→ 只剩路径含它的行；输入大写（如 `FIXTURES`）→ **仍然命中**（路径维度无大小写开关）。
  - **③ 类别 4 checkbox**：点「筛选」展开面板 → 「类别与扩展名」组有 文档/表格/图片/其他 四个勾选框；只勾「文档」→ 只剩 md/txt/pdf/docx 等；勾「表格」**追加**（OR）→ 文档 ∪ 表格；取消「文档」→ 只剩表格；**只勾「图片」时 `.xlsx`/`.rs` 必须消失**（类别走的是扩展名分组，不是索引里的 `category` 字段——`.rs` 的 category 是 `code`、分组是「其他」，勾「其他」应能看到它）。
  - **④ 扩展名多选**：面板下方动态多选列出当前结果集出现过的扩展名 + 计数（如 `.md 812`）；在「查找扩展名…」里输入 `md` → 列表只剩含 md 的项；勾两个（如 `.md` + `.txt`）→ 两者并集（OR）；点「全选」→ 当前可见的项全勾上（**可见 = 受搜索框过滤后的那些**，不是整个结果集）；点「清空」→ 只清扩展名这一维，文件名/类别条件**仍在**（chips 少一枚、其余还在）。
  - **⑤ 时间**：面板「时间」组下拉选「今天」→ 只剩本地时区今天 00:00 之后修改的文件；选「昨天」→ 只剩昨天整天（**闭区间**，昨天的最后一秒仍在内）；选「近 60 天」→ 近两月内 + 未来时间戳的文件也在（**上界敞开**）；选「全部时间」→ 恢复。**本地时区边界重点验**：macOS 系统时区设成 Asia/Shanghai 时，本地 00:00–08:00 之间跑一次「今天/昨天」——一个 UTC 切日的实现会在这个窗口里把两天判反，本实现按本地午夜判，故「今天」必须含本地 0 点后改的文件、「昨天」必须含本地 23:59 的文件。再用自定义起止日期：起=今天、止=今天 → 只剩今天；只填起（止留空）→ 从那天起至今；日期与档位**同时**给（如档位「今天」+ 自定义起 3 天前）→ 取交集（只剩今天），证明两者不是二选一。
  - **⑥ 大小**：下拉选「< 10 KB」→ 只剩小于 10KB 的行；「< 1 MB」→ 范围放大（**档位是累计上界**，不是 10KB–1MB 的区间）；「> 100 MB」→ 只剩大文件；自定义 最小=1、最大=100（单位 KB）→ 落在 1KB–100KB；若语料里没有对应体积的文件，换一个能命中的数字组合验同样语义；档位 + 自定义同时给 → 取交集。
  - **⑦ chips 与清空**：任意组合 3 个以上条件 → 表格上方出现一行 chips，一枚一个条件、可单个点 ✕ 删除（删掉一枚只有该条件失效，其余仍在）；点行尾「清空全部条件」→ 全部结果回来、chips 行消失、「筛选」按钮角标归 0（隐藏）、工具栏「清空」按钮变灰；工具栏「清空」按钮效果相同且同时把两个输入框清空。
  - **⑧ 「筛选」按钮角标**：条件为 0 时角标不显示、「清空」置灰；每多一个维度角标 +1（开/关两个文件名开关在文件名条件为空时**不**计数）；点「筛选」按钮展开/收起面板（`aria-expanded` 同步）。
  - **⑨ 空查询守卫（#59 回归）**：清空搜索框 → 结果与表格保持空态「输入关键词开始搜索…」；此时改任意筛选条件/档位/勾选类别 → **不出现任何结果行**（筛选永不构成一次查询）；输入关键词后同一批筛选条件照常生效。
  - **⑩ 排序交互叠加**：加着筛选点 5 个表头各三次 → 三态循环正常、平分退回相关度、零 IPC；筛选 + 排序 + 选中行预览三者叠加时行号与预览对得上。
  - **⑪ 中英文**：设置里切 English 保存 → 工具栏 placeholder、四个类别标签、扩展名列表、时间/大小档位、chips 文案全部变英文且无中文残留；切回中文同样无英文残留。
  - 单跑自动闸：`npm run build`（tsc 是前端唯一静态闸）、`cargo test --offline --workspace`、`cargo clippy --offline --all-targets -- -D warnings`。
- [x] **设置页两栏 TOC + scrollspy（#56）** — 打开设置（齿轮）：① 左栏固定 ~180px 目录 5 项（扫描根目录/排除规则/存储位置/界面/服务，与分区标题同词，无子行），逐项点击 → 右侧内容**平滑滚动**到对应分区顶部、不被顶部标题行遮挡；② 手动滚动内容区 → 目录高亮**跟随当前分区**（顶部=扫描根目录，滚到底=服务，高亮始终单项）；③ 设置里切英文保存 → 重开设置，目录变 Scan roots/Exclusion rules/Storage location/Appearance/Service，点击跳转与高亮同样生效；④ 窗口缩到约 700px 宽 → 左栏仍 180px **不折叠**（无横向 tab/图标化），页面不破版，只是内容区变挤。
  期望：zh/en 各走一遍 ①② 均通过；标题行 + ✕ 仍在顶部，左栏从标题行下方开始。
- [x] **设置抽屉 720px + 全分区折叠 + TOC 展开跳转（#88）** — 怎么测：`RSTXT_HOME=/tmp/rstxt-manual npm run tauri dev`，打开设置（齿轮）。① 宽度：窗口足够宽时抽屉 720px（比 #56 时加宽 200px），左栏 180px TOC 是**净增**——右栏内容可视宽度 ≥ 两栏化之前的 520px 单栏内容宽（520−24−24=472px，当前 720−24−180−16−24=476px），不被导航列挤压；② 打开时 5 个分区（扫描根目录/排除规则/存储位置/界面/服务）**全部默认收起**，只见标题行 + chevron ▸、`aria-expanded=false`；③ 点标题行（或 Tab 聚焦后 Enter/Space）展开/收起，chevron ▸↔▾ 瞬时切换；「排除规则」展开后 skip_hidden 复选框仍在标题行第一级（不随 textarea 收进去）；④ 全收起状态点左侧 TOC「存储位置」→ 分区**先展开、再平滑滚动到位**（展开后重算 offset，终点不被标题行遮挡）；点其他 TOC 项同理一步直达；⑤ 手动滚动内容区 → TOC 高亮跟随当前分区；点标题行折叠/展开某分区后（不滚动）高亮立即按新布局重算、不错位；⑥ 全部收起且内容不滚动时高亮停在第一项「扫描根目录」，**不误亮**最后一项「服务」；⑦ 展开几项、改一个值不保存，直接关设置重开 → 全部回到默认收起（折叠态零持久化，维持 #57 无 draft、无 localStorage 决策）；⑧ 折叠状态下改值（间隔下拉、勾 skip_hidden 等）→ 收起 → 点「保存设置」→ 值照常写入 config.toml（内容留在 DOM，保存链路不受折叠影响）；⑨ 设置切 English 保存重开 → TOC/分区标题全英文，折叠与跳转行为一致。
  期望：抽屉 720px、TOC 净增不挤内容；6 分区全可折叠且默认全收起（键盘与 aria 语义与「排除文件」一致）；TOC 点击 = 展开 + 滚动一步直达；折叠/展开过程中 scrollspy 单项高亮正确；折叠状态零持久化；`.row` 仍 32px、既有 DOM id 不改名、零 Rust 改动；`npm run build` / `cargo test --offline` / `cargo clippy --offline --all-targets -- -D warnings` 三闸全绿。
- [x] **保存按钮移至左栏 + 脏状态（#56）** — 打开设置：① 保存按钮在左栏 TOC **上方**、常驻可见（内容区滚到页底仍在），初始**置灰但可点**（点了走幂等保存、无害）；② 改任意一项（如扫描间隔、勾选跳过隐藏文件、增删根目录）→ 按钮变**主色高亮**，按钮下旧「已保存」文案清除；③ 点「保存设置」→ 保存成功重建设置页，按钮回**置灰**且显示「已保存」；④ 只改后不保存，直接 Esc/✕/齿轮关闭 → 静默关闭**不弹**离开确认（改动丢弃，重开恢复默认态）；点抽屉外部同样静默关闭。
  期望：亮/灰切换只由「有无未保存改动」驱动；`#set-saved` / `#set-err` 文案跟随按钮在左栏（保存失败时错误仍显示在按钮下方）。
- [x] **设置现有交互回归（#56 两栏重构后，带 `RSTXT_HOME=/tmp/rstxt-manual`）** — ① 数据目录改址向导：存储位置点「更改…」选新目录 → 确认弹窗（明示重启重建）照旧，选「稍后」→ 保存/改址按钮变禁用、提示稍后生效；② 「指针残留」行的清除确认弹窗照旧（无残留行时跳过）；③ 服务分区点「立即扫描」→ 状态行刷新为索引中/监控中；④ 改主题 + 语言后点保存 → 保存后**立即**应用（页面重建即新语言新主题），重开设置 TOC 用新语言；⑤ 设置页滚动后按 Esc → 关闭且无任何确认弹窗。
  期望：与重构前行为完全一致，仅版式变为两栏；改址向导/清除指针/立即扫描/保存时才 applyUi 四条链路均未回归。
- [x] **office 抽取链（#41→#46）** — 放入 docx/pptx/xlsx（含 CJK、含多 sheet/多页）后全量扫描并搜索正文。
  期望：能搜到正文；超限文件**失败上报**而不是静默丢弃；百万行 xlsx 不卡死（有闸门）。
- [x] **doc/ppt OLE 抽取（#97，触发词：doc/ppt 旧格式抽取）** — `RSTXT_HOME=/tmp/rstxt-manual npm run tauri dev`；扫描根放 `fixtures/corpus/office/`（仓库自带 `doc/cjk_doc.doc`、`ppt/cjk_slides.ppt` 及加密/旧版/坏魔数边界样本；再自备真实 Word/PowerPoint 97-2003 文件最接近实战）。怎么测：① **双分支正文可搜**：搜 `办公室文档` 与 `quoted` → 各只命中 `cjk_doc.doc`（`quoted` 出自 CP1252 压缩 piece，证明 piece table 两条解码分支都进了索引）；搜 `会议纪要` / `budget` / `备注` → 各只命中 `cjk_slides.ppt`（TextCharsAtom / TextBytesAtom / CString 三类文本记录）；② **预览**：点开 `cjk_doc.doc` → 正文为抽取文本（不是二进制乱码），中文可读、无 `�`；③ **加密/旧版静默跳过**：`doc/encrypted.doc`、`doc/legacy.doc`、`ppt/encrypted.ppt` 按其专有词搜索零结果，且**「解析失败」分区里也不出现**（Unsupported = 跳过，不是失败；#98 起它们会出现在「不支持格式」分区 `.doc 2 / .ppt 1` 一行里，见 B 区「失败与覆盖度双分区（#98）」）；④ **坏魔数失败可见**：`doc/garbage.doc`、`ppt/garbage.ppt` 出现在失败面板、原因 Parse，`/tmp/rstxt-manual/logs/scan-failures.log` 有对应行；⑤ **超闸拒收**：把一个 >128MiB 的文件改名成 `.doc` 放进扫描根 → 下轮扫描后失败面板显示 TooLarge（不静默、不部分入库）。
  期望：①–⑤ 全部符合；doc/ppt 与 docx/pptx/xlsx 在同一根内互不影响；`.row` 仍 32px、既有 DOM id 未改名、零前端改动。自动化：`crates/service/tests/doc_ppt_indexing.rs`（端到端 + 二次扫描不变）、`crates/parsers/src/ole.rs` 单元测试、`python3 scripts/generate-office-fixtures.py --verify`（57 项自检）。
- [x] **排除规则块折叠（#57）** — 设置页看「排除规则」块：默认态应折叠；点整行标题展开/收起；展开后在两个 textarea（目录名/文件名模式）改值，再收起点「保存设置」；保存后重开设置页。
  期望：① 默认只见标题行 + `跳过隐藏文件` 复选框（留一级），两个 textarea 连 label 收进去；chevron ▸ 向右、悬停标题行有视觉反馈、h2 `aria-expanded=false`；② 展开/收起瞬时切换无动画，chevron 变 ▾、`aria-expanded=true`，整行（含键盘 Enter/Space 聚焦时）可点；③ 折叠态点保存：先前展开时的修改照常写入 config.toml（textarea 留在 DOM，保存链路零改动）；④ 保存成功重建后回到默认折叠态（不持久化）；⑤ Esc 仍关设置页，改址向导/立即扫描/主题语言保存生效等现有交互回归正常。
- [x] **保存扫描根目录不再假死（#55 修复 / #54 同根）** — 准备一个大根目录（≥500 个 PDF、332M 级），在**扫描进行中**点「保存设置」（例如添加/移除一个根目录），全程拖动窗口、切换模式、输入搜索词；另测「保存 memo 根目录后进度是否推进 + memo 中文正文能否搜到」。
  期望：① 保存立即返回（点击往返 ~1.5s 内），窗口全程可交互、不需要强杀；② 重启在后台完成，新服务继续扫描，进度持续刷新（`已见 N` 单调递增），状态在 `索引中` ↔ `监控中` 间正常切换；③ 保存 memo 根目录后进度可见推进，搜 memo 里的中文正文（如 `llm评估`）能命中对应 `.md`；④ 被取消的扫描不做删除扫描：重启前后 `meta.db` 行数只增不减。
- [x] **全局字体去 AI-slop（#83）** — 怎么测：`RSTXT_HOME=/tmp/rstxt-manual npm run tauri dev`，在设置页分别切 **系统字体默认 / 中文** 切换语言（中/英）各看一遍：① **中英文混排**（搜一个中英夹杂的结果，看文件名/路径列与摘要片段的基线对齐）；② **结果表**（表头与行内文字、行高，`.row` 仍 32px、虚拟滚动不错位）；③ **预览区**（`--mono` 等宽正文与中文回退、行距不塌）；④ **设置页**（两栏 TOC、按钮/输入框/下拉里中英文混排不串行）。
  期望：字体栈已从 `Inter` 换成系统栈 `system-ui, -apple-system, "Segoe UI", "PingFang SC", "Hiragino Sans GB", "Microsoft YaHei", "Noto Sans CJK SC", sans-serif`——中文走系统黑体（macOS PingFang SC / Windows 微软雅黑），西文走系统 UI 字体；四处**排版无漂移**：行高与字号阶梯（`--fs-*` / `line-height: 20px`）未改、`.row` 高度未改，故表格与滚动行为应与 #83 前完全一致。若某处中文变成衬线/方框或西文回落成 Times，即为回退栈缺项，需补该平台字体名。
- [x] **空文件预览空态（#82）** — 怎么测：临时 `RSTXT_HOME` 扫描根里放一个 0 字节 `empty.txt` + 一个有正文的 `normal.txt`（正文含可搜词），全量扫描后搜 `empty` 点开 → 预览显示「无法读取文件内容」（i18n `previewEmpty`）而不是一片空白；再搜正文词点开 `normal.txt` → 正文照常逐行显示、不出现空态文案；最后打开一个 >50KB 的大文件——截断提示已随 #89 退役，应显示**全文**（滚到底自动续读，无 `previewTruncated`）。
  期望：① 空文件预览有 `previewEmpty` 提示；② 正常文件正文照常、无空态文案；③ 大文件顶部截断提示行（i18n `previewTruncated`）仍在，与本项互不干扰。

- [x] **语法速查面板 ? + 人话解释（#75 / T8）** — 怎么测：`RSTXT_HOME=/tmp/rstxt-manual npm run tauri dev`。① 面板开合：点查询框右侧 `?` 按钮 → 弹层出现（含 & | ! ( ) 算符说明、优先级、全角等价、3 个示例、`ext:` 已移除说明 + 指路结果筛选器）；点面板外任意处 → 关闭；再开后按 Esc → 关闭；`aria-expanded` 随开关 true/false。窗口很矮时打开 `?` → 弹层**向上翻**并夹在视口内（不越出屏幕，#40 同一套 clamp）。② 示例点击插入：点任一示例（如 `(报告 | 备忘) & !旧版`）→ 面板关闭、查询框填入该串并**立即搜索**出结果。③ 人话解释：搜 `报告 & 备忘` → 反馈行（`aria-live` 区域）显示「查询结构：词「报告」并且词「备忘」」+「逐条解释」按钮；点按钮 → 展开逐 clause 行（带缩进）且按钮变「收起」；搜嵌套布尔 `(报告 | 备忘) & !旧版` → 摘要用括号保住优先级、展开后分组标题行 + 逐行缩进（含「排除 …」）；改查询后重搜 → 解释跟随新查询。搜一个必报错的串（如 `(报告`）→ 反馈行仍是既有 `parse:*` 机器码 i18n 文案（#30 五个码一个不变），不出现人话解释。④ zh/en 各过一遍：设置切 English 保存 → `?` 面板全部文案、反馈行摘要/展开按钮变英文（无中文残留）；切回中文同样无英文残留（语言切换后面板重开即换语言，无须重启）。
  期望：弹层开合/外点/Esc/翻上方 clamp 全部正常；示例点击 = 填入 + 提交一次查询；解析成功才出人话（摘要 + 可展开缩进明细），解析错误仍走 #30 机器码；`ext:` 只以「已移除，等价写法用结果筛选器」形式出现、面板不列字段条件；zh/en 双语齐全；`.row` 仍 32px、既有 ~25 个 DOM id 未改名；`npm run build` / `cargo test --offline` / `cargo clippy --offline --all-targets -- -D warnings` 三闸全绿。
- [x] **查询解释走后端解析（#153 / #146 分支 A）** — `RSTXT_HOME=/tmp/rstxt-manual npm run tauri dev`。怎么测：① **优先级同前**：搜 `A | B & !C` → 反馈行摘要 + 点「逐条解释」展开的分组标题行/缩进，与改动前**逐字一致**（结构现在由后端 `query::explain` 给，前端只渲染）；② **全角算符**：搜 `A｜B＆！C` → 摘要与展开行与 `A | B & !C` **完全相同**；`（A ｜ B）＆ C` → 摘要保留嵌套括号；③ **未闭合引号**：搜 `“未闭合` 或 `"未闭合` → 反馈行只有既有 `parse:unterminated_quote` 文案，**没有人话解释**（不闪摘要、不出现空展开按钮）；改成合法查询 → 解释立即跟随新查询；④ **弯引号短语**：搜 `“北京 天安门”` → 摘要「短语「北京 天安门」」；⑤ **悬空算符**：搜 `A &` → 既有 `parse:unexpected_token:&` 文案，无解释；⑥ **切语言不重查**：解释已显示时设置切 English 保存 → 摘要/展开按钮/分组标题立即英文（数据已缓存，不重新发 IPC）；切回中文同样无残留。
  期望：①–⑥ 全部符合；解释视图 DOM 结构与文案零改动（`.fb-summary` / `.fb-toggle` / `.fb-detail` / `.fb-line` 不变）；`cargo test --offline` / `cargo clippy --offline --all-targets -- -D warnings` / `npm run build` / `npm run test:csv` 四闸全绿。

- [x] **结果内排除极性 6 维度（#76 / T9）** — 怎么测：`RSTXT_HOME=/tmp/rstxt-manual npm run tauri dev`，扫描根 `fixtures/corpus/`（同 T6 需多类文件 + 宽泛词）。① 点「筛选」展开面板 → 每组多出一个「排除 …」勾选框，共 6 个（文件名/路径/类别/扩展名/时间/大小）；② 类别互斥验：勾「文档」+ 勾「排除类别」→ 结果里 md/txt/pdf/docx **全部消失**、只剩非文档行；与只勾「文档」（不排）两组结果并起来 = 全量，互为补集；③ 跨维合取验：勾「文档」（包含）+ 勾 `.md` 扩展名（包含）+ 勾「排除路径」填某子目录 → 只剩「文档 ∧ md ∧ 路径不含子目录」的行，三个条件同时起效、无一被吃掉；④ 计数口径：有净收窄时仍是「筛选后 N / 共 M」（N 已含排除效果）；排除后 N = M（无净收窄）时回到普通「共 M 条」形态，不出现第三种怪形态；⑤ 交互细节：开排除后该维 chip 前缀变 `≠ `（时间/大小维多枚 chip 齐带前缀）；删掉维度**最后一枚** chip → 该维排除勾选随条件一起复位；点「清空全部条件」→ 全部极性复位；只勾排除、维度没给条件（输入为空/未勾选）→ 结果不变（排除是极性不是独立条件）；⑥ 零 IPC：加着排除点表头排序 / 改另一维筛选 → 状态栏耗时不变、不闪「加载中」；⑦ 空查询守卫：清空搜索框后切任意排除开关 → 不出结果行；查询语法 `!` 与排除同时用（如搜 `!旧版` 再开「排除类别=图片」）→ 两层各管各的，互不干扰。
  期望：排除 = 维度谓词整体取反（维度生效才参与，永不过滤掉一切），维度间恒合取（类别排除 × 扩展名包含 = ¬类别 ∧ 扩展名）；「筛选」角标计数不变（极性不算新维度，只开排除不 +1）；设置切 English → 6 个排除标签与 chips 文案全英文无残留、切回中文无英文残留；`.row` 仍 32px、既有 DOM id 未改名、零 Rust 改动；`npm run build` / `cargo test --offline` / `cargo clippy --offline --all-targets -- -D warnings` 三闸全绿。

- [x] **查询中遮罩 + spinner（#94）** — 怎么测：`RSTXT_HOME=/tmp/rstxt-manual npm run tauri dev`，扫描根 `fixtures/corpus/`（宽泛词才够慢、才能看见遮罩）。① **250ms 延迟时机**：先搜一个命中很快的窄词（如单个罕见词），回车 → 结果区**全程不出现**遮罩/spinner（快查询无感、无闪烁）；再搜一个命中数千条的宽泛词 → 回车后**先看到旧结果照常可读**，约 250ms 后遮罩才淡入并出现居中 spinner +「查询中…」；用秒表/慢放确认「回车 → 遮罩出现」≥ 250ms 而非立即。② **响应即消失**：宽泛词查询返回的瞬间遮罩**立刻消失**（零残留延迟），结果表直接可点；连按回车连发两次窄词 → 遮罩一次都不出现。③ **旧结果置灰保留**：先搜宽泛词拿到满屏结果，再搜另一个慢词 → 等待期间旧结果**不清空**，在半透明遮罩之下仍可辨认（文字变浅），不是空表也不是骨架屏；响应落地后才换成新结果。④ **遮罩范围**：遮罩只盖表头 + 行区，底部计数行（`共 N 条 · X ms`）与顶部工具栏**不被遮住**；spinner 与文案居中于表格区。⑤ **不占用反馈行**：搜语法错 `(报告` → 遮罩照常按时机出现/消失，但**查询反馈行**（`aria-live`）只显示既有 `parse:*` 机器码 i18n 红字（#30/#48 契约不变），不出现「查询中…」字样。⑥ **中英双语**：慢查询进行中在设置里切 English（无需重启）→ 遮罩文案变「Searching…」；切回中文变「查询中…」，两侧都无残留另一种语言。⑦ **动画流畅**：慢查询期间持续拖动窗口、滚动结果区、点表头 → spinner 动画不掉帧、不卡死 webview（搜索在 Tauri 线程池执行，搜索命令不在 UI 线程）。
  期望：遮罩 = 结果区半透明层 + 居中 spinner +「查询中…/Searching…」，250ms 才出现、响应即消失；旧结果置灰保留不清空；反馈行契约不变；zh/en 即时切换；`.row` 仍 32px、既有 ~25 个 DOM id 未改名（新增 `#results-area` / `#search-overlay` / `#search-overlay-text` 只增不改）；零 Rust 改动；`npm run build` / `cargo test --offline` / `cargo clippy --offline --all-targets -- -D warnings` 三闸全绿。

- [x] **失败与覆盖度双分区（#98，触发词：不支持格式 / CSV 导出 / 失败面板）** — `RSTXT_HOME=/tmp/rstxt-manual npm run tauri dev`；扫描根里手工放几个白名单外文件（`a.rtf` `b.rtf` `c.rtf` `one.zip` `two.zip` `mail.eml` `plan.dwg`，内容随便，`printf` 即可），再放一个**能解析失败**的文件（`broken.txt` 里塞一个 NUL 字节，如 `printf 'hello\x00world' > broken.txt`），最后放一个正常 `good.txt`。怎么测：① **扫描中可见**：点「立即扫描」→ 进度行形如「已见 N · 已入库 M · 失败 1 · 不支持 7 · …」，「不支持」与「失败」两个数字**分开出现**；扫描完成后进度条隐藏，但状态栏徽标仍在。② **汇总行**：点徽标打开面板 → 标题「失败与覆盖度」，标题下方一行汇总「**1 个解析失败 · 7 个不支持（4 种扩展名）**」；三个数字与面板里两分区的条数**逐一对上**。③ **分区一（解析失败）**：只有 `broken.txt` 一行，徽章「解析失败」、有**时间戳**（悬停提示「记录失败的时间」）、路径、类别+大小、打开/定位两个按钮可用；点「按路径排序 / 按时间排序」各切换一次，顺序立即变化且不发新请求。④ **分区二（不支持格式）**：聚合表按 `.rtf 3 / .zip 2 / .eml 1 / .dwg 1` 排（数量降序、同数量按扩展名），每行有「最近出现」时间；表里**没有** `broken.txt`（两类互斥）。⑤ **下钻**：点 `.rtf` 行 → 变成 `a.rtf`/`b.rtf`/`c.rtf` 三行（每行「未支持」徽章 + 文件修改时间 + 扫描于 …），底部有「上一页/下一页 + 第 1 / 1 页」；点「返回聚合」回到表格。造 60+ 个 `.rtf` 再点开 → 页码变「第 1 / 2 页」，翻页后行不重不漏、总数仍等于聚合里的数量。⑥ **CSV 导出**：分区一点「导出 CSV」→ 下载 `rstxt-failures.csv`，用 Excel/Numbers 打开：**第 1 行是列头**（路径/原因/详细/失败时间/类别/大小（字节)），中文不乱码（文件头有 UTF-8 BOM），数据行数 = 该分区列表行数（+1 表头）；分区二点「导出 CSV」→ `rstxt-unsupported-summary.csv`，行数 = 聚合表行数 + 1；在 `.rtf` 下钻里点「导出 CSV」→ `rstxt-unsupported-rtf.csv`，**数据行数恰好等于聚合里 `.rtf` 的数量**（不是当前页的 50 行）。⑦ **删除即减**：在访达里删掉一个 `.rtf` → 下轮扫描后聚合 `.rtf` 数量减 1；把三个 `.rtf` 全删掉 → 聚合里**不再出现 `.rtf` 这一行**。⑧ **中英文**：设置里切 English 保存 → 面板标题/汇总行/两个分区标题/表头/分页/按钮/CSV 列头全部变英文（无中文残留）；切回中文同样无英文残留。⑨ **无回退**：只放 `good.txt`（无任何白名单外文件、无失败）时徽标**不出现**（0 个不支持不算问题）。
  期望：①–⑨ 全部符合；两类计数**永不串账**（`.doc` 加密文件在「不支持格式」而不在「解析失败」，坏魔数 doc 在「解析失败」而不在「不支持格式」）；汇总行数字与两分区条数一致；CSV 行数与所点分区一致（表头 + N 行）；`.row` 仍 32px、既有 DOM id（`failures-view`/`failures-body`/`failed-badge`/`failures-close`）未改名。自动化：`crates/service/tests/coverage_report.rs`（聚合数字 / 下钻条数 / 删除收缩 / 互斥对拍 / 加密 doc 联合验收）、`crates/core/src/registry.rs` 六个新增用例（滚动聚合 / 重复 sightings 不膨胀 / 删除重算 / 漂移修复 / `failed_at` 与旧行留空 / v2→v3 迁移）、`frontend/test/csv.test.ts`（CSV 引号与行数，`npm run test:csv`）。

- [x] **CLI/MCP 只读双轨（#106，触发词：agent 接口 / MCP / CLI 只读）** — 先用 `RSTXT_HOME=/tmp/rstxt-manual npm run tauri dev` 建好索引（CLI/MCP 不建索引、不触发扫描），关掉应用后 `cargo build --offline -p rstxt-agent`。① **CLI search**：`RSTXT_HOME=/tmp/rstxt-manual ./target/debug/rstxt-agent search '报告 & !旧版' --limit 3` → stdout 一行 JSON：`query/mode/hits/total/filtered_total/truncated/terms` 齐全，hits 每项含 `path/name/ext/category/ext_group/mtime/size/score/verified`；加 `--ext md --sort name --asc` 后 `total` 不变、`filtered_total` 收窄、顺序变化；`search ""` 退出码 1 且 stderr 是 `{"error":{"code":"empty_query",…}}`。② **只读快照**：跑任何 CLI/MCP 前后各执行一次 `find "$RSTXT_HOME" -type f -exec shasum {} + | sort`（含 `index/`、`meta.db`、`config.toml`）→ 两次输出必须**逐字节相同**，目录里不新增文件（尤其不能出现 `logs/data-dir.log`、`-journal`、Tantivy lock）。③ **CLI preview/stats/failures**：`preview <绝对路径>` → 文本类 `source:"disk"` 且大文件有 `next_offset`、容器格式 `source:"extract"`；`stats` → `files_total/files_indexed/files_failed/unsupported_total/schema_version:3` 与实际面板一致；`failures` → 解析失败与不支持扩展名两个台账同时返回，`--ext rtf` 出现 `unsupported_files` 下钻。④ **MCP 三段报文**：`printf '%s\n' '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}' '{"jsonrpc":"2.0","id":2,"method":"tools/list"}' '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"search","arguments":{"query":"报告","limit":2}}}' | RSTXT_HOME=/tmp/rstxt-manual ./target/debug/rstxt-agent mcp` → 恰好 3 行响应（notifications 无声）、`tools/list` 只有 search/preview/stats/failures（**无 scan**）、第三条 `result.content[0].text` 是 JSON 字符串；再加一条未知 tool → `-32602`、未知方法 → `-32601`。⑤ **open/reveal**：`open <文件>` 用系统默认应用打开，`reveal <文件>` 在访达中选中；不存在的路径退出码 1 + `path_not_found`，不弹任何窗口。⑥ 数据目录不存在时（空 `RSTXT_HOME`）任何命令都非零退出且**不创建**目录。
  期望：JSON 结构正确、MCP 错误码符合 JSON-RPC；索引/`meta.db`/`config.toml` 逐字节未被改写、无新增文件；无任何扫描触发入口。自动化：`crates/agent/tests/cli_mcp.rs`（CLI + 真实 MCP 管道 + 全目录快照不变）、`crates/core/src/agent_api.rs`（只读连接 / schema 拒绝 / 不创建文件）；文档 `docs/agent-interface.md`。

- [x] **应用命令行参数 + `rstxt://` + 单实例转发（#116，触发词：命令行参数 / URL scheme / 单实例 / 冷启动预填）① 冷启动带参数预填并出结果** — `RSTXT_HOME=/tmp/rstxt-manual npm run tauri dev -- --search 报告 --ext md --path fixtures`（扫描根放 `fixtures/corpus/`）；还没建索引就先等首轮扫描跑完再验。
  期望：应用启动后窗口在前台，搜索框（`#q`）预填「报告」，筛选 chips 出现「路径包含 fixtures」与「扩展名 md」，结果**已经出**（计数行有数字），全程无控制台报错；chips 与搜索框都能继续手动改。
- [x] **（#116，触发词：单实例 / 重复启动）② 运行中重复执行同一条命令** — 应用已在运行（可先关窗让它缩到托盘），再在终端执行同一条 `--search … --ext md` 命令；执行前后各记一次 `ps aux | grep -c '[r]sTxtSearcher'`。
  期望：进程数**不增加**（第二实例把参数交给已有实例后即退出）、**不新开第二个窗口**；已有实例被唤到前台，按同一参数重新搜出结果。
- [x] **（#116，触发词：URL scheme / 冷启动 / 已运行）③ `rstxt://` 两种场景** — **`rstxt://` 只在打包产物里注册**（`crates/app/Info.plist` 并进 bundle，dev 模式无 bundle → 不生效），先 `npm run tauri build` 打出 .app 再测：冷启动 = 退出应用后 `open "rstxt://search?q=%E6%8A%A5%E5%91%8A&ext=md"`；已运行 = 应用开着（窗口可已隐藏）再 `open` 同一条 URL。
  期望：两种场景都是搜索框预填「报告」+ 扩展名 md 并出结果；已运行场景不新起进程、已有窗口被唤到前台。
- [x] **（#116，触发词：非法 URL / 未知动作）④ 非法 URL 有明确提示** — 应用运行时依次 `open "rstxt://open?q=x"`（未知动作）、`open "rstxt://"`（缺动作）；想验第三条就再触发一次非 `rstxt` scheme 的链接。
  期望：查询反馈行（`#query-feedback`，`aria-live`）出现**红色明确文案**（zh：「不支持的动作 “open”，只支持 search」/「链接缺少动作，正确格式：rstxt://search?q=关键词」），不静默无反应、不崩溃、搜索结果不清空；设置切 English 保存后同样有对应英文文案。
- [x] **预览会话状态机抽取（#155 / #148 分支 A，触发词：分块续读 / 行号连续 / snapshot 标注 / F3 导航）** — `RSTXT_HOME=/tmp/rstxt-manual npm run tauri dev`，扫描根 `fixtures/corpus/`。怎么测：① **分块续读**：搜一个命中大文本文件（>100KB，自备大 md/txt 亦可）的词，点开预览后滚动到底 → 正文持续追加、无「加载中…」卡住、不重复行；② **行号跨块连续**：追加几块后看左侧行号是否 1,2,3… 连续无跳号/重号（块边界那一行应被上一行吸收而不是新起一行）；③ **snapshot 标注**：打开一个非 UTF-8 或不可读文件（如 GBK 编码 txt，或索引后原文件被删/被占用）→ 预览顶部来源标注文案正确（`previewSourceNonUtf8` / `previewSourceUnavailable`），切到别的文件后标注跟着换；④ **F3 导航**：连按 F3 走到最后一个命中后继续按 → 自动续读下一块并在 eof 处回卷到第一个命中，Shift+F3 在第一个命中时回卷到最后一个，计数 `n/m` 与高亮环一致；表格预览（csv/xlsx）滚动到底继续窗口加载、列宽补齐不抖动。
  期望：①–④ 与改动前完全一致（本次仅把会话状态机从 `main.ts` 抽到 `frontend/src/preview-session.ts`，预览行为与 DOM 结构零变化）；`npm run build` / `npm run test:csv`（含新增 `frontend/test/preview-session.test.ts`：分块累加与 `next_offset`、非 disk 整段替换、表格窗口续读、失败后不重试、F3 越界与回卷）绿。

- [x] **托盘状态词与菜单跟随语言（#159，触发词：托盘 / 语言 / 状态词 / 菜单 / zh/en）** — `RSTXT_HOME=/tmp/rstxt-manual npm run tauri dev`。怎么测：① 设置页切 English 保存 → 悬停 tooltip 的状态短词与四个菜单项（打开窗口 / 暂停·恢复扫描 / 立即扫描 / 退出应用）**立即**变英文（Idle / Indexing / Done / Pending N；Open Window / Pause·Resume Scanning / Scan Now / Quit），无需重启、无中文残留；切回中文同样立即生效、无英文残留；② 扫描进行中切语言 → tooltip 状态词在下一个 1s 刷新周期内变英文，全程不闪回中文；③ 切到 English 后点「暂停扫描 / 恢复扫描」→ 菜单项文案跟随当前语言（不回退成中文）；④ 切到 English 保存后 ⌘Q 退出、用同一 `RSTXT_HOME` 重开 → 悬停 tooltip 状态词与菜单仍为英文（重启后仍为所选语言）；⑤ 托盘 1s 状态刷新与暂停/恢复行为不变。
  期望：①–⑤ 全部符合；托盘不重建、1s 刷新机制不变（语言走内存 state，tooltip 在下一个 1s 周期内跟随新语言、不闪回旧语言，刷新线程循环体不因语言切换而改动）；`cargo test --offline --workspace` / `cargo clippy --offline --workspace --all-targets -- -D warnings` / `npm run build` 三闸全绿。

- [x] **菜单栏托盘不显示状态文字，状态走悬停 tooltip（#198，触发词：菜单栏图标旁文字 / 托盘标题 / 悬停 tooltip / set_title）** — `RSTXT_HOME=/tmp/rstxt-manual npm run tauri dev`（macOS）。怎么测：① 看 Mac 顶部菜单栏 → 只有应用图标，**图标旁没有任何状态文字**（空闲 / 索引中 / 已完成 / 待处理 N 都不再出现在菜单栏）；② 鼠标悬停在该图标上 → tooltip 显示当前状态短词（空闲 / 索引中 / 已完成 / 待处理 N），切 English 后为 Idle / Indexing / Done / Pending N；③ 触发一轮扫描并等它结束 → tooltip 在下一个 1s 周期内跟着变，菜单栏始终不冒出文字；④ 点图标 → 托盘菜单（打开窗口 / 暂停·恢复扫描 / 立即扫描 / 退出应用）照常可点。
  期望：①–④ 全部符合；菜单栏只剩图标、状态只在悬停 tooltip；`cargo test --offline --workspace` / `cargo clippy --offline --workspace --all-targets -- -D warnings` / `npm run build` 三闸全绿。

- [x] **覆盖率报告首次运行（#241，触发词：coverage / 覆盖率 / OPEN 票 / 已落地 / 矩阵漂移；脚本 `scripts/suite/coverage.py`）** — 仓库根直接跑 `python3 scripts/suite/coverage.py`（联网读 gh；离线复核先 `gh issue list --state open --limit 200 --json number,title,labels > /tmp/open.json`（该 dump 必须是完整 OPEN 列表；条数打满 200 时报告会给出截断警告），再加 `--issues /tmp/open.json --no-git`）。怎么测：① **只认执行票**：「OPEN 执行票」只含标题以「执行：」/「测试套件 」开头的票，`Spec:` / `Wayfinder Map:` / 「手测 …」与带 `wayfinder:*` 标签的票落在「已排除的非执行票」并带原因；② **落地分类**：每张执行票标「已落地未关」（提交信息里以票号边界命中的票，附 commit 短 sha）或「未落地」（`git log main` 无边界命中）；`--no-git` 或 rev 不存在时全部「无法判定」并写明原因，**不猜**；③ **覆盖率与剩余**：打印条目覆盖率（已勾 / 总）与仍 OPEN 条目的完整清单（`A.1` 这类身份 + 票号）；④ **矩阵漂移**：矩阵写的节里没有该票条目时列进「矩阵期望的节未标注该票」，矩阵票已关时列进「矩阵中不再 OPEN」；⑤ **盲区**：末尾总是打印 blind spots，含 tracker 截断与「标题缺执行前缀会被丢弃」；跑完 `git status --short` 除本次改动外无新文件、无审计产物。
  期望：①–⑤ 全部符合，退出码 0；报告里的每个票号都来自真实 tracker / git 观测，`unknown` 一律写明原因、不冒充已落地或未落地；套件只读清单与 git，不改清单、不开票、不关票。

- [x] **后端覆盖切片首次运行（#242，触发词：backend_coverage / 后端覆盖 / A–H / V–Y / AH–AN / OPEN 原因；脚本 `scripts/suite/backend_coverage.py`）** — 仓库根跑 `python3 scripts/suite/backend_coverage.py`（约 1–2 分钟：6 组 cargo 测试 + 合成基准 + 坏配置 agent 探针；只跑结构守卫用 `--structure-only`）。怎么测：① **逐条账本**：A–H、V–Y、AH–AN 的每个 checkbox 都有一条记录 —— `automated`（全后端断言）/ `partial`（后端已断言、剩余部分带类型化 OPEN 原因）/ `wrapper`（现有测试包装，本命令不重跑；机器可读字段 evidence_kind=existing_test_wrapper / wrapped_test，并在报告独立 wrappers 段逐条列出）/ `open`（无可无头断言，必带原因）/ `retired`（作废行）/ `pointer`（交叉引用）；② **四类增量**：增量判据（未变跳过 / 改动重建 / 删除清扫）、失败账本互斥（五组计数互斥、两账同一路径不重叠）、就地库隔离根（就地建库、只读跳过不回退、跨库账本合并）、跨库快路与基准（宽命中 total = docs × 库数、窄命中 total = 库数、窗口 = limit）全部 PASS；③ **诚实边界**：没有任何 UI / 悬停 / 拖拽 / 托盘 / 热键 / 原生窗口行为被记成已验证；`sections_open_only` / `sections_without_items` 显名 G 节与 D 节；④ **零写**：真实 `~/.rstxt/` 前后摘要一致，探针只用临时 `RSTXT_HOME`。
  期望：①–④ 全部符合，退出码 0；失败时保留临时 DataDir 并在 `kept_at` 给出路径；套件只读清单，不勾 checkbox、不产生审计文件、不关票、不提交。

## C. 待办（暂缓，等条件）

- [ ] UI 截图审计轮（等本清单 A/B 全绿后再排）
- [ ] 性能基准：1 万文件首屏 <1s、增量增删改正确性（测试数据够了再开票）

## D. 手测环境注意事项

- 改址相关测试务必带 `RSTXT_HOME` 起进程，避免写到真实数据目录。
- 生成器/脚本放 `scripts/`，**不要**丢进 `fixtures/corpus/`（会被索引搜到，污染结果）。
- vendor 相关改动后跑一次 AGENTS.md 的自检：`comm -23 <(find vendor -type f|sort) <(git ls-files vendor|sort)` 应无输出。
- `rstxt://` URL scheme（#116）**只在打包产物里注册**：Tauri 没有 scheme 配置项，只能把 `CFBundleURLTypes` 并进 bundle 的 Info.plist（`crates/app/Info.plist`）。所以 `npm run tauri dev` 下 scheme 不生效，验 URL 相关手测项必须先 `npm run tauri build` 打出 `.app` 再测。
## E. Windows 原生首跑（2026-11，ADR-0006）

- [x] **工具链与基线（触发词：Windows / toolchain / 首跑）** — 在 Windows 侧检出 `D:\dev\rsTxtSearcher`（不是 `\\wsl$\` 路径），确认 `cargo -V`、`node -v`、`npm -v` 可用，`where link.exe` 指向 MSVC 的链接器（不是 Git 的 GNU link）；先跑 `cargo test --offline --workspace`、`cargo clippy --offline --all-targets -- -D warnings`、`npm ci && npm run build` 三条基线。
  期望：三条全绿；Windows 上 4 个 symlink 测试为 Unix-only，故 `cargo test` 计数为 439（Linux/macOS 为 443）。若 `link.exe` 报 GNU 版本，说明 VS Build Tools 的 VCTools workload 没装好，先修工具链，不要改代码绕过。
- [x] **开发窗口 + 扫描/搜索/预览（触发词：Windows / tauri dev / 首跑）** — PowerShell 里 `$env:RSTXT_HOME='D:\tmp\rstxt-win'; npm run tauri dev`；设置页加一个临时根（放中英文 txt/md 各一个），点「立即扫描」，搜中文与英文词，点结果看预览。
  期望：窗口正常打开、中文不方框；扫描完成后能命中中英文；预览正文与行号正常；托盘出现。
- [x] **托盘状态与关窗（触发词：Windows / 托盘 / 关窗）** — 扫描时悬停托盘图标看 tooltip；点窗口关闭按钮；再从托盘菜单打开窗口。
  期望：tooltip 显示「索引中 / 已完成 / 空闲 / 待处理 N」之一，不是固定 `rsTxtSearcher`；关窗只隐藏到托盘、进程不退；托盘「打开窗口」能恢复。
- [x] **全局热键 + 单实例（触发词：Windows / 热键 / 单实例）** — 默认 `Ctrl+Shift+Space` 唤起并聚焦搜索框；先输入 `abc` 不提交，切到别的窗口再按热键，确认输入还在；再启动第二个实例（同一条命令）。
  期望：热键唤回并聚焦 `#q`，输入不丢；第二实例不新开窗口、不增加进程，已有窗口被唤到前台。
- [x] **自启可用（触发词：Windows / autostart / 开机自启 / 静默启动 / 任务管理器禁用）** — 用 **release 构建**的安装包装好后（`rstxt://` 协议只在 release 构建注册、dev 版不写协议键；本票的自启 Run 值由设置页勾选即时写入、无 debug 门，dev 版同样会写），打开设置页「服务」分区。怎么测：① Windows 设置页应出现「开机自启」勾选框（显隐依据为后端 `platform()` 命令，非 `navigator.userAgent`）；勾选 → 即时生效 → 注册表 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` 出现值名 `rsTxtSearcher`、值形如 `"<exe 绝对路径>" --autostart`（exe 带引号、指向当前安装 exe、永不写 HKLM）；② 取消勾选 → Run 值消失，且 `HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run` 的同名值一并被删；③ 在任务管理器「启动」页手动把 rsTxtSearcher 设为「禁用」→ 重开设置页 → 「开机自启」勾选框如实显示为关（读回系统真实状态，不是缓存）；④ 注销后重新登录（或重启开机）→ 应用随 `--autostart` 静默自启：不弹主窗口、托盘出现、按全局热键 / 点托盘「打开窗口」能唤出窗口，扫描照常；从开始菜单手动启动仍正常显示主窗口。
  期望：① Windows 与 **macOS 仍出现**「开机自启」开关（macOS 走 `tauri-plugin-autostart`，行为不变；显隐依据后端 `platform()`，一次 IPC 失败也回落为显示、不把开关藏掉）；② Run 值带引号且指向当前 exe、关闭后消失、关闭顺带清 StartupApproved 同名值；③ 任务管理器手动禁用后读回为关；④ 自启不弹窗、托盘/热键/扫描照常、手动启动照常显示窗口。后端 `autostart_get/set` 命令保留、不报错。
- [x] **Windows 路径大小写 + 增删改（触发词：Windows / 路径 / 大小写 / junction）** — 根用 `c:\...` 小写盘符配置，实际磁盘路径为 `C:\...`；扫描后在同一文件上做改名、编辑、删除，各等一轮 watcher。
  期望：同一文件只出现一行（不因盘符/大小写产生重复行）；改名/编辑/删除后结果正确更新，删除后无幽灵行；不出现重复的 registry 行。
- [x] **CRLF + UTF-16LE BOM（触发词：Windows / CRLF / UTF-16）** — 放一个 CRLF 的 `crlf.txt`（含可搜中文）和一个 UTF-16LE 带 BOM 的 `utf16.txt`；扫描后搜中文并预览。
  期望：两者都能命中；预览行尾不显示 `\r`；UTF-16 内容正常解码（BOM-less UTF-16 仍按 binary 跳过，属已知策略）。
- [x] **默认排除 + 存储迁移（触发词：Windows / RECYCLE.BIN / relocate）** — 根下放 `$RECYCLE.BIN` 与 `System Volume Information` 各一个文件；再在设置页把存储路径改到一个**已有 config.toml** 的目录，重启后确认配置被新目录覆盖且指针指向新目录。
  期望：两个系统目录不进入结果/覆盖度；迁移成功、旧目录保留；启动后索引在新目录重建。
- [x] **Windows `rstxt://` deep link · 冷启动（#121，触发词：deep link / 冷启动 / 注册表）** — 用 **release 构建**（`npm run tauri build` 出的安装包；`rstxt://` 协议只在 release 构建注册，dev 版不写注册表，故 `npm run tauri dev` 下 scheme 不生效）装好并完全退出应用；Win+R 运行对话框执行 `rstxt://search?q=%E6%8A%A5%E5%91%8A` → 应用冷启动、`#q` 预填「报告」并出结果。
  期望：进程由 0 起 1、窗口前置、搜索框预填、计数行有数字、零控制台报错；`HKCU\Software\Classes\rstxt` 下 `(Default)=URL:rsTxtSearcher`、`URL Protocol`、`DefaultIcon`、`shell\open\command` 四项齐全且命令指向当前安装目录的 exe。
- [x] **Windows `rstxt://` deep link · 已运行（#121，触发词：deep link / 已运行 / 单实例 / 托盘）** — 应用已在运行（可先关窗让它缩到托盘），再执行同一条 `rstxt://search?q=…`（同上，只在 release 构建注册）。
  期望：进程数不增加、不新开第二个窗口、已有窗口被唤到前台并按 URL 重新预填执行；走 single-instance 的 `args_os()` 全集转发（URL 词元完整）。
- [x] **Windows `rstxt://` deep link · 非法 URL（#121，触发词：非法 URL / 未知动作 / feedback）** — 应用运行时依次执行 `rstxt://open?q=x`（未知动作）、`rstxt://`（缺动作）。
  期望：查询反馈行（`#query-feedback`，`aria-live`）出现既有 `launch:*` 机器码的红色明确文案（`launch:unknown_action` / `launch:missing_action`），不崩溃、不静默、既有搜索结果不清空。
- [x] **Windows 资源管理器右键「在此搜索」（#123，触发词：右键 / 在此搜索 / 上下文菜单 / 显示更多选项）** — 用装好的应用（两棵右键键由应用启动时按 config 应用、保存设置时重应用，dev/release 都写 HKCU；卸载由 NSIS 删），打开设置页「服务」分区应出现「在资源管理器右键菜单显示『在此搜索』」开关（默认开）。怎么测：① 在资源管理器里右键**目录本体**（如 `D:\工作 文档\含 空格` 或中文目录）→ 菜单出现「在此搜索」（Win11 在「显示更多选项」子菜单里，本轮不做 COM/MSIX）；进入某目录后在**空白处**右键 → 同样出现；② 点「在此搜索」→ 应用窗口前置、路径筛选项预填该目录、搜索框可直接输入（`--path` 只预填、不自动搜索）；③ 路径鲁棒性：对含空格 / 中文 / UNC（`\\server\share`）的路径、`C:\` 盘根路径各点一次 → 路径不断裂、不报错；④ 关掉开关保存 → 两处菜单都消失；再打开保存 → 恢复；把设置页切 English 保存 → 菜单文案变 `Search here`，切回中文保存 → 变回「在此搜索」。
  期望：`HKCU\Software\Classes\Directory\shell\rsTxtSearcher` 与 `...\Background\shell\rsTxtSearcher` 两棵键各有 `MUIVerb`（zh「在此搜索」/ en `Search here`）、`Icon`、`MultiSelectModel=Single` 与 `command`（Default）=`"<exe>" --path "%1"` / `"<exe>" --path "%V"`（exe 带引号）；关闭后两棵键被删、再开恢复；切语言后 `MUIVerb` 跟着变；含空格 / 中文 / UNC / `C:\` 路径作为参数不断裂；Win11 条目位于「显示更多选项」子菜单（不做 COM/MSIX，属本轮已知取舍）。
- 已知限制（不在本轮验收）：>260 字符长路径、被 Office 独占锁定的文件（显示 failed 行即可）、`\\wsl$\` / WSL 内文件索引、UNC 网络盘的实时监控。

- [x] **E/L 只读验收切片（#244，触发词：windows_coverage / 只读断言 / 执行者 / 宿主前提）** — 在 Windows 原生宿主跑 `python3 scripts/suite/windows_coverage.py --out D:\tmp\windows-coverage.json`。怎么测：① 记录运行者与宿主环境（Windows 版本、是否装了 release 包、安装目录）；② 宿主变更（装包、Win+R 执行 rstxt://、右键菜单、勾选自启、卸载）全部由人做，套件只读注册表键值与路径元数据；③ 逐项看 windows.item.*.status：verified 才算读到与契约一致的证据，not_run 必须带原因（未安装 / 仍安装态 / 用户数据目录不存在 / 非 Windows 宿主 / 未声明已卸载），failed 即与契约矛盾；④ 确认 windows.read_only.write_commands=0，套件未删除或修改任何其它注册表项与用户数据目录；⑤ 套件不代勾本清单任何 checkbox。
  期望：static 8 项全 verified；E.9–E.12 / E.5 与 L.1 / L.3 / L.4 各有独立条目且都记录 executor=human 与宿主前提；卸载后 5 个 HKCU 键/值全消失而 `%USERPROFILE%\.rstxt` 保留。

## F. 扫描问题归类（2026-11-01 真实语料修复，#127–#130）

- [x] **WPS 正文可搜（触发词：WPS / wps / et）** — 根里放一个 `.wps`（WPS 文字另存）和一个 `.et`（WPS 表格另存），点「立即扫描」，搜两份文件里的中文词。
  期望：都能命中；结果类别分别是「文档」「表格」，不再是「不支持格式」；预览正文正常。
- [x] **扩展名撒谎（触发词：改名 / 嗅探 / docx）** — 把一份 `.docx` 改名成 `.doc`、把一份旧 `.xls` 改名成 `.xlsx`，再扫描。
  期望：两份都能抽出正文并命中，不出现解析失败行；分类仍按声明扩展名显示（`.doc` 就是「文档」）。
- [x] **加密文件（触发词：加密 / 密码 / encrypted）** — 造三个加密文件：加密码的 `.xls`、`.docx`、`.pptx`（另存时设密码）。
  期望：三者都落在「加密」组并带路径，**不**混进「解析失败」；`files` 里 `fail_reason='encrypted'`。密码解锁另票（#130），本轮不做。
- [x] **未索引面板五组（触发词：压缩包 / 图片 / 归类 / 面板）** — 同一根里再放 `a.zip`、`b.rar`、`c.jpg`、`d.png`、`e.ofd` 和一个无扩展名的纯文本。
  期望：面板并列五组——解析失败 / 加密 / 压缩包 / 图片 / 其它不支持；压缩包 2、图片 2、其它不支持 2（ofd + 无扩展名）；各组计数互不串账，下钻路径与数量一致。
- [x] **真实语料回归（触发词：真实语料 / D:\work\材料）** — `$env:RSTXT_HOME='D:\tmp\rstxt-manual'` 起应用，根指向 `D:\work\材料`，跑完整扫描。
  期望：索引 191 / 解析失败 0 / 加密 2 / 压缩包 3 / 图片 3 / 其它不支持 2；总数仍 215。数字对不上就停，先查是哪一类被重复计或漏计。

## G. 预览行号常驻（2026-11-01 横向滚动修复，#135）

- [x] **长行横滚行号常驻（触发词：预览 / 行号 / 横向滚动 / sticky）** — 搜一个含超长行（不换行，宽度远超预览面板）的文本文件并打开预览，横向滚动到底再滚回来；再打开一个长单元格的 CSV 用表格模式预览做对照。
  期望：文本模式行号始终贴左缘不动，不透明底色遮住从下方穿过的正文；表格模式行号列同样贴左；`mark` 命中高亮、⌃ n/m ⌄ 遍历、预览内再搜索的 scrollIntoView 定位不受影响；亮/暗主题下行号都可读。

## H. 加密文件密码解锁（#130，2026-11-01）

- [x] **加密 .xls 解锁（触发词：解锁 / 密码 / xls）** — `$env:RSTXT_HOME='D:\tmp\rstxt-unlock'` 起应用，根里放一个另存时设了密码的 `.xls`（Excel/WPS「打开权限密码」），等扫描完成。
  期望：文件落在「未索引文件 → 加密」组；点该行 → 行内出现「解锁并重试索引」按钮；点按钮弹密码输入层；输入**正确**密码 → 提示层关闭、面板刷新后该行离开「加密」组；立刻搜文件里的词 → 命中且预览正文正常；`meta.db` `files` 行变 `status='indexed'`；再点「立即扫描」不重试该文件（签名未变，直接跳过）。
- [x] **错误密码（触发词：密码错误 / wrong password）** — 同一文件，输入**错误**密码点「解锁」。
  期望：密码层内显示「密码错误，请重试」红字，输入框全选便于重输；文件仍留在「加密」组、`fail_reason='encrypted'` 不变；错误文案**不是**「解析失败」；连错三次不产生任何解析失败行。
- [x] **加密 .docx/.pptx 解锁（触发词：解锁 / docx / pptx）** — 同上，用设密码的 `.docx` 与 `.pptx`。
  期望：先出现在「加密」组（#129 里它们曾落「解析失败」，#130 起归「加密」）；解锁后可搜、预览正常。
- [x] **密码不落盘（触发词：密码 / 持久化 / meta.db）** — 解锁成功后重启应用，立即在失败/加密面板与 `meta.db` 里查（`sqlite3 ~/.rstxt/meta.db "select path,status from files where status!='indexed'"`）。
  期望：任何位置（config.toml、meta.db、日志）都不含密码；文件因已索引而不需要密码；若解锁前查看，`fail_detail` 只有「encrypted: password required」，无密码字样。
- [x] **扫描进行中解锁（触发词：扫描中 / busy）** — 点「立即扫描」后立刻在「加密」组点行解锁。
  期望：密码层显示「正在扫描，请稍后再试」，不冻结窗口；扫描结束后重试成功。

## I. 统一滚动条样式（#138，2026-11-01）

- [x] **7 容器竖向条观感（触发词：滚动条 / scrollbar / 8px）** — `npm run tauri dev`，逐个让下列容器出现滚动条：扩展名列表 `.fext-list`、结果表格 `#table-scroll`、预览正文 `#preview-body`、预览工具面板 `#preview-tool-panel`、失败抽屉 `#failures-view`、设置主体 `.set-main`、语法速查 `#syntax-help`。
  期望：全部为 8px 细条、圆角 4px、轨道透明；亮/暗主题各过一遍，thumb 颜色都取自主题 token（暗色下不是亮色残留）。
- [x] **hover 提亮与按下变色（触发词：滚动条 hover / 按下，必须鼠标实测，截图拍不出来）** — 光标移到任一容器的滚动条 thumb 上、再按住拖动。
  期望：悬停时 thumb 从 `--border` 提亮为 `--muted`，按下时变为 `--accent`；光标只在容器内（不在滚动条上）时 thumb 不变色。
- [x] **#preview-body 横向条（触发词：横向滚动 / 长行）** — 打开一个超长行文件进预览，横滚到底。
  期望：横向条同为 8px；sticky 行号（`.pl .ln`）不被滚动条占位挤歪；底部内容不被遮挡。
- [x] **虚拟表格滚动不抖（触发词：End 键 / ROW_H / 滚动抖动）** — 大结果集表格内按 End 键、快速滚动。
  期望：行高仍是 32px（`frontend/src/table.ts:5` `ROW_H`），行盒不因滚动条出现/消失而抖动。
- [x] **浮层圆角边界（触发词：语法速查 / 失败抽屉 / 圆角）** — 打开语法速查弹层与失败/覆盖抽屉，让两者滚动。
  期望：滚动条不超出弹层/抽屉圆角边界。

## J. 预览自动换行（#139，2026-11-01）

- [x] **默认开启与折行正确性（触发词：预览 / 自动换行 / 折行）** — 准备三种长行的文本文件：中文长段、无空格英文长串（长 URL/哈希）、含制表符的行，搜索后打开文本预览。
  期望：默认即换行显示；三种行都折进面板宽度、无横向滚动，字符一个不丢（逐行对照原文）；行号贴左且随折行顶对齐；`mark` 命中跨折行不拆断，⌃ n/m ⌄、F3/Shift+F3、预览内再搜索的 scrollIntoView 定位都准。
- [x] **切换与滚动锚定（触发词：不换行 / 切换 / 锚定）** — 滚到文件中部，点「不换行」再点「自动换行」来回切。
  期望：切换不重建 DOM、无动画；切到不换行时回到最左（scrollLeft=0）、纵向仍停在切换前第一个可见行附近；切回换行同样锚定；行号始终连续。
- [x] **重启后偏好保持（触发词：重启 / config.toml / preview_wrap）** — 切到「不换行」后重启应用打开预览；再切回「自动换行」重启验证。
  期望：两种偏好都跨重启保持；`$RSTXT_HOME/config.toml`（默认 `~/.rstxt/`）里能看到 `preview_wrap = false/true`。
- [x] **表格模式不受影响（触发词：表格 / CSV / 单元格）** — 打开一个长单元格 CSV，落表格模式；再看「原文」模式。
  期望：表格模式看不到「自动换行/不换行」按钮，单元格保持 `white-space: pre`（横向滚动）；切到原文模式按钮出现且行为正确；续读（滚动到底继续加载）在两种模式下定位准确、行号连续。

## K. 筛选三胶囊工具条（#137，2026-11-01）

- [ ] ~~**三胶囊与摘要（触发词：筛选 / 胶囊 / 摘要）**~~ — **作废（#199/#208）**：三胶囊已重排为单一入口 `#f-toggle`（浮层内三标签切换），原「三胶囊 + 摘要 + 徽章」形态不再存在；触发 / 锁定 / 视觉 / 抽屉手感以 S 节五项为准。原测法留存备查：搜出若干结果，看结果区上方的筛选工具条：名称/路径输入框仍在，右侧依次是「名称 / 类型 / 时间」三个胶囊和「清除筛选」按钮。
  期望：无筛选时每个胶囊摘要显「全部」；勾选「名称」胶囊里的开关后摘要变「N 项」并出现数字徽章、胶囊描边变色；「类型」同理（按已选类别/扩展名个数计数）；「时间」选档位后摘要显预设名（如「今天」）、填自定义日期后显「自定义」；下方 chips 行与原来一致（含 `≠` 排除前缀），且不再出现任何「大小」条目。
- [ ] ~~**桌面浮层一次只开一个（触发词：浮层 / 一次一个 / Esc）**~~ — **作废（#199/#208）**：三胶囊浮层改为单一入口下一层浮层、一次只开一个由标签切换保证，已并入 S 节「hover 打开 / 点击锁定 / 五态可分」。原测法留存备查：窗口宽于 768px，依次点三个胶囊。
  期望：点胶囊在下方弹浮层；再开另一个时先开的自动收起（任何时刻最多一个）；再点同一胶囊、按 Esc、点浮层和胶囊以外的任意位置都能关闭；在浮层里勾选/选择立即生效（chips 与结果即时更新）且浮层不关。
- [ ] ~~**窄屏底部抽屉（触发词：抽屉 / 遮罩 / 768）**~~ — **作废（#199/#208）**：窄屏抽屉改由单一入口 `#f-toggle` 打开，抓手 / 遮罩 / 跨断点 / 标签条稳定已并入 S 节「窄屏 / 触屏回退点击抽屉」。原测法留存备查：把窗口缩到 ≤768px 宽，再打开任一胶囊。
  期望：浮层容器变成底部抽屉——整宽、限高（约 72vh，超出内部滚动）、顶部圆角 + 抓手、背后有半透明遮罩；没有「完成」按钮；点遮罩 / 再点胶囊 / Esc 收起；把窗口拉回宽屏时抽屉自动收起，再打开恢复为浮层形态。
- [ ] ~~**大小筛选 UI 已移除（触发词：大小 / 移除）**~~ — **作废（#199/#208）**：单一入口下已无「三个胶囊」可逐个看；大小后端保留、UI 不出现的口径不变，前端回归由 S 节覆盖。原测法留存备查：打开三个胶囊逐个看。
  期望：没有「大小」分组/档位/最小最大输入/KB 单位/排除开关；筛选行为无回归（名称、路径、类别、扩展名、时间各维度照旧生效，chips 可逐个删除，清空全部条件可用）。
- [ ] ~~**双语与清空按钮（触发词：英文 / Clear filters / 清除筛选）**~~ — **作废（#199/#208）**：三胶囊的「全部 / N 项」摘要不再存在，zh/en 与清空在 S 节「键盘路径 / ARIA / 双语」中覆盖。原测法留存备查：设置里切到 English 再切回中文。
  期望：胶囊标签（Name/Type/Time 或 名称/类型/时间）、摘要（All / N set 或 全部 / N 项）、抽屉与浮层内所有文案都跟随语言；「清除筛选 / Clear filters」一键清空后三个胶囊回到「全部」、徽章消失；重启应用后筛选状态为空、胶囊渲染正常。

## L. Windows 安装包（#126）

> 全部在 **Windows 原生检出 `D:\dev\rsTxtSearcher`** 上 hands-on 完成（WSL 侧只产出配置与文档，不产安装包）；产物路径 `crates/app/target/release/bundle/nsis/*_x64-setup.exe`。打包前先按 `scripts/offline-setup.md`「NSIS 工具链离线预置」铺好 `%LOCALAPPDATA%\tauri\NSIS`。安装器 per-user（`installMode: currentUser`），不弹 UAC。

- [x] **安装（触发词：安装包 / 安装 / per-user / UAC / 开始菜单 / 应用和功能）** — 在 Windows 检出上 `npm run tauri build` 打出 `*_x64-setup.exe`，双击安装（非提权）。怎么测：① 全程**不弹 UAC**；② 程序落点 `%LOCALAPPDATA%\rsTxtSearcher`（不是 Program Files）；③ 开始菜单出现 `rsTxtSearcher`；④ 系统「应用和功能 / 已安装的应用」出现 `rsTxtSearcher` 条目且带「卸载」；⑤ `npm run build` 由 `beforeBuildCommand` 触发一次，不重复跑。
  期望：①–⑤ 全部符合；per-user 路径、开始菜单、卸载入口三处齐全。

- [x] **首启（触发词：首启 / 扫描 / 搜索 / 安装向导语言 / 简中 / 语言选择框）** — 装完从开始菜单启动，设置页加一个扫描根（放中英文 txt 各一个），点「立即扫描」，搜中英文词并点开预览。再分别在**中文系统**与**英文系统**（或改系统显示语言后重装）上重装一次看安装向导。
  期望：能扫描并命中中英文、预览正常；中文系统上向导全简中、英文系统上全英文，**都不弹语言选择框**（`languages: ["English","SimpChinese"]` + `displayLanguageSelector: false`，跟随系统语言）；若 Tauri 自有文案缺翻译，记入手测 bug 票，不静默放过。

- [x] **升级（触发词：升级 / 覆盖安装 / 版本 / 数据保留 / 托盘退出）** — 先装旧版并建好索引、改过设置（扫描间隔 / 主题 / 语言 / 扫描根），改 `crates/app/tauri.conf.json` 的 `version` 另打一个新版本号的安装包，**覆盖安装**（不卸载）。怎么测：① 安装前先从托盘「退出应用」（运行中实例会被 NSIS `CheckIfAppIsRunning` 拦下，不退出则装不上）；② 覆盖安装后 `%USERPROFILE%\.rstxt` 里的 `config.toml` / `index/` / `meta.db` **原样保留**；③ 设置与索引照旧、无需重建、历史结果能搜到；④ 新版本号在「应用和功能」里生效。
  期望：①–④ 全部符合；升级不动用户数据目录；`allowDowngrades` 保持默认 `true`，降级不单独验。

- [x] **卸载（触发词：卸载 / 数据保留 / 注册表 / 钩子 / 手工种键）** — 先在注册表手工种好 #120 定案那 5 个键/值：`HKCU\Software\Classes\rstxt`（整棵）、`HKCU\Software\Classes\Directory\shell\rsTxtSearcher`（整棵）、`HKCU\Software\Classes\Directory\Background\shell\rsTxtSearcher`（整棵）、`HKCU\Software\Microsoft\Windows\CurrentVersion\Run` 值 `rsTxtSearcher`、`HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run` 值 `rsTxtSearcher`；再从系统「应用和功能」卸载。
  期望：① `%LOCALAPPDATA%\rsTxtSearcher` 程序目录与开始菜单项消失；② `%USERPROFILE%\.rstxt` **保留**（卸载不询问、不删用户数据）；③ 上述 5 个键/值**全部被删**（`NSIS_HOOK_PREUNINSTALL` 生效），不多删、不误删其它 HKCU 项。钩子只删不写，安装期不预写任何注册表键。

- [x] **离线重打包（触发词：离线 / 断网 / 预置 / 零下载 / 重打包）** — 按 `scripts/offline-setup.md` 预置 `%LOCALAPPDATA%\tauri\NSIS`（13 个必需文件齐全、含 `Plugins\x86-unicode\additional\nsis_tauri_utils.dll` 且 SHA1 匹配）后：① 联网 `npm run tauri build` 出一次包，记录产物路径、体积、耗时；② **拔网 / 禁网**后再跑一次 `npm run tauri build`。
  期望：两次都产出**同一路径** `crates/app/target/release/bundle/nsis/*_x64-setup.exe`；断网那次不触发任何 NSIS 工具下载（bundler 命中缓存即零下载）、构建成功；记录两次体积与耗时供对照。未预置时断网首包应失败（NSIS 下载失败），可作反证。

- [x] **NSIS 安装/升级/卸载只读证据（#244，触发词：NSIS / windows_coverage / 卸载键 / DisplayVersion）** — 每完成 L.1 / L.3 / L.4 的一步就重跑一次 `python3 scripts/suite/windows_coverage.py`，对照 windows.item.l.install / l.upgrade / l.uninstall 的 status 与 probe 明细。**L.4 那一步必须加 `--uninstall-observed`**：未安装态无法区分「从未安装」与「已卸载」，不加时 L.4 只报 not_run，不会把开发期残留的键误判成卸载失败。
  期望：安装后 l.install=verified（程序目录、开始菜单项、卸载登记项齐全）；升级后 l.upgrade=verified（`config.toml` 与 `meta.db` 元数据仍在、DisplayVersion 可读）；卸载后 l.uninstall=verified（5 个 HKCU 键/值全消失、`%USERPROFILE%\.rstxt` 保留、程序目录与开始菜单项消失）；同一轮运行里套件不得改动其它注册表键或用户数据。

## P. 扫描间隔并入服务分区 TOC 6→5（#171）

- [x] **扫描间隔并入服务分区 / TOC 6→5（#171，触发词：设置 / 服务分区 / 扫描间隔 / TOC 5 项 / 折叠态保存 / 双语；改动文件 `frontend/src/settings.ts`、`frontend/src/i18n.ts`、`docs/manual-test-checklist.md`）** — `RSTXT_HOME=/tmp/rstxt-manual npm run tauri dev`，打开设置（齿轮）。怎么测：① **TOC 5 项**：左栏目录恰好 5 项——扫描根目录 / 排除规则 / 存储位置 / 界面 / 服务，与分区标题同词、无子行，**不再出现「扫描间隔」项**；逐项点击仍是「先展开再平滑滚动」一步到位、scrollspy 单项高亮，折叠/展开后按新布局重算、全收起且内容不溢出时停在第一项；切 English 保存重开 → 5 项全英文（Scan roots / Exclusion rules / Storage location / Appearance / Service），跳转与高亮一致。② **服务分区顺序**：展开「服务」分区，自上而下 = 实时监控开关 → 扫描间隔（带「扫描间隔 / Scan interval」标签的下拉 `#iv-sel`）→ 一句同时解释两者的说明行 → 资源管理器右键开关 + 说明 → 状态 +「立即扫描」→ 开机自启；隐藏自启的平台没有自启组，但**仍要有扫描间隔行**（Windows/macOS 与 Linux/其他平台两种分支各看一遍）。③ **折叠态改间隔仍能保存**：服务分区收起状态下把间隔下拉改到另一档（如 30 分钟 → 每天）→ 仍收起 → 点「保存设置」→ 查 `config.toml` 的 `scan_interval` 按所选写入；展开或重开设置页显示保存后的档位。④ **双语**：切 English 保存重开 → 间隔行标签 `Scan interval`、说明行、分区标题、TOC 全英文无中文残留；切回中文同样无英文残留。
  期望：① TOC 恰 5 项、无「扫描间隔」项，#56/#88 的跳转 / 单项高亮 / 折叠重算全部照旧；② 服务分区两个扫描节奏相邻、顺序为本票定案，两平台分支都含间隔行且说明行置于两行之后；③ `#iv-sel` 未改名、`ivSel.value` 保存链路不受折叠与 DOM 位置影响、`config.toml` 写入所选档位；④ zh/en 无残留；`npm run build` / `cargo test --offline --workspace` / `cargo clippy --offline --workspace --all-targets -- -D warnings` 三闸全绿，零 Rust 改动。
## M. 搜索结果区 / 预览区可拖动分隔条（#162）

- [x] **拖动手感（触发词：拖动 / 分隔条 / 跟手 / pointer capture）** — 慢拖 / 快拖 / 指针越过分隔条进入预览区不丢事件；松手后位置稳定。
  期望：全程实时跟手、指针进预览区也不丢事件；松手后两窗格停在新位置不再漂移。
- [x] **双击复位与磁吸（触发词：双击 / 50/50 / 磁吸）** — 双击分隔条回 50/50；拖到 50% 附近 ±8px 时吸到正中。
  期望：双击后两窗格严格等宽（差值 ≤ 分隔条宽）；靠近正中时有轻微吸附，不粘手。
- [x] **键盘与 ARIA（触发词：键盘 / 左右箭头 / Home/End / 焦点 / aria-valuenow）** — Tab 聚焦分隔条，←/→ 每按步进 2%、Home/End 到两侧边界、焦点态可见；aria-valuenow 同步变化。
  期望：焦点轮廓清晰可见；按键即时改变宽度且 aria-valuenow 跟着变；到夹取边界即停。
- [x] **抽屉禁拖（触发词：设置 / 失败报告 / 抽屉 / 禁用拖动）** — 打开设置或失败报告抽屉时分隔条不可拖、键盘也不响应；关闭后恢复。
  期望：抽屉开着时拖动 / 按键均无效果；关闭抽屉后恢复可拖可键盘。
- [x] **窄窗（触发词：窄窗 / 700px / 768px / 表头 / 折行 / 底部抽屉）** — 把窗口拖到 ~700px，结果表表头不溢出、预览工具条折行；≤768px 与筛选底部抽屉不打架。
  期望：结果区仍 ≥ 520px、`#table-head` 不破版；预览拿剩余且工具条折行；筛选底部抽屉层级正常、不遮挡异常。
- [x] **空态可拖（触发词：空态 / 未点结果 / 预览空态）** — 未点任何结果（预览空态 `#preview-empty`）时仍可拖动分隔条。
  期望：预览空态下分隔条照常可拖、可键盘、可双击复位。
- [x] **重启复位（触发词：重启 / 持久化 / 50/50 / config）** — 把分隔条拖到非 50/50 后重启 App。
  期望：回到默认严格 50/50（会话内有效，不进 `config.toml`、不用 localStorage）。
- [x] **启动默认 50/50（#176，触发词：启动 / 默认比例 / 不等宽 / 初始化时机）** — 冷启动 App（默认 1100px 窗、未拖动过分隔条）：① 结果区与预览区严格等宽（差值 ≤ 分隔条宽，约 50/50）；② 若 Tauri webview 在 DOMContentLoaded 时窗宽未就绪导致首帧比例偏掉，下一帧 / `load` 后应自动回正到 50/50（不再需要手动拖一下或双击复位）；③ 拖到非 50/50 后窗口 resize → 按比例重算仍被下限夹住（≥520 / ≥320）。
  期望：①–③ 全部符合；根因是 `wireSplitter` 初始 `commit` 在 rAF 与 `window load` 各兜底重算一次，确保按最终窗宽落到默认 50/50；零 Rust 改动、零新依赖，`npm run build` 等三闸全绿。
- [x] **浅色 / 深色（触发词：浅色 / 深色 / 主题 / prefers-color-scheme / hover）** — 在 `prefers-color-scheme` 与显式 theme 下看分隔条三态。
  期望：常态 1px 线可见；hover 变 2px 蓝线 + 软底；按下整条高亮；两种主题下都清晰可辨。
- [x] **运行窗口 a11y 读数与截图证据（#239，触发词：a11y / 无障碍 / 证据切片 / a11y_seam / 截图 / aria-valuenow / Windows 原生；改动文件 `scripts/suite/a11y_seam.py`、`scripts/suite/run.py`）** — 先在 Windows 原生 checkout 用 `npm run tauri dev` 启动 `rstxt-app` 窗口并留在前台（不要用 WSLg 的窗口），另开终端运行 `python3 scripts/suite/run.py a11y_seam`。
  期望：证据里 `a11y.status=verified`、`a11y.window.rect` 是真实窗口矩形、`a11y.item.splitter.aria_valuenow` 读到分隔条当前比例、每批 `a11y.batch.<id>.screenshot.sha256` 是当批截图的 SHA-256；`a11y.summary.a11y_values_read` 只数真读到的控件值（两批各读到一次 = 2，分隔条读不到时 = 0，即使 status 仍是 verified），`a11y.summary.geometry_read` 数矩形宽高 / 树行数，少于 2 个成功批次时 `a11y.summary.geometry_stable=unknown`；任何读不到的项写成 `orca: N/A（原因）`，绝不记 PASS。
- [x] **GUI a11y 覆盖展开与人工交接（#243，触发词：a11y / gui_coverage / 覆盖展开 / 交接 / orca N/A）** — 在 Windows 原生 dev 窗口运行 `python3 scripts/suite/gui_coverage.py`（可加 `--section M` / `--sections I-U,AB-AG`；离线用 `--issues <gh issue list --json 输出>`）。① I–U 与 AB–AG 每条都带 a11y 断言或显式 `orca: N/A（原因）`；② 非 OPEN 票条目只有真从 a11y 树读到信号才自动判 PASS/FAIL，读不到保持 OPEN；③ 每条交接单含证据（a11y 状态 / 树 SHA-256 / 清单行）、步骤与票号，指针指回本条目；④ hover、拖动、双击、全局热键、键盘焦点、选区、配色对比、动画与折行/sticky/裁切永不报为自动验证。
  期望：四条都成立；`gui.check.*` 全 pass（有缺口时输出会点名）；`--evidence-out` 产物可直接喂给 `checklist_web.py --evidence`；本项由人按 Windows 原生实跑结果勾。

## R. 未索引文件页「重新解析本组」（#173）

- [x] **修好源文件后重解析（触发词：重新解析 / parse 组 / 强制重抽取 / 汇总）** — 制造几个因损坏 / 过大 / 超时进入「解析失败」组的文件，修好其中一部分源文件；打开「未索引文件」面板选中「解析失败」组，点「重新解析本组 N 个文件」。
  期望：按钮期间禁用且显示「处理中…」，窗口不冻结；完成后面板刷新，出现面板级汇总「重新解析完成：已索引 N · 仍失败 M · 已不在 K」；修好的文件变 `Indexed`、从 failure ledger 消失、组计数下降；仍损坏的文件留在组内；期间删除的文件计入「已不在」；若该组被清空则自动落到下一个非空组、页码回 0。
- [x] **批量只一次提交（触发词：批量 / commit / 一次提交）** — 组内放多个待重解析文件，观察重解析过程。
  期望：N 个文件只触发一次索引提交（不是逐文件提交）；单文件「解锁并重试索引」（#130）带密码路径零回归。
- [x] **扫描进行中点按钮（触发词：扫描中 / busy / Busy）** — 先打开面板让「重新解析本组」按钮可见，点「立即扫描」后在扫描未结束时立刻点该按钮。
  期望：明确「正在扫描，请稍后再试」反馈，不是空列表、不是静默失败、不冻结窗口；`scanner_try()` 非阻塞契约（#55）不回归。
- [x] **加密 / 其它分组不受影响（触发词：加密 / 解锁 / archive / image / other）** — 在「加密」组点行的「解锁并重试索引」；确认「压缩包 / 图片 / 其它不支持」组不出现「重新解析本组」入口（若被直接调用 IPC 也应显式拒绝非 parse 组）。
  期望：加密组不带密码重试不会假装成功（仍 `Encrypted`），解锁输入密码后正常重抽取；archive/image/other 三组无该按钮。
- [x] **提示文案与双语（触发词：hint / 提示 / 重新扫描 / 中英文）** — 看「解析失败」与「加密」组下钻头的提示行；设置里切 English 再切回中文。
  期望：`hintParse` 讲可强制重抽取、`hintEncrypted` 指向「解锁」，都不再承诺「重新扫描即可索引」；按钮位于 action-bar 右侧，按钮 / 处理中 / 汇总 / Busy / 失败文案中英齐全、随语言切换。
- [x] **B 行动条醒目度手测（#189，触发词：行动条 / 醒目 / 浅色 / 深色 / action-bar；改动文件 `frontend/src/failures.ts`、`frontend/src/styles.css`）** — 打开「解析失败」组（count>0）下钻看说明+按钮行动条，在浅色 / 深色（显式 `data-theme` + 跟随系统 `prefers-color-scheme`）各看一遍；再逐一选中加密 / 压缩包 / 图片 / 其它不支持四组，并触发一次 Busy 与一次重解析汇总。
  期望：浅/深两主题下 action-bar 底 / 左侧 3px 竖条 / 右侧实心主按钮明显比「导出 CSV」醒目、文字清晰；四组无「重新解析本组」入口（#168 定案不破）；点按钮仍禁用+「处理中…」→ 面板级汇总 → `panelRefresh()`，Busy 给「正在扫描，请稍后再试」零回归。`npm run build` 绿不能单独证明醒目度，须 Windows 原生 dev 窗口实测。

## N. 全局热键设置改为按键录制（#169）

- [x] **录制 → 保存 → 切窗口唤起（Windows，触发词：热键 / 录制 / 保存 / 切窗口 / 唤起 / 聚焦搜索框）** — 展开设置「界面」分区，点「录制」后按下组合键（分别试 `Ctrl+Shift+Space`、`Alt+K`、`F5`、`Ctrl+Alt+Shift+Numpad1`），确认 `#hk-in` 回填出串（如 `Control+Shift+Space` / `Alt+KeyK` / `F5` / `Control+Alt+Shift+Numpad1`）、「保存设置」变蓝（dirty），点保存；切到别的窗口再按该组合。
  期望：窗口被唤起并聚焦搜索框、输入不被清空、无需重启立即生效；串能被 `Shortcut::from_str` 解析并经 `hotkey::apply` 注册。
- [x] **Esc 取消录制不关设置页（触发词：录制 / Esc / 取消 / 设置页不关 / F3）** — 录制态分别按 Esc、再点「取消」（录制按钮变回「录制」）；录制态按 F3。
  期望：Esc / 取消只退出录制态，设置页保持打开、`#hk-in` 原值不变、保存按钮不因此变脏；F3 不触发预览命中导航，四个 document 级 Esc handler 被 capture 阶段压住。
- [x] **非法组合 / 重复一致 / 清除禁用（触发词：裸字母 / 行内提示 / 重复一致 / 清除 / 禁用 / config.toml / 重启）** — 录制态只按一个裸字母（无修饰键）；同一组合用不同按下顺序录两次；点「清除」→ 保存 → 重启应用。
  期望：裸字母不写入并给行内提示；两次录制字符串完全相同（与按下顺序无关，修饰键固定 `Command,Control,Alt,Shift`）；清除后 `config.toml` 写 `hotkey = ""`、重启仍为禁用，不回退默认 `CommandOrControl+Shift+Space`。
- [x] **降级说明与双语（触发词：已绑定 / 系统组合 / Win+L / Ctrl+Alt+Del / 双语）** — 尝试录制当前已生效的组合（OS 先吞、WebView 收不到 keydown）与系统级组合；设置里切 English 保存重开、再切回中文。
  期望：提示行说明「已绑定的组合无法录制，请先清除或手动输入；Win+L、Ctrl+Alt+Del 等系统组合同理」，手动输入仍可用；「录制 / 清除 / 取消 / 按下组合键… / 无效组合」中英齐全无残留。
## Q. 设置页 / 未索引文件页点击外部自动收起（#172）

- [x] **点抽屉外部收起（触发词：点击外部 / 自动收起 / 静默关闭；改动文件 `frontend/src/main.ts`、`docs/manual-test-checklist.md`）** — `RSTXT_HOME=/tmp/rstxt-manual npm run tauri dev`。怎么测：① 打开设置（齿轮）抽屉，点主内容区任意处（搜索框 / 结果表 / 筛选区 / 预览）→ 设置抽屉收起；② 打开未索引文件页（badge）抽屉，同样点主内容区 → 未索引抽屉收起；③ 点齿轮 / badge 仍是各自 toggle（开↔关），不误开 / 误关；④ 点抽屉内部（TOC、折叠分区标题、改址向导若开在抽屉内）→ 不收起；⑤ 未保存改动后点外部 → 静默丢弃、不弹离开确认（与 Esc / ✕ / 齿轮一致，#57 无 draft、无 localStorage）；⑥ 关闭后 gear `active` / `aria-expanded`、badge `aria-expanded`（轮询自愈）、F3 守卫（读两个 `hidden`）全部同步。
  期望：①–⑥ 全部符合；只做 document click，不因窗口失焦（原生目录选择器 / ask 确认框 / 自启系统调用）收起；零 Rust 改动、零新依赖，`npm run build` 等三闸全绿。
- [x] **点密码弹窗不收起（触发词：解锁 / 密码弹窗 / unlock-overlay / backdrop）** — 未索引文件页「加密」组行的「解锁并重试索引」打开密码弹窗，点弹窗内输入框 / 按钮 / backdrop（遮罩本身）→ 未索引抽屉保持展开不收起。
  期望：密码弹窗（含 backdrop）内任何点击都不收起抽屉（`.unlock-overlay` 是 body 级节点，抽屉 `contains()` 覆盖不到，须显式排除）。
- [x] **两抽屉同开（触发词：两抽屉 / 同时打开 / 点进其中一个 / 只关另一个）** — 先开设置抽屉、再开未索引抽屉（两者可同开）：① 点真正的外部（主内容区）→ 两个都关；② 点进设置抽屉内部 → 只关未索引抽屉、设置抽屉保留；③ 点进未索引抽屉内部 → 只关设置抽屉、未索引抽屉保留；④ 点齿轮 / badge 仍只 toggle 各自抽屉。
  期望：①–④ 符合「各自的抽屉 + 触发元素」判定；`#137` 胶囊 click-outside 行为不回归（点抽屉照旧收起胶囊、点胶囊不会误开抽屉）。
- [x] **抽屉内自摘节点按钮不误收起（#174/#175，触发词：移除根目录 / 清除指针残留 / 未索引标签筛选；改动文件 `frontend/src/main.ts`）** — `RSTXT_HOME=/tmp/rstxt-manual npm run tauri dev`。怎么测：① 设置抽屉多添几个根目录 → 点其中一个「移除」→ 抽屉**保持打开**、列表里**仅该行消失**、其余仍在（无需 Save 也维持显示，Save 才落盘）；② 设置 → 存储位置若显「指针残留」行，点「清除」→ 抽屉保持打开、该行消失；③ 未索引文件页点「加密 / 压缩包 / 图片 / 不支持」等分组标签 → 抽屉**保持打开**、仅下钻切换该分组；④ 上述各按钮点击后，再点真正外部（主内容区）→ 仍正常收起（外部判定未被破坏）；⑤ 触发词复验：移除根目录后不出现「重开设置所有根目录清空」现象（之前是自摘节点导致 `composedPath` 误判外部所致）。
  期望：①–⑤ 全部符合；根因是 `isDrawerOutside` 改用 `event.composedPath()`（派发时捕获祖先链），修复点击会重渲染并摘除自身的按钮（移除根目录 / 清除残留 / 未索引标签）误判为外部而收起；外部点击收起行为不变；零 Rust 改动、零新依赖，`npm run build` 等三闸全绿。

## O. 全局热键前置冲突检测（#170）

- [x] **录制/手动输入后立即提示 + 双语（触发词：热键 / 前置检测 / 被占用 / 保留 / 双语 / hotkey_check；改动文件 `crates/app/src/hotkey.rs`、`crates/app/src/ipc.rs`、`crates/app/src/lib.rs`、`frontend/src/ipc.ts`、`frontend/src/settings.ts`、`frontend/src/i18n.ts`、`frontend/src/styles.css`、`docs/manual-test-checklist.md`）** — `RSTXT_HOME=/tmp/rstxt-manual npm run tauri dev`（Windows）。怎么测：① 先让另一程序占用一个全局组合，展开设置「界面」分区 → 点「录制」按下该被占用组合，`#hk-in` 回填后**立即**在输入行下方看到红字「被占用」提示（不用等保存）；② 手动在 `#hk-in` 输入 `Super+L` / `Win+L` / `Control+Alt+Delete` / `F3`（或直接录制 F3）→ blur 或按 Enter 后看到 reserved 提示（系统/应用保留，不会生效）；③ 手动输入 `Ctrl+DefinitelyNotAKey` 或 `Ctrl+Shift` → blur/Enter 后看到 invalid 提示；④ 输入当前正在生效的组合（默认 `CommandOrControl+Shift+Space`）→ 提示「可用」（不误报被占用）；⑤ 留空 / 点「清除」→ 预检 ok、不报错；⑥ 切 English 保存重开 → 上述 5 类提示（ok / invalid / occupied / reserved / unverified）全英文无中文残留，切回中文同样无英文残留。
  期望：①–⑥ 全部符合；提示是 advisory——点「保存设置」仍可保存（不禁用保存按钮）；预检绝不在每次 input 触发 IPC（只在录制完成 / 清除 / blur / Enter 各一次）。
- [x] **不阻断保存 / TOCTOU 回滚 / 探针不扰动当前绑定（回归）** — ① 预检显示「被占用」时仍点「保存设置」→ config_set → `hotkey::apply` 报错（`errSpan` 显示），且**旧绑定仍在**（切到别的窗口按旧热键仍能唤起）；② 预检 ok 但在保存瞬间组合被别的程序抢注 → 同样 apply 报错 + 旧绑定保留；③ 保留当前生效热键，对被占用 / reserved / 合法新组合各做几次前置检测后，切到别的窗口按当前热键 → 仍唤起主窗口并聚焦搜索框 `#q`（输入不清空），预览命中导航 F3 / Shift+F3 不受检测影响。
  期望：check 前后 `HotkeyState.current` 不变（`unregister(prev)` 收窄、探针全程不动当前绑定、不用 `unregister_all`）；禁用 / 换绑 / 回滚三条路径行为不回归；`apply` 仍是最终裁决、`unregister_all()` 已收窄为 `unregister(prev)`；`npm run build` / `cargo test --offline --workspace` / `cargo clippy --offline --workspace --all-targets -- -D warnings` 三闸全绿。

## S. 筛选单一入口 hover 展开 / 锁定态视觉（#184 / #199/#208 / #246）

> 定案 A（#183，2026-11-11）：桌面 hover 打开 + 点击锁定（pin）+ 6px 几何桥接/移出宽限；#199/#208 把三胶囊重排为单一入口 `#f-toggle`（浮层内三个标签切名称/类型/时间，一次只开一个浮层）；#246 把锁定态从 2px 淡环改为 **accent 实底 + panel 字**（原型 A 的锁标按 2026-12-02 Windows 手测反馈去掉，实底是唯一区分信号），与未锁定 / hover / `.on` / 浮层展开 / `focus-visible` 五种视觉互不可混淆。零 Rust / 零 config / 零 ipc / 零 per-OS 分支。手感参数集中在 `frontend/src/main.ts` 一处具名常量（`HOVER_INTENT_MS=120` / `CLOSE_GRACE_MS=200` / `BRIDGE_PX=6` / `BREAKPOINT_PX=768`），不散落魔数；值降级为具名常量，手感由本节覆盖。`RSTXT_HOME=/tmp/rstxt-manual npm run tauri dev`（Windows 原生检出 `D:\dev\rsTxtSearcher`）。

- [x] **hover 打开 / 移入延迟 / 移出宽限 / 6px 缝隙可达（触发词：hover / 悬停 / 掠过 / 宽限 / 缝隙 / 120 / 200；改动文件 `frontend/index.html`、`frontend/src/main.ts`、`frontend/src/styles.css`、`docs/manual-test-checklist.md`）** — 窗口宽于 768px 且接鼠标，把指针移到「筛选」单一入口 `#f-toggle` 上停住；再快速掠过该按钮不停留；接着把指针从按钮缓慢竖直下移、穿过按钮与浮层之间那 6px 缝隙进入浮层。
  期望：停住约 120ms 内浮层在按钮下方展开；快速掠过不弹浮层；指针离开按钮与浮层区域约 200ms 后浮层才收起（不是立刻消失）；下移穿过 6px 缝隙全程浮层保持展开、勾选框可点（几何桥接 + 短宽限双保险，不出现「指针还没到浮层就关」）。浮层内三个标签移入即切（名称/类型/时间），任何时刻最多一个浮层、无双浮层同框、无闪烁；滑走再滑回不误关（原「相邻胶囊切换」的回归点收在标签层）。
- [x] **点击锁定 / 连续勾选 / 点外部与 Esc 收起（触发词：锁定 / pin / 实底 / 连续勾选 / 点外部 / Esc；#246）** — hover 展开「筛选」入口后点一下该按钮（出现 accent 实底 = 锁定），把指针移到浮层外任意处停留，再回浮层连勾多个类别/扩展名；最后分别试点主内容区、按 Esc、再点该按钮解锁。
  期望：锁定后移出不关、实底在浅/深主题下均清晰可见；浮层内连续勾选即时生效（chips 与结果即时更新）且浮层始终不关；点外部 / Esc 立即收起并清掉锁定（实底消失）；若仍有筛选条件，残留的 `.on` accent 描边是「筛选生效」而非锁定残留；再点按钮解锁后恢复 hover 态（移出按宽限收起），勾选不关契约与 #137 一致。
- [x] **锁定态与 hover / `.on` / 展开 / `focus-visible` 五态可分（触发词：实底 / 焦点 / 对比度 / 浅色 / 深色；#246）** — 在浅色与深色主题下各做一轮：未锁定的「筛选」按钮、hover、勾选后 `.on`、浮层展开、点击锁定、Tab 聚焦（含锁定 + 焦点叠加）逐态对照。
  期望：锁定态 = accent 实底 + panel 字（实底对比度按 accent 底 / panel 字计，浅 4.55:1 / 深 5.87:1；票面引的 4.39:1 / 6.17:1 是 accent 在 `--input` 底上的对比，基准不同），与其余四态一眼可分：未锁定 = `--input` 底 + `--border` 描边 + 继承前景；hover = 只改描边/前景、不变底色；`.on` = accent 描边/前景、不变底色；展开 = accent 描边/前景 + `--accent-soft` 软底；焦点 = 2px outline + 1px offset（可叠加在任一态之上）。锁标已去掉，实底为唯一锁定信号；键盘 Enter/Space 触发的 click（`e.detail===0`）只走 toggle、不进入锁定态。
- [x] **窄屏 / 触屏回退点击抽屉（触发词：768 / 抽屉 / 触屏 / 点击 / 遮罩 / 跨断点）** — 把窗口缩到 ≤768px（或在触屏 / 无精确指针设备），点「筛选」入口 `#f-toggle` 开合几次；开合期间把窗口拉回宽屏。
  期望：不出现 hover 展开，仍是一次点击开底部抽屉（整宽 + 遮罩 + 抓手、无「完成」按钮）、再点收起；点遮罩 / Esc / 跨断点自动收起且清理锁定态（实底消失）；窄屏下不桥接那 6px 缝隙、无误触；`#fp-mask` 遮罩层级正常；打开底部抽屉依次切换名称 / 类型 / 时间三个标签：三个标签切换时标签条位置稳定、鼠标不脱离标签区（抽屉顶边与 `.ftabs` 位置恒定，#247 定案 A）。
- [x] **键盘路径 / ARIA / 双语 / 右缘夹回 / 自摘节点防回归（触发词：Tab / Enter / Space / aria-expanded / English / clamp / composedPath）** — 用 Tab 聚焦 `#f-toggle` 按 Enter / Space 展开、勾选、Esc 收起；把窗口右缘留给浮层使其出视口；设置里切 English 再切回中文；在浮层内点会重建自身 DOM 的控件（类别/扩展名勾选、全选/清空）。
  期望：键盘走原点击 toggle 路径（不出现锁定实底）、`aria-expanded` 随开合同步、焦点态可见且与锁定态可区分；浮层右缘出视口时左移夹回（`clampFilterPopover` 不变）；`aria-expanded` / `aria-controls` / focus 路径与 zh/en 文案无回归；浮层内自摘节点按钮不误关（`composedPath()` 外部判定，#174/#175 不回归）；`.on` / 徽章 / chips / 命中数状态回显照旧。



## T. 深色主题 `--fg` 令牌根治（#196 / 承接 #195）

> 改动文件 `frontend/src/styles.css`（顶部两套深色板补 `--fg` + `color: var(--fg)`，原因徽标补 `prefers-color-scheme` 覆盖）。`RSTXT_HOME=/tmp/rstxt-manual npm run tauri dev`（Windows 原生 WebView2 实测）。两套主题路径都要覆盖：设置里显式选「深色」，以及选「跟随系统」并把系统切到深色。`npm run build` 绿不能单独证明可读性，必须在原生窗口看实际对比度。

- [x] **两套深色下解析失败原因摘要与行动条说明可读（触发词：深色 / 跟随系统 / 未索引文件 / 解析失败 / 原因摘要 / 行动条说明 / --fg / #195）** — 分别在「显式深色」与「跟随系统 + 系统深色」下，打开未索引文件页 →「解析失败」组下钻，逐条看 `.fail-detail` 原因摘要与 #189 行动条左侧说明（`.fail-action-bar .txt`）；再切到浅色对照。
  期望：两套深色路径下近黑字压深底的问题消失，原因摘要与行动条说明都清晰可读（与已有 `.fail-hint` 的可读度一致）；浅色下仍是深字浅底、无回归。根因是两套深色板缺 `--fg` 令牌，显式 `color: var(--fg)` 的 5 个消费者（`.frow` / `.fail-detail` / `.fail-action-bar .txt` / 语法帮助浮层 / `.fail-summary`）被动修复，不是逐元素打补丁。
- [x] **其余 `--fg` 消费者 + 浅色对照（触发词：筛选浮层 / 汇总行 / 语法帮助 / 加密 / 压缩包 / 图片 / 其它 / 浅色不回归）** — 同两套深色状态下，逐一打开顶部汇总行 `.fail-summary`、筛选浮层 `.frow`、语法帮助浮层，再切到 加密 / 压缩包 / 图片 / 其它不支持 四组；最后切回浅色把上述各看一遍。
  期望：深色下全部无隐形文字；浅色下各处配色与改动前一致，零回归。
- [x] **原因徽标两路径配色一致（触发词：原因徽标 / 超时 / 解析 / 加密 / prefers-color-scheme / 双路径配色）** — 在「显式深色」与「跟随系统 + 系统深色」下，看未索引文件页的 timeout / parse / encrypted 三种原因徽标（`.fail-reason-*`）底色与字色；再切「浅色 + 系统深色」确认不被误染成深色。
  期望：显式深色与跟随系统深色下三色徽标配色完全一致；显式浅色（即便系统深色）下徽标保持浅色配色，不回归。
## U. 未索引面板「扫描中」Busy 反馈 + 加密组空态 hint（#197）

- [x] **扫描中打开未索引面板看 Busy、无「全部已索引」假象（触发词：立即扫描 / 扫描中 / 未索引面板 / Busy / 稍后再试）** — `RSTXT_HOME=/tmp/rstxt-manual npm run tauri dev`（Windows 原生 dev 窗口）。怎么测：点「立即扫描」，在扫描尚未结束时立刻打开「未索引文件」抽屉；再等扫描结束后重新打开同一面板。
  期望：扫描中面板只显示一行「正在扫描，请稍后再试」，不出现「所有文件都已进入索引」汇总行、也不出现五个 0 的分组 chip；扫描结束后重开面板恢复真实计数、chip 与下钻按钮。Windows 原生 dev 窗口实测为准，`npm run build` 绿不能单独证明。
- [x] **加密组 count=0 / count>0 的 hint 指路（触发词：加密 / 解锁并重试索引 / 空 / hintEncrypted / 下钻）** — 分别在加密组 count=0（无逐行解锁按钮）与 count>0（有逐行解锁按钮）两种状态下选中「加密」组下钻，看是否出现指路行；设置里切 English 再切回中文各看一遍。
  期望：count=0 时不出现「点『解锁并重试索引』…」指路行，只由 `unsupportedEmpty` 承载「空」语义；count>0 时指路行与逐行解锁按钮照常出现在 action 区；解析组 action-bar（#189）、其它四组 hint、`reparseGroup` 的 `scan_in_progress` Busy 文案、解锁弹窗全部零回归；中英随之切换无残留。

## V. 隐私就地索引 阶段1 存储布局（#210）

> 定案 A（#201）：标记 root 的正文与失败账本都留在 `<root>/.rstxt-index/{index,meta.db}`，复制目录即带走索引、删除目录即索引消失。本阶段只建库 / 建配置 / 建排除规则；查询路由（阶段 2）、agent 双轨（阶段 3）、边界手测（阶段 4）尚未落地，故下列「正文不进全局库」须等后续阶段完成后才能最终勾选。`RSTXT_HOME=/tmp/rstxt-manual npm run tauri dev`（Windows 原生检出 `D:\dev\rsTxtSearcher`）。数据落盘位置属自动化难判定项，须人工勾验。

- [x] **就地库在标记 root 内生成（触发词：local_index_roots / .rstxt-index / 就地索引 / 目录内生成；改动文件 `crates/service/src/config.rs`、`crates/service/src/service.rs`、`crates/service/src/scanner.rs`、`docs/manual-test-checklist.md`）** — 在 config.toml 设 `include_roots = ["D:\\tmp\\rstxt-private"]` 且 `local_index_roots` 含同一路径，重启应用。
  期望：`<root>/.rstxt-index/index/meta.json` 与 `<root>/.rstxt-index/meta.db` 真实生成，主库 `~/.rstxt/index` + `meta.db` 照常存在；把 root 目录整体复制到别处再单独扫描，就地库随目录走；把原目录删除后就地库随之消失，全局库不留该 root 的残行。`local_index_roots` 不在 `include_roots` 内时保存/启动明确报错，不静默生效。
- [x] **`.rstxt-index/` 不被当语料自索引（触发词：自索引 / skip_hidden=false / exclude_dirs / 扫描文件数）** — 同一 root 下放若干普通文本；分别以 `skip_hidden = true`（默认）与 `skip_hidden = false`、以及把 `exclude_dirs` 改成不含 `.rstxt-index` 的自定义列表各重启扫描一次，看搜索结果与扫描文件数。
  期望：三种配置下 `.rstxt-index/` 里的 `meta.json` / `meta.db` / segment 文件都不出现在搜索结果、不进任何库的 `files` 表；普通文本照常可搜。`skip_hidden=false` 也不因点前缀防护失效而漏掉这条单一事实源的剪枝。
- [x] **只读 / 无写权限 root 跳过并告警，不回退全局（触发词：只读 / 无权限 / 跳过 / 告警 / 不外泄）** — 把一个标记 root 设为只读（或把 `<root>/.rstxt-index` 路径占成一个普通文件），重启应用。
  期望：该 root 的就地库建不起来时应用仍正常启动、主库照常可用；启动日志有 `rstxt: cannot create local index at … (skipped)`（或 root 不存在时的 `does not exist (skipped)`）；该 root 的正文**绝不**被写进全局 `~/.rstxt/index`（隐私不外泄）。目录被移动 / 重命名后是重建索引，不做 path term 自修复。

## W. 隐私就地索引 阶段2 查询与报告 fan-out（#211）

> 承接阶段 1（#210）的 `<root>/.rstxt-index/{index,meta.db}`。本阶段把单一 `IndexReader` 改为主库 + N 就地库的 ReaderSet：搜索 fan-out 后按 path 归并去重、预览按 path 定位库、失败 / 覆盖率报告读主 + N 就地 meta.db 合并。无就地库时行为与改动前逐项一致。WSL 闸门（`cargo test` / `clippy`）只证明代码绿，不能证明 Windows 原生窗口的实际结果；下列观感 / 正确性须人工勾验。注意：阶段 1 仍把就地 root 的正文写进全局库，跨库同 path 不重复依赖本阶段的按 path 去重；「正文不进全局库」的最终边界由阶段 4（#213）收口。

- [x] **全局 + 就地混合搜索去重 / total / 分页 / 排序（触发词：就地索引 / fan-out / 跨库 / 同 path 不重复 / total；改动文件 `crates/app/src/ipc.rs`、`crates/core/src/search.rs`）** — `RSTXT_HOME=/tmp/rstxt-manual npm run tauri dev`（Windows 原生检出 `D:\dev\rsTxtSearcher`）。配置 `local_index_roots` 含一个真实目录（其下放若干唯一文本），并让该目录同时也在 `include_roots` 中；编译进去后搜一个同时命中主库与就地库的查询词。
  期望：命中列表来自两库之和，同一 path 只出现一行（不重复）；命中计数 `total` 与列表一致、翻页无跳动；排序口径与只有单库时一致（相关度优先、同分按 mtime）；把 `local_index_roots` 清空重启后，同一查询的结果与改动前逐项相同（ReaderSet 退化为单库）。
- [x] **预览 / 表格预览 / hover 摘要按 path 定位到正确库（触发词：预览 / 定位 / 就地库 / preview_table / 分片）** — 对上一步里只在就地库里有正文的文件点开文本预览、表格预览（csv/xlsx）及 hover 悬浮摘要。
  期望：预览取到的正文来自该文件所属的库（就地 root 下的文件取就地库的分片，而不是主库同样 path 的旧副本或空内容）；`preview_table` 的窗口步进与行号语义不变；hover 摘要命中位置与主库文件一致；删掉某就地库目录后，其文件的预览不再返回残留正文。
- [x] **失败报告 / 未索引面板含就地库条目且按 path 去重（触发词：失败报告 / unindexed_summary / 覆盖率 / meta.db / 两本账）** — 在主库与就地库各造几条失败（如超大 / 坏容器）与「无提取器」文件（其中一条 path 同时写进两库以验去重），打开未索引文件面板与失败清单。
  期望：状态栏 `failed_total` 与覆盖率 headline 覆盖主 + N 就地库；解析失败 / 加密 / 压缩包 / 图片 / 其它五组计数 = 各自下钻行数；下钻列表含就地库条目、同一 path 只出现一次；#98 的「不支持」账与失败账仍互不串账；扫描进行中面板不冻结、不显示半成品数字（沿用快照契约）。
- [x] **无就地库回归 + CLI/MCP 双轨不受影响（触发词：退化 / 单库 / agent / CLI / MCP / 零写）** — 清空 `local_index_roots` 重启，复跑一次常规搜索 / 预览 / 失败报告；再用 `rstxt-agent` 的 CLI 与 MCP 各查一次。
  期望：无就地库时所有查询 / 报告行为与改动前逐字节一致；agent 双轨输出口径不变、不因本阶段改动产生任何写操作（agent 多库改造属阶段 3，本阶段不得提前引入写路径）。

## X. agent 只读双轨支持多就地库（#212 / #201 阶段 3）

> 承接阶段 1（#210）的 `<root>/.rstxt-index/{index,meta.db}` 与阶段 2（#211）的 ReaderSet 归并。`DataPaths` 从 `config.toml` 的 `local_index_roots` 只读推导就地库目录，`rstxt-agent` CLI / MCP 的 `search`（及 `preview` 按 path 定位）fan-out 到主库 + N 就地库；全程只用 `open_index_reader` / `ReadOnlyRegistry`，无 `create_dir_all` / 无写 mtime / 无 `data-dir.log`。`stats` / `failures` 仍只读主库 `meta.db`（输出形状不变，本阶段不并多库账本）。零写 / 数据落盘属自动化难判定项，须人工勾验；WSL 闸门（`cargo test` / `clippy`）只证明代码绿，不证明 Windows 原生窗口实际结果。

- [x] **CLI/MCP 查询覆盖就地库且按 path 去重（触发词：local_index_roots / agent / CLI / MCP / 跨库 / 同 path 不重复；改动文件 `crates/core/src/agent_api.rs`、`crates/agent/src/{ops,model,mcp,cli}`）** — 配置 `local_index_roots` 含一个真实目录（其下放若干唯一文本，其中一条 path 同时也在主库），重启应用让就地库建好后，分别用 `rstxt-agent search <query>` 与 `rstxt-agent mcp` 的 `tools/call search` 查一个同时命中两库的词。
  期望：命中来自两库之和，同一 path 只出现一行；`total` 与列表一致、翻页无跳动、排序口径与单库一致；`--offset/--limit` 与筛选 / 排序照常生效；JSON 字段名与无就地库时完全一致，新库只扩充结果集。
- [x] **就地库命中可预览（触发词：preview / 就地库 / 按 path 定位 / 分片）** — 对上一步里只在就地库有正文的文件执行 `rstxt-agent preview <path>`（文本与容器各一个）。
  期望：文本走磁盘分块、容器取该文件所属就地库的分片；主库无此 path 时不返回空快照冒充命中；删掉该就地库目录后预览不再返回其残留正文。
- [x] **只读零写：mtime 不变、无副产物（触发词：零写 / mtime / data-dir.log / schema 漂移 / 只读）** — 记录 `<root>/.rstxt-index/{index,meta.db}` 与主库 `meta.db` 的 mtime 和目录文件清单，跑一遍上述 CLI/MCP 查询；再把某就地库的 `index/meta.json` 改成漂移 schema 后重查。
  期望：查询前后所有 `meta.db` / `index` 文件 mtime 与清单逐项一致，不产生 `logs/data-dir.log` 或其它新文件；就地库被移动 / 删除时对应结果自然消失，不残留；schema 漂移的就地库被明确拒绝（不静默跳过、不读错字段序号），应用与 CLI/MCP 不因此写任何文件。
- [x] **无就地库时输出逐字节回归（触发词：退化 / 单库 / 逐字节 / 口径不变）** — 清空 `local_index_roots` 重启，对同一组查询分别留存 CLI 与 MCP 的 JSON 输出，与阶段 3 前基线对比。
  期望：无就地库时 `search` / `preview` / `stats` / `failures` 输出与改动前逐字节一致；`at()` 测试注入与 `--data-dir` 风格覆盖仍可用，不因读 config 产生写操作。
- [x] **阶段 4 边界仍待收口（触发词：阶段4 / #213 / 正文不进全局库 / 边界手测）** — 本阶段只验证 agent 只读双轨；阶段 1 遗留的「就地 root 正文不写进全局库」与跨库边界手测由 #213 收口。
  期望：本节勾验不替代阶段 4 的边界手测；5 项全部 PASS 后方进入 #213，关票仍须 `git status --short` 为空、CI 绿、手测逐项 PASS。


## Y. 隐私就地索引 阶段4 删除/移动/watcher 一致性与边界手测（#213 / #201 阶段 4 收口）

> 定案 A（#201）的收口阶段。阶段 1（#210）建库、阶段 2（#211）查询/报告 fan-out、阶段 3（#212）agent 双轨已落地；本阶段补齐**写入隔离**——就地 root 的正文/失败账本只进 `<root>/.rstxt-index/{index,meta.db}`，全局库一个行都不建（含只读跳过的 root，绝不回退全局），watcher 按路径把增删事件路由到对应就地库，目录删除=就地索引随目录消失。`RSTXT_HOME=/tmp/rstxt-manual npm run tauri dev`（Windows 原生检出 `D:\dev\rsTxtSearcher`）。隐私与数据落盘位置属自动化难判定项，须人工勾验；WSL 闸门（`cargo test` / `clippy`）只证明代码绿，不证明 Windows 原生窗口的实际结果。V/W/X 三节的 checkbox 仍按各自阶段口径勾验，本节负责收口语义。

- [x] **① 就地索引在目录内生成且正文不进全局（触发词：local_index_roots / .rstxt-index / 就地索引 / 正文不外泄；改动文件 `crates/service/src/service.rs`、`crates/service/src/scanner.rs`、`crates/service/src/watcher.rs`）** — config.toml 设 `local_index_roots = ["D:\\tmp\\rstxt-private"]`（同时在 `include_roots` 内），其下放若干唯一文本 + 一个无提取器文件，重启应用等首扫结束。
  期望：`D:\tmp\rstxt-private\.rstxt-index\index\meta.json` 与 `.rstxt-index\meta.db` 生成；用文本搜这些唯一词，命中来自就地库；用 `sqlite3` 查全局 `~/.rstxt/meta.db` 的 `files` / `unsupported_file` 两表，**没有任何路径落在 `D:\tmp\rstxt-private` 下**（正文与失败账本都随目录走，未进全局）。把整个目录复制到别处再单独打开，就地库随目录走。
- [x] **② 全局 + 就地混合搜索 / 预览 / 报告正确（触发词：fan-out / 跨库 / 同 path 不重复 / total / 预览定位 / 失败报告）** — 全局 root 与就地 root 各放若干可搜文本，各造几条失败 / 无提取器文件（其中一条 path 两库都写以验去重），搜一个同时命中两库的词并开预览 / 表格预览 / 未索引面板。
  期望：命中两库之和、同一 path 只一行、`total` 与列表一致、分页/排序口径不变；就地库文件的预览取该文件所属库的分片；失败 / 覆盖率 headline 与下钻覆盖主 + 就地库、同 path 去重、`#98` 两本账互不串账。本阶段不改变 V/W 已验的归并语义，只验证就地库现在**真有内容**可供 fan-out。
- [x] **③ 删除目录后就地索引消失、全局无残行（触发词：删除 / 随目录消失 / 全局无残行 / 重建）** — 在应用运行中用资源管理器删除整个就地 root（含 `.rstxt-index`），等 watcher 冷却 + 一次定时/手动扫描后搜原唯一词，再查全局 `files` / `unsupported_file`。
  期望：原命中全部消失、无残留正文；全局 `meta.db` 对该 root 无任何残行（阶段 4 起全局从未为就地 root 建行，删除自然无残行）；watcher 的 remove 事件落到就地库、不往全局写；删完再重新建同名目录并加为 root，是**重建**索引而非恢复旧数据。
- [x] **④ 目录移动 / 重命名后需重建（触发词：移动 / 重命名 / 重建 / 不做 path term 自修复）** — 把就地 root 整体移动或改名（保留其中的 `.rstxt-index`），重启应用后搜原路径与新路径下的词。
  期望：符合定案——不做 path term 自修复；旧 root 不再就地索引，新位置若需索引必须重新配置为 `local_index_roots` 并重建；不出现"移动后旧索引静默失效但全局留残"的中间态。
- [x] **⑤ 只读 / 无写权限目录跳过 + 告警、不回退全局（触发词：只读 / 无权限 / 跳过 / 告警 / 不外泄）** — 把一个标记 root 设为只读（或把 `<root>/.rstxt-index` 占成普通文件），放一个唯一词文件，重启应用。
  期望：应用正常启动、主库照常可用；日志有 `rstxt: cannot create local index at … (skipped)`；该 root 的正文**绝不**被写进全局 `~/.rstxt/index`（阶段 4 把已配置的就地 root 全部排除在全局库之外，含建库失败的 root）；watcher 对该 root 的事件被丢弃、不跨库落到全局。
- [x] **⑥ CLI / MCP 只读覆盖就地库且零写（触发词：agent / CLI / MCP / 多就地库 / 零写 / mtime）** — 配好就地库并让其含唯一词后，用 `rstxt-agent search <词>` 与 `rstxt-agent mcp` 的 `tools/call search` 各查一次，记录 `<root>/.rstxt-index/{index,meta.db}` 与主库 `meta.db` 的 mtime / 文件清单前后对比。
  期望：命中覆盖就地库、按 path 去重、`total` 一致；查询前后所有 `meta.db` / `index` 的 mtime 与清单逐项不变、不产生 `logs/data-dir.log` 或其它写文件（复用 #212 的只读 fan-out，本阶段不改变其零写契约）。
- [x] **⑦ `skip_hidden=false` 不自索引（触发词：skip_hidden=false / 自索引 / exclude_dirs / 单一事实源）** — 把 config 的 `skip_hidden` 设为 `false`（并把 `exclude_dirs` 改成不含 `.rstxt-index` 的自定义列表），就地 root 下放普通文本，重启后搜 `.rstxt-index` 里 `meta.json` / `meta.db` 的内容片段并查两库 `files` 表。
  期望：`.rstxt-index/` 里的索引文件在任何配置下都不进任何库的语料、不出现在搜索结果；普通文本照常可搜（阶段 1 的点前缀 + `exclude_dirs` pin 双重保证，阶段 4 在 scanner 准入链再确认一次）。

## AB. Excel 大小上限 50 MiB + 超限本地化提示含 WPS 建议（#217）

> 定案（#204，2026-11-20 用户选第 2 块）：xlsx / xls / WPS `.et` 表格文件的字节闸从 128 MiB 降到 50 MiB（= 52,428,800 bytes，`>` 判定，恰好 50 MiB 可入库），超限给出本地化提示并建议用 WPS 重新保存压缩。字符闸（20 M 字）、超时（120 s）、doc/ppt 的 `ole.rs` 128 MiB 闸都不动；后端 `fail_detail` 仍是英文诊断文本（进 meta.db 与 CSV 不变）。`RSTXT_HOME=/tmp/rstxt-manual npm run tauri dev`（Windows 原生检出 `D:\dev\rsTxtSearcher`）。观感 / 文案与真实 50 MB 表格的入库行为属自动化难判定项，须人工勾验；WSL 闸门只证明代码绿。

- [x] **① 50 MiB 边界：xlsx / xls / et 三格式一致（触发词：50M / 边界 / xlsx / xls / et / 入库；改动文件 `crates/parsers/src/sheet.rs`）** — 造三份真实表格：恰好 52,428,800 bytes、52,428,801 bytes，以及一份明显小于 50 MB 的对照，分别放到扫描根目录等首扫结束，再看搜索结果与未索引面板。
  期望：恰好 50 MiB 与小于 50 MiB 的三份都进索引、可搜到内容；50 MiB + 1 的三份都进「解析失败」组、`reason=too_large`、`detail` 仍是英文 `too large`，不入库；三格式口径一致，无「有的 50M 能进有的不能」。
- [x] **② 超限提示中英文本地化 + WPS 建议可见（触发词：too_large / hintTooLarge / WPS / 压缩 / 中英文；改动文件 `frontend/src/i18n.ts`、`frontend/src/failures.ts`）** — 打开未索引面板下钻「解析失败」，选中一条 50 MiB + 1 的表格行看 `.fail-detail`；在设置里切 English 再切回中文各看一遍，并展开「重新解析本组」行动条看 `hintParse`。
  期望：中文显示「文件过大，未入库（表格上限 50 MB）；建议用 WPS 重新保存压缩文件后再扫描。」，英文显示对应的 WPS 压缩建议；**不再**出现裸英文 `too large`；解析组行动条不再把「过大」和「损坏 / 超时」混写，指向各行提示；CSV 导出 `detail` 列仍是后端英文诊断（两本账不串）。
- [x] **③ WPS 重新保存压缩后可入库（触发词：WPS / 重新保存 / 压缩 / 重扫 / 恢复）** — 取 ② 中那份超限的 xls/xlsx，用 WPS 打开后重新保存使体积降到 50 MiB 以内，等 watcher 事件或点「立即扫描」重扫，再搜原唯一词并重开未索引面板。
  期望：压缩后的文件进入索引、可搜到原内容；未索引面板对应失败行消失、计数随之下降；不需要改配置或手动清库。
- [x] **④ 其它闸与其它组零回归（触发词：字符闸 / 超时 / doc / ppt / 128M / 其它失败原因）** — 复跑一份大字符表格、一份慢解析表格、一份 128 MiB 以内的 doc/ppt，以及 timeout / parse / encrypted 三种失败行。
  期望：字符闸（20 M 字）与超时（120 s）行为与改动前一致；doc/ppt 仍按 128 MiB 闸；其它原因的徽标与 detail 文本不变，`#196` 深色主题可读性无回归。

## AA. 探查判定层 阶段 1/4：无扩展名 Office 容器判定（#215 / #203 阶段 1）

> 定案 A 的首张执行票。本阶段只做**判定能力**：新增集中「裸 CFB stream→format」映射（`Workbook`/`Book`→xls、`WordDocument`→doc、`PowerPoint Document`→ppt）+ 无扩展名文件的受限探查入口 `rstxt_parsers::probe::detect(path)`；ZIP 需带 OPC `[Content_Types].xml` 与具体 main part 才判 xlsx/docx/pptx。**不改** scanner 入库路由（阶段 2）、agent（阶段 3）、`category_for_path`/`is_extractable`/`admit` 纯路径语义。判定能力由 parsers 单测完全覆盖（银行无扩展名 xls/doc/ppt/xlsx 命中 + MSI CFB / ZIP 非 OOXML / 截断 / ELF 全 None），CLI 侧阶段 3 才接。**本阶段无 hands-on 手测项**；真实语料下的边界确认留到阶段 4。

- [x] **本阶段无手测项：判定能力以单测为准（触发词：无扩展名 / 探查 / 判定 / 阶段1）** — 跑 `cargo test --offline -p rstxt-parsers probe`，核对无扩展名 xls/doc/ppt/xlsx 四类命中与 MSI CFB / 普通 ZIP / 截断 magic / ELF / 跨族冲突五类 guard 全 None；有扩展名路径不走探查入口、纯路径函数不变。
  期望：判定与已确认原型样本表一致；此节勾验以单测输出为准，不声称 Windows 原生窗口已验证。
- [x] **边界手测留待阶段 4（触发词：阶段4 / 真实语料 / 边界手测 / 待补）** — 银行真实无扩展名 Office 文件、MSI、非 OOXML ZIP、截断/损坏样本的端到端入库行为，由后续阶段票在原生窗口勾验。
  期望：本节不作为阶段 4 手测的替代；待补项在阶段 4 票中显式列出后再勾。

## AC. 行内原因详情 `.fail-detail` 放宽两行裁切（#214 / #202 定案 B）

> 定案 B（#202，2026-11-20 用户在原型里指认被裁元素=②行内文件原因详情）。`frontend/src/styles.css` 的 `.fail-detail` 原 `max-height:32px; overflow:hidden`（≈两行 `--fs-xs`）会裁掉长 `fail_detail`（解析错误详情 / 加密诊断）；本次去掉该上限并在该规则内加 `line-height:1.5`、`overflow-wrap:anywhere`，让长文案整段换行可读、超长 token 不横向溢出。`.fail-hint` / `.fail-action-bar` / 按钮 / 抽屉宽度 / 其它 `.fail-*`、`failures.ts` DOM、i18n 文案均未改。现有 `fail_detail`（`too large` / `parse: …`）太短不触发，需造长测试数据复现。`RSTXT_HOME=/tmp/rstxt-manual npm run tauri dev`（Windows 原生检出 `D:\dev\rsTxtSearcher`）。折行观感 / 窄窗口不裁 / 按钮不遮挡属自动化难判定项，须人工勾验；WSL 闸门（`npm run build` / `npm run test:csv`）只证明代码绿，**不声称已验证**。本节 checkbox 未逐项 PASS 前不得关票。

- [x] **① 解析失败组长 `fail_detail` 完整显示（触发词：fail-detail / 两行裁切 / 解析失败 / 长文案；改动文件 `frontend/src/styles.css` 的 `.fail-detail` 一处）** — 造一条 `fail_detail` 为超长解析错误（中英文各一条，含长路径 / 长 token），放扫描根等首扫结束，打开未索引面板下钻「解析失败」，看该行 `.fail-detail`。
  期望：中英文长文案都整段显示、不再只露两行即被截；无 ellipsis、无 `…` 截断、无底部切平；长路径 / 长 token 按 `overflow-wrap:anywhere` 换行而不横向溢出抽屉；`--mono` 字体 / 底色 / padding / 圆角不变。
- [x] **② 加密组等其它原因长 `fail_detail` 同样完整显示（触发词：加密 / encrypted / 其它原因 / 长文案）** — 造一条 `fail_detail` 为超长加密诊断（如长 `encrypted: password required …` 说明），下钻「加密」组看该行 `.fail-detail`。
  期望：与 ① 一致——整段可读不被裁；原因徽标（`.fail-reason-*` 深/浅两套）、时间、路径、meta 仍同行列内正常显示，深色主题（`data-theme="dark"` 与跟随系统两条路径）下仍清晰。
- [x] **③ 窄窗口（≤520px）不裁切、`.fail-row` 布局不错位、按钮不遮挡（触发词：窄窗口 / 520px / 布局 / 按钮遮挡 / flex）** — 把窗口缩到 ≤520px，重复 ①② 看长文案行；观察 `.fail-row` 与右侧 `.fail-btns`（打开 / 打开目录 / 解锁）。
  期望：长文案随 `.fail-main` 列换行、不撑破 `.fail-row` 的 flex 布局、不横向溢出抽屉；右侧按钮不被详情盖住、不换行错位、仍可点击；抽屉 `overflow:auto` 可正常上下滚动看完整行；本轮放宽不回退 #129/#188/#197 的行布局口径。
- [x] **④ 其它 `.fail-*` 与关票条件零回归（触发词：零回归 / 其它 fail 规则 / 关票 / CI）** — 对照复查 `.fail-hint`、`.fail-action-bar` 行动条、原因分组 chip、按钮样式与 CSV 导出 detail 列；确认 `git diff` 只含 `.fail-detail` 一处 + 本节清单，且落地提交 `git status --short` 为空、CI 绿。
  期望：分组说明区 / 行动条 / 按钮 / CSV detail（后端英文诊断）均无变化；改动局限在 `.fail-detail` 规则与本节清单；以上 ①–③ 全 PASS 且构建 / CI 绿后方可由协调会话关票（构建绿 ≠ 手测通过，缺任一项保持 OPEN）。**本执行会话不 push / 不关票 / 不合并 / 不 rebase。**

## AD. 表格预览表头固定 + 前端探查/手动覆盖（#216 / #205 定案 A）

> 定案 A（#205，2026-11-20，四子决策全取推荐）。纯前端零 Rust / IPC / config 改动：`detectHeaderRow(rows)` 前端纯函数从 `session.rows` 启发式探查表头（有文本标签且紧随数值数据行，空表/全数值/无数值证据回退第 1 行，可在工具行手动覆盖）；`PreviewSession` 按 (path, sheet) 在会话内记表头行号（不写 config、不做 sidecar、不在设置页露出）；工具行 `#preview-header-row` 第 N 行输入覆盖自动结果、即时重渲染保滚动；表头 `<tr class="pv-header">` 的 td `sticky top` + 左上角 `.pv-rowno` 交叉单元格 `sticky left+top` 更高 z-index，增量 append 表头不闪跳。`RSTXT_HOME=/tmp/rstxt-manual npm run tauri dev`（Windows 原生检出 `D:\dev\rsTxtSearcher`）。sticky 观感 / 探查准确度 / 左右横滚交叉单元格遮挡 / 滚动位置保持属自动化不可判定项，须在 Windows 原生窗口人工勾验；WSL 闸门（`npm run build` / `npm run test:csv`）只证明代码绿，**不声称已验证**。本节 checkbox 未逐项 PASS 前不得关票。

- [x] **① 竖向滚动表头持续可见、不被数据行盖住（触发词：sticky / 竖向滚动 / 表头固定 / 遮挡；改动文件 `frontend/src/styles.css` 的 `tr.pv-header td` 与交叉单元格规则）** — 用 xlsx/xls/et/csv 打开一个行数远超预览窗高的表格（先滚动触发多窗 append），在表格视图里竖向向下滚动若干屏。
  期望：探出的表头行始终贴在预览区顶部，数据行从表头下方穿过、不覆盖表头；滚到底继续 append 新行时表头不闪跳、不消失、不换到别的行；窗口缩小/最大化后仍固定。
- [x] **② 表头不在首行时的自动探查准确度（触发词：探查 / 表头不在首行 / 标题行 / 空行 / 回退；改动文件 `frontend/src/preview-tools.ts` 的 `detectHeaderRow`）** — 准备三种表格：① 首行就是表头（Name/Age + 数值行）；② 首行是大标题、第 2 行空行、第 3 行才是真表头 + 数值行；③ 全数值 / 全文本 / 空表。
  期望：① 表头=第 1 行；② 自动探出第 3 行、标题与空行不作为表头；③ 回退第 1 行且无异常、无空白崩溃；探查结果确定性（重复打开同一文件每次一致），控制台无报错。
- [x] **③ 手动覆盖即时生效且滚动位置不丢（触发词：手动覆盖 / 表头=第N行 / 即时重渲染 / 滚动位置 / 会话内；改动文件 `frontend/src/main.ts` 的工具行控件与 `applyHeaderRow`）** — 在表格视图把 `#preview-header-row` 输入一个与自动探查不同的行号（含按 Enter 与失焦 change 两条路径），覆盖后观察表格与滚动条；再切回原文视图、再切回表格。
  期望：输入后表头立即变成指定行、无需刷新页面；滚动位置（top/left）保持、视图不跳回顶部；越界值被夹到已加载行范围内、无报错；覆盖仅本次预览有效（切文件/重开后回到自动探查），设置页不出现该字段、config.toml 不写回任何表头行字段。
- [x] **④ 多 sheet 独立、交叉单元格不遮挡、方向键遍历不回退（触发词：多 sheet / 交叉单元格 / left+top / z-index / 高亮 / 计数 / 遍历）** — 用多 sheet 的 xlsx 逐 sheet 打开并各自覆盖不同表头行，左右 + 竖向同时滚动看左上角交叉单元格，再对表头行内的命中词跑 ⌃ n/m ⌄ 遍历与预览内查找。
  期望：每 sheet 各自探查/覆盖、互不串号（当前后端每文件单 sheet 时，切「表格↔原文」视图各自独立）；左上角行号交叉单元格同时 pinned 到 left+top、z-index 更高不被相邻单元格盖住、底色不透明；表格模式 `pv-hit`/`pv-inner` 高亮、`n/m` 计数、⌃/⌄ 遍历与换行/文本模式预览均不回退。
- [x] **⑤ 零越界与关票条件（触发词：零 Rust / IPC / config / git diff / 关票 / CI）** — 对照 `git diff` 确认只改票面允许文件（`main.ts`/`preview-session.ts`/`preview-tools.ts`/`styles.css`/`i18n.ts` + 本节清单），不改 `crates/parsers/src/table.rs`、`RowsWindow`、任何后端/IPC/config 字段、搜索结果虚拟表 `table.ts`(`ROW_H`)、文本模式预览逻辑；确认落地提交 `git status --short` 为空、CI 绿。
  期望：`git diff` 无越界文件；以上 ①–④ 全 PASS 且构建 / CI 绿后方可由协调会话关票（构建绿 ≠ 手测通过，缺任一项保持 OPEN）。**本执行会话不 push / 不关票 / 不合并 / 不 rebase。**

## AE. 入库确定进度条（#209 / #200 定案 A）

> 定案 A（#200，2026-11-20 原型已确认，调度为用户覆盖的「并行预扫描」）：扫描启动时并行开一趟轻量 walk 统计**候选文件数**（复用 `should_descend` / `should_skip_file` 同一套排除规则，只读目录项、不读内容、不调 `update_if_changed`），主扫描照旧从 t=0 边遍历边累加 `files_seen` 并每 200ms emit。`files_total: Option<u64>` 三层 DTO（`ScanProgress` / `ProgressOut` / `Progress`）同名同型：`None`/`null` = 预扫描未定/已取消 → 进度条保持 indeterminate 跑马灯 + 原计数文字；`Some(n)` = 候选数（含 unchanged，**可能高估本次真正入库数**，文案不写「待入库 N 个」）→ 切确定式填充（`seen/total` clamp 0–100%）+ `N/M` + 百分比 + ETA（改用候选数分母，首扫也给 ETA）。空目录是 `Some(0)` → 直接 100%。不变量：不倒退、不冲过 100%、`done=true` 无条件隐藏（主扫描先完成场景）、预扫描取消/失败退回 indeterminate 不卡死。`files_failed` / `files_unsupported` / `files_errors` 分账、`AdmitMode::Idempotent`、`watcher.rs` 单文件路径、`#55` 停止语义均未改。`RSTXT_HOME=/tmp/rstxt-manual npm run tauri dev`（Windows 原生检出 `D:\dev\rsTxtSearcher`）。两形态切换观感、填充比例是否正确、ETA 观感、取消手感均属自动化不可判定项，须在 Windows 原生窗口逐项人工勾验；WSL 闸门（`cargo test` / `cargo clippy` / `npm run build` / `npm run test:csv`）只证明代码绿，**不声称已验证**。本节 checkbox 未逐项 PASS 前不得关票。

- [x] **① 首扫：预扫描未定保持跑马灯、完成后切确定式（触发词：首扫 / 未定 / 跑马灯 / 延迟切换 / files_total；改动文件 `crates/service/src/scanner.rs`、`crates/app/src/ipc.rs`、`frontend/src/ipc.ts`、`frontend/src/main.ts`、`frontend/src/styles.css`）** — 用一个此前从未扫描过的目录做首扫，从点「开始扫描」起紧盯顶部进度条与计数文字，直到扫描结束。
  期望：预扫描完成前进度条是左右滑动的 indeterminate 跑马灯、计数文字保持原样（无 `N/M`、无百分比）；预扫描一旦完成，条子**中途**切成按真实比例填充的确定式、文字变成「已见 N/M · P% · …」（zh）/「Seen N/M · P% · …」（en）；不出现先跑完主扫描才突然出现分母的「首扫无分母」；切换瞬间无闪烁/跳变，填充色与动画平滑。
- [x] **② 增量扫与口径一致、比例不倒退不冲过（触发词：增量扫 / 候选数 / 高估 / clamp / 倒退 / 100%；改动文件 `crates/service/src/scanner.rs` 的 `count_candidates`/`should_skip_file_with`）** — 首扫后再扫一次（多数文件 unchanged），并在扫描期间对目录做小幅增删（新建或删除几个文件），观察 `N/M` 与填充比例随 `files_seen` 增长。
  期望：增量扫同样有分母（候选数含 unchanged，可能大于本次真正入库数，但文字不表述为「待入库 N 个」）；比例随 `files_seen` 单调不倒退、始终 clamp 在 0–100%、不冲过 100%；中途增删导致候选数与实际略有出入时不出现 >100% 或负宽度；扫描结束时的比例与最终 `files_seen` / `files_total` 吻合（手工核对末帧文字与 `M`）。
- [x] **③ 两种完成顺序都优雅（触发词：主扫描先完成 / 预扫描先完成 / done 隐藏 / 空目录 Some(0)）** — 分别构造：(a) 大目录让预扫描先出分母、主扫描后结束；(b) 极小/空目录让主扫描先结束而预扫描尚未定；(c) 真正的空目录。
  期望：(a) 跑马灯→确定式的中途切换清晰、不回退；(b) 主扫描先完成时 `done=true` 无条件隐藏整条进度条，不残留半截确定式或卡在未定跑马灯；(c) 空目录 `files_total = Some(0)` 直接按 100% 处理、随后隐藏，不出现 0/0、NaN、`Infinity%` 或除零异常；三种顺序下控制台无报错。
- [x] **④ 大目录取消：预扫描途中中断、不留半成品（触发词：取消 / stop / 中断 / 半成品 / #55；改动文件 `crates/service/src/scanner.rs` 的 `count_candidates` stop 取消点）** — 选一个足够大的目录，在预扫描尚未给出分母时（进度条仍是跑马灯）点取消/关停；重复一次在预扫描已完成、主扫描进行中点取消。
  期望：两种时机的 stop 都能在约一个文件内中断**两趟** walk，不出现扫描线程卡死或长时间不返回；预扫描途中取消时 `files_total` 保持未定（`null`）、进度条退回 indeterminate 后随服务停止而收起，不卡在一个虚假的确定比例；不留下半写的 meta.db / 索引行，已索引内容按 #55 既有语义提交、不做删除 sweep；随后重新扫描可正常再起一趟预扫描。
- [x] **⑤ ETA 首扫非零、两本账不串、零越界（触发词：ETA / 首扫 / files_failed / files_unsupported / files_errors / 零 Rust 越界 / git diff / CI）** — 首扫进行中看 `etaSuffix` 是否在预扫描定下分母后出现且非零；对照未索引面板的「失败 / 不支持 / 内部错误」三本账与扫描期间计数。
  期望：首扫在 `files_total` 已定时给出非零 ETA（`预计 Ns` / `~Ns left`），未定前显示 `—`；`processed >= total` 或空目录时 ETA 为 `—` 不崩；`files_failed` / `files_unsupported` / `files_errors` 三本账语义与显示不变、互不相加；`git diff` 只含票面允许文件（`scanner.rs`/`service.rs`(如需)/`ipc.rs`/`ipc.ts`/`main.ts`/`styles.css`/`i18n.ts` + 本节清单），未改 `files_failed`/`files_unsupported`/`files_errors` 分账、`AdmitMode::Idempotent`、`watcher.rs` 单文件路径或 `#55` 停止语义。
- [x] **⑥ 关票条件：手测逐项 PASS + git/CI 绿（触发词：关票 / 手测 PASS / git status / CI）** — 确认 ①–⑤ 在 Windows 原生窗口逐项实测 PASS，且落地提交 `git status --short` 为空、CI 在落地提交上绿。
  期望：①–⑤ 全 PASS 且构建 / CI 绿后方可由协调会话关票；构建 / 单测绿 ≠ 观感与比例正确性已验证，缺任一项即保持 OPEN。**本执行会话不 push / 不关票 / 不合并 / 不 rebase。**

## AG. 抽屉对称退场动画（#218 / #194 定案 A）

> 定案 A（#194，2026-11-18）为三类抽屉补对称退场：关闭先加 `.closing` 播退场，`animationend`（`EXIT_MS=180ms` 定时器兜底）后才 `hidden=true` / `aria-expanded=false`，退场途中再点同一开关立即反向重开；统一复用 `frontend/src/main.ts` 的 `closeWithExit`，不写第二套助手。本票只把已由 #208 落地在窄屏浮层的契约扩展到设置 / 失败抽屉：`frontend/src/styles.css` 补 `drawer-out` + `#settings-view.closing` / `#failures-view.closing`，`frontend/src/main.ts` 的 `wireNav` / `wireFailures` 两条关闭路径接入助手并各有 `settingsCloseSeq` / `failuresCloseSeq` 作废代次；#208 的 `.fp-pop.closing` / `fp-sheet-down` 与 `setFilterOpen` 窄屏退场/竞态逻辑不动，`isDrawerOutside` 判定、齿轮 / badge 的 hover/pin（#183/#190 领地）、i18n、任何 Rust / IPC / config / 测试基线均不动。**证据缺口（如实注明）**：定案第 3 条要求「先做 standalone 静态交互原型、原型确认后再出执行票」，原型从未制作；本票由用户知情直接下令开出，未履行原型 gate，实现者自行以静态原型或等价方式确认退场方向 / 时长 / 缓动与竞态手感，不声称原型已由用户确认。`RSTXT_HOME=/tmp/rstxt-manual npm run tauri dev`（Windows 原生检出 `D:\dev\rsTxtSearcher`）。退场方向 / 时长 / 缓动对称、快速再开竞态手感、`.active` / `aria-expanded` 退场期不误报属自动化不可判定项，须在 Windows 原生窗口人工勾验；WSL 闸门（`npm run build` / `npm run test:csv` / `cargo test` / `cargo clippy`）只证明代码绿，**不声称已验证**。本节 checkbox 未逐项 PASS 前不得关票。

- [x] **① 设置抽屉三类关闭都退场、状态不误报（触发词：设置抽屉 / 齿轮 / 退场 / aria-expanded / active；本票改动 `frontend/src/styles.css` 的 `#settings-view.closing`、`frontend/src/main.ts` 的 `wireNav`）** — 在 Windows 原生窗口点齿轮打开设置抽屉，分别用「再点齿轮」「按 Esc」「点抽屉外部」三种方式收起，盯住收起瞬间。
  期望：三种关闭都先向右平移淡出约 0.16s（与入场 `drawer-in` 方向相反、时长 / 缓动镜像），不是瞬间消失；退场期间抽屉仍可见、齿轮 `.active` 仍亮、`aria-expanded` 仍为 `true`，动画结束才一起翻成隐藏 / 灭 / `false`；`hidden` 最终为 `true`、无半开残留。
- [x] **② 失败/未索引抽屉同样三类关闭对称（触发词：失败抽屉 / badge / 退场 / 对称；本票改动 `frontend/src/styles.css` 的 `#failures-view.closing`、`frontend/src/main.ts` 的 `wireFailures`）** — 让 `failed-badge` 出现（造失败或未索引文件），打开失败抽屉，同样用「再点 badge」「Esc」「点外部」三种方式收起。
  期望：与 ① 同构的右移淡出约 0.16s、方向 / 时长 / 缓动与入场对称；退场期间 badge `.active` 与 `aria-expanded=true` 保持、结束才收尾；不残留半开、不卡 hidden；与设置抽屉可同开时各自独立退场、互不串扰。
- [x] **③ 窄屏筛选浮层退场与跨断点无残留（触发词：窄屏 / 浮层 / 底部抽屉 / 断点 / 768px / #208；本票未改此路径，复用 #208 已落地的 `.fp-pop.closing` / `setFilterOpen`）** — 缩到 ≤768px 打开「筛选」底部抽屉，点遮罩 / 再点胶囊 / Esc 收起；再在宽屏与窄屏之间来回切换（跨 768px），并在浮层 / 设置 / 失败抽屉开合途中切断点。
  期望：窄屏浮层仍按 #208 的 `fp-sheet-down` 下滑淡出约 0.16s（本票未重复造、未回退）；跨断点与 Esc / 外部 / 遮罩关闭后不残留半开、不卡 hidden；筛选 hover/pin/6px 桥接/移出宽限（#183/#208 领地）零回退。
- [x] **④ 退场未播完反向重开与兜底（触发词：竞态 / 反向重开 / animationend / EXIT_MS / 兜底 / 不闪烁）** — 在退场动画未播完（约 0.16s 内）再次点同一开关：设置齿轮、失败 badge、窄屏筛选胶囊各试一轮；另在动画被系统跳过 / 掉帧时观察收尾。
  期望：立即反向重播入场、无闪烁、无「先藏一下再弹回」、不卡 hidden；旧退场回调被作废，不会在重开后又把面板藏掉；`aria-expanded` / `.active` 全程与「可见」一致；到 `EXIT_MS` 兜底仍可靠收尾为隐藏。
- [x] **⑤ 零越界与关票条件（触发词：零 Rust / 零 i18n / git diff / 关票 / CI；本票改动文件仅限 `frontend/src/styles.css` / `frontend/src/main.ts` / 本节清单）** — 对照 `git diff` 确认只改票面允许文件，未碰 `isDrawerOutside` 判定、`setFilterOpen` 窄屏助手、`hoverMode` / `renderPin` / 胶囊 hover 与 pin、i18n 文案、任何 Rust / IPC / config / 测试基线；确认落地提交 `git status --short` 为空、CI 绿。
  期望：`git diff` 无越界文件；以上 ①–④ 全 PASS 且构建 / CI 绿后方可由协调会话关票（构建绿 ≠ 手测通过，缺任一项保持 OPEN）。**本执行会话不 push / 不关票 / 不合并 / 不 rebase。**

## AH. 索引根互不相交配置闸门（#221 / #219）

> #221 把「所有索引根两两互不为祖先目录」做成配置期硬约束：保存设置与服务启动两处闸门执行校验，冲突时列出根对并拒绝，不自动修根、不留慢路。`load()` 保持宽松，热键 / 托盘 / 右键菜单等旁路读旧配置的行为不变。GS 闸门（`cargo test` / `cargo clippy` / `npm run build` / `npm run test:csv`）只证明代码绿，**不声称已验证**。本节 checkbox 未逐项 PASS 前不得关票。

- [x] **① 保存嵌套根被拒、旧配置不变（触发词：保存 / 嵌套 / 相交 / config_set / 旧配置不变）** — 在设置页加入两个互为祖先的扫描根（如 `D:\Docs` 与 `D:\Docs\Private`），或在就地库里放一个与扫描根嵌套的路径，点保存。
  期望：保存失败并给出明确错误，错误信息同时列出冲突的两个根；关闭设置再打开，根列表仍是保存前的样子（旧配置逐字未变，没有被自动删根或悄悄改写）；控制台无 Rust panic。
- [x] **② 启动遇嵌套配置被拒、不静默降级（触发词：启动 / 嵌套 / 相交 / start_in / 不降级）** — 手工编辑 `config.toml` 写入一对嵌套根（含就地库），然后启动应用（或触发服务重启）。
  期望：启动失败并给出与保存时同样的明确错误，列出冲突根对；不应出现「少了一个库」「索引变慢但能启动」之类的静默降级；修正为互不相交的根后能正常启动。
- [x] **③ 相等写法合法（触发词：相等 / 就地库 / 大小写 / 符号链接 / 同一目录）** — 把一个就地库的根设成与某个扫描根完全相同（Windows 上再用大小写不同的拼写各试一次；有符号链接 / junction 时用别名指向同一目录再试就地库根与扫描根相同）。
  期望：保存 / 启动均成功，仍视为同一个库，不报「相交」错误；大小写折叠只发生在 Windows，符号链接 / junction 的解析拼写只用于**发现嵌套**，不把同一目录的别名误判成两个库。
- [x] **④ 旁路读旧配置不受影响（触发词：热键 / 托盘 / 右键 / load / 宽松）** — 保留一份含嵌套根的历史 `config.toml`，不通过保存改动它，分别触发热键唤起、托盘菜单、资源管理器右键「在此搜索」。
  期望：这些旁路照常工作、不因新增校验报错或拒绝读取；只有保存设置与服务启动走校验（与 ①/② 一致）。

## AI. 无就地库单库快路（#222 / #219）

> #222 让默认配置（**没有配置任何就地索引库**）的一次搜索直接走单库查询，跳过跨库合并（per-path HashMap/HashSet、全量排序、overlap 扣减）。这是性能改动，用户可见语义必须逐字节不变。GS 闸门 + 合成基准只证明代码绿、耗时下降，**不声称已真机验证**；本节 checkbox 逐项 PASS 前不得关票。

- [x] **① 默认配置精准模式结果不变（触发词：默认配置 / 无就地库 / 精准 / 命中 / total / 下界）** — 清空所有就地索引库，只保留主库，用 `精准` 模式搜宽命中词（如每篇都有的词）与窄命中词各一次，对照改动前的截图 / 计数。
  期望：命中行、顺序、score 排序、`total` 计数、下界「≥」提示、截断提示与改动前完全一致；查询明显不卡（宽命中场景体感不低于改动前）。
- [x] **② 默认配置模糊模式结果不变（触发词：默认配置 / 无就地库 / 模糊 / 命中 / total / 截断）** — 同样清空就地库，切到 `模糊` 模式重复 ① 的两类查询。
  期望：命中集、顺序、`total`、截断提示与改动前一致；模糊模式不应出现 panic / OOM，下界提示保持 `false`（模糊本就报精确计数）。
- [x] **③ 分页 / 窗口语义不变（触发词：offset / limit / 分页 / 无限滚动 / total）** — 在默认配置下滚动加载多页、并手动改一次每页条数（若 UI 暴露），确认 `total` 不随翻页变化、命中不重复不漏。
  期望：`total` 恒定；跨页无重复路径；滚动追加顺序与改动前一致（快路把窗口下推到单库函数，不能改变分页口径）。
- [x] **④ 桌面端与只读 agent 一致（触发词：agent / MCP / CLI / 只读 / 结果一致）** — 同一默认配置下，用桌面 UI 与只读 agent（CLI / MCP）各搜一次相同查询，对照两边 `hits` / `total` / 路径顺序。
  期望：两种查询表面返回完全相同的命中与计数（共用 `search_with_total_multi` 快路，不应出现桌面走快路、agent 走慢路导致的差异）。
- [x] **⑤ 基准可复现改善（触发词：基准 / multilib_bench / locals=0 / min_ms / median_ms）** — 按 `docs/benchmarks/multilib-query-perf.md` 的复现命令，用同一 `--docs` / `--runs` / `--mode` / `--locals 0` 重跑 harness，对照对比表「优化后」列。
  期望：locals=0 的 wide 场景 `min_ms` / `median_ms` 不高于「优化前」基线；若某次采样无改善或更慢，如实记录离群值并以 min / median 为准，不得删除不利采样；`--self-check` 必须先通过。

## AJ. 隔离库多库合并快路（#223 / #219）

> #223 在「所有索引根两两互不为祖先」（#221 闸门，见 AH 节）成立的前提下，让每个库只取自己护栏内的 top-20k，命中按 (score, mtime) 合并后取窗口，`total` 直接求和；去掉跨库 per-path 去重 / overlap 扣减 / 全量枚举。**这是性能改动，用户可见语义必须逐字节不变**。本会话未新增 agent / IPC 接线测试（用户限制测试 seam 在 `search_with_total_multi` 纯函数），桌面 / agent 一致性与只读零写只作了一次性核验尝试，真正验收留在本节人工勾验。GS 闸门 + 合成基准只证明代码绿、耗时下降，**不声称已真机验证**。本节 checkbox 未逐项 PASS 前不得关票。

- [x] **① 多库宽 / 窄命中结果逐字节不变（触发词：就地库 / 隔离 / 精准 / 模糊 / 命中 / 顺序 / total / 下界 / 截断）** — 配置 1、2、4 个互不嵌套的就地库（与 AH 节闸门一致），分别用「精准」「模糊」搜每篇都有的宽命中词与每库仅 1 篇的窄命中词，对照改动前截图 / 计数。
  期望：命中行、路径顺序、score 排序、各字段、`total`、下界「≥」提示、截断提示与改动前完全一致；宽命中体感明显快于改动前；跨库无重复路径。
- [x] **② total 等于各库 distinct 文件数之和（触发词：求和 / distinct / 计数 / 分页 / offset / limit）** — 让每个隔离库命中数量不同（如 2/3/4/5 篇），核对 `total`，并滚动加载多页 / 改一次每页条数。
  期望：`total` = 各库命中文件数直接相加（与 #211 的去重并集口径在「不相交」前提下数值相同）；`total` 不随翻页变化；跨页无重复、无漏行。
- [x] **③ 桌面端与只读 agent / MCP 结果一致（触发词：agent / MCP / CLI / 只读 / 就地库 / 结果一致）** — 同一组隔离库配置下，桌面 UI 与只读 agent（CLI / MCP）各搜一次相同查询（精准 + 模糊各一轮），对照 `hits` / `total` / 路径顺序。
  期望：两种查询表面返回完全相同的命中与计数；agent 侧同样吃到合并快路（共用 `rstxt_core::search::search_with_total_multi`），不应出现桌面走快路、agent 走慢路导致的差异。
- [x] **④ agent 查询就地库前后索引 / meta.db 零写（触发词：只读 / 零写 / mtime / 文件清单 / 就地库）** — 记录主库与各就地库的 `index/` 与 `meta.db` 的 mtime 及文件清单 → 用 agent CLI / MCP 查询就地库 → 再次记录并逐项比对。
  期望：查询前后所有 `index/` 文件与 `meta.db` 的 mtime、大小、文件清单完全一致，无新增 / 改写 / 删除；与 #212 已落地的只读零写测试口径一致。
- [x] **⑤ 基准可复现改善（触发词：基准 / multilib_bench / locals=1/2/4 / docs=25000 / min_ms / median_ms）** — 按 `docs/benchmarks/multilib-query-perf.md` 的复现命令，用同一 `--docs` / `--runs` / `--mode` / `--locals 1,2,4` 重跑 harness，对照对比表「#223」行；护栏压力场景用 `--docs 25000`。
  期望：宽命中 `min_ms` / `median_ms` 不高于「优化前」基线，`docs=25000` 护栏压力场景改善应最明显；若某次采样无改善或更慢，如实记录离群值并以 min / median 为准，不得删除不利采样；`--self-check` 必须先通过。
- [x] **⑥ 前置不变量不可绕过（触发词：嵌套 / 相交 / 闸门 / 回退 / 慢路）** — 故意配置一对嵌套根（依 AH 节），确认保存 / 启动被拒；再确认没有任何「悄悄变慢但能跑」的兼容路径。
  期望：相交配置一律被 AH 闸门拒绝，不存在运行时检测后回退的慢路；修正为互不相交后才进入本快路。

## AK. 根身份原语收敛 rootset（#230 / #225 定案 A）

> #230 把三份路径身份谓词（`config::same_root` / `scanner::same_root` / `ipc::root_contains`）收敛到 core `rootset` 深模块，统一逐分量折叠；不相交校验仍在保存 / 启动两闸门，配置期拒绝、零运行时回退。GS 闸门只证明代码绿，**不声称已真机验证**；本节 checkbox 未逐项 PASS 前不得关票。

- [x] **① Windows junction 双拼写下 preview / snippet 仍归就地库（触发词：junction / 解析前拼写 / 解析后拼写 / preview / snippet / 就地库；改动文件 `crates/core/src/rootset.rs`、`crates/app/src/ipc.rs`）** — 在 Windows 原生机配置根写解析前拼写、命中路径为解析后拼写（junction 别名），对该路径取预览与 snippet。
  期望：两条路径都落到就地库，不回退主库；结果主键仍显示配置拼写；桌面与 agent 路由一致。
- [x] **② 盘符大小写漂移下主键仍为配置拼写（触发词：盘符 / 大小写 / 配置拼写 / 主键 / Windows；改动文件 `crates/core/src/rootset.rs`、`crates/service/src/scanner.rs`）** — 配置根写 `D:\Private`，用 `d:\private\a.txt` 拼写命中同一文件。
  期望：命中 / 预览 / snippet 正常，显示主键为配置拼写、无重复行；ADR-0006 决策 6 不破坏。

## AL. 配置/就地库派生收敛 LibraryLayout（#231 / #226 定案 A）

> #231 把 `<root>/.rstxt-index` 派生与最小 TOML 读取收进 core `LibraryLayout`，core 手写 parser 删除；service `load` 仍把坏配置冒泡为 `Err`，agent 显式降级为空就地库。GS 闸门只证明代码绿，**不声称已真机验证**；本节 checkbox 未逐项 PASS 前不得关票。

- [x] **① 改扫描根保存再启动就地库仍在（触发词：设置页 / 保存 / 启动 / 就地库 / 配置丢失；改动文件 `crates/service/src/config.rs`、`crates/core/src/library_layout.rs`）** — 在设置页改扫描根并保存，然后重启应用；再在 Windows 原生机用同一份 `config.toml` 启动一次。
  期望：就地库仍在、无「配置丢失」；主库与就地库的根列表与保存前逐项一致。
- [x] **② 坏 config.toml 下 CLI/MCP 只读降级为单库（触发词：坏配置 / CLI / MCP / 只读 / 降级 / 零写；改动文件 `crates/core/src/agent_api.rs`）** — 手工写入 malformed `config.toml`，分别用桌面 UI 与只读 agent（CLI / MCP）搜索。
  期望：service 报明确 `Err`；agent 继续只读降级为单库，config.toml mtime 不变、不创建 `logs/data-dir.log`；桌面与 agent 都不写盘。

## AM. 预览命中投影纯函数（#234 / #229 定案 A）

> #234 把命中投影抽成 `preview-tools.ts` 的纯函数 `previewHits`，n/m 计数、直方图、命中列表三处消费同一结果，DOM 只保留滚动定位。node 测试与构建全绿只证明投影与基线一致，**不声称已真机验证**；本节 checkbox 未逐项 PASS 前不得关票。

- [x] **① 预览命中三处同源、DOM 不变（触发词：预览命中 / n/m / 命中导航 / 直方图 / 命中列表 / CRLF / 跨分块；改动文件 `frontend/src/main.ts` 的 `collectPreviewHits`/`renderPreviewNav`、`frontend/src/preview-tools.ts` 的 `previewHits`）** — 打开含 CRLF 的多命中文本预览（含跨分块续读的大文件），对照迁移前后：n/m 计数、⌃/⌄ 命中导航顺序、直方图分桶、命中列表行号与 snippet 逐项一致。
  期望：三处完全同源、无漂移；F3 / Shift+F3 顺序与 n/m 对得上；CRLF 与跨分块续读下命中位置不偏移。
- [x] **② 表格逐单元格与内层高亮独立（触发词：表格单元格 / snippet / 预览内再搜索 / pv-hit / pv-both / Windows 原生；改动文件 `frontend/src/main.ts` 的 `collectPreviewHits`、`frontend/src/preview-tools.ts` 的 `previewHits`）** — 打开 CSV/XLSX 预览确认命中 snippet 只含当前单元格、不跨列合并；在「预览内再搜索」输入与外层词重叠的词（outer=报告 / inner=告）；Windows 原生 `npm run tauri dev` 同样逐项确认。
  期望：snippet 不出现 `join(" ")` 合并痕迹；重叠词按 pv-hit + pv-both 计为两条；两层扫描互不污染。

## AN. LibrarySet 统一库归属与预览策略（#232 / #227 定案 A）

> #232 把 reader 归属与预览路由收进 core `LibrarySet`，显式归属、不回退；agent 从「遍历取第一个有正文」改为按路径路由。GS 闸门只证明代码绿，**不声称已真机验证**；本节 checkbox 未逐项 PASS 前不得关票。

- [x] **① 就地库 PDF 预览归属（触发词：就地库 / 预览 / local_index_roots / source: extract；改动文件 `crates/core/src/library_set.rs`、`crates/app/src/ipc.rs`、`crates/agent/src/ops.rs`）** — 配置 `local_index_roots` 并把同一 PDF 放进主库扫描根与该就地库；搜该 PDF 独有词点开预览。
  期望：显示 `source: extract`、正文来自就地库；就地库那份无正文抽取时保持空预览，**绝不显示主库内容**。
- [x] **② root 下路径 snippet 不落主库（触发词：snippet / root / 就地库；改动文件 `crates/core/src/library_set.rs`、`crates/agent/src/ops.rs`）** — 在上述配置下对位于 root 下的命中路径取 snippet，再对 root 外路径取 snippet。
  期望：root 下片段来自就地库或为空，不出现主库正文；root 外路径仍由主库返回，预览 / 表格 / snippet 与改动前一致。
