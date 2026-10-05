# 手测清单（manual test checklist）

> 用法：勾选框逐项手测；每项写清「怎么测」和「期望」。测到问题 → 在 map #25 下新开 bug 票（标题格式：`手测 bug：<现象>`），不要在旧票里追记。
> 环境准备：`RSTXT_HOME=/tmp/rstxt-manual npm run tauri dev`（**用临时数据目录**，别污染真实 `~/.rstxt/`）；
> 语料在 `fixtures/corpus/`（PDF 用 `scripts/generate-pdf-fixtures.py` 重新生成，生成器不要放进语料目录）。

最后更新：2026-10-06

## A. 已合入 main，待手测

- [ ] **排序下推（#36）** — 表头点「修改时间」两次看升/降序切换；「大小」同理；第三次点回相关度。结果 > 2000 条时滚到底再翻页排序仍全结果集生效。
  期望：排序作用于**全部命中**而非当前页；默认序 = 相关度主 + mtime 次（同分按新→旧）。
- [ ] **预览高亮语义（#38）** — 分别用 精准/模糊/语法 三种模式搜同一个词，看预览与结果摘要里 `<mark>` 高亮的词。
  期望：语法模式下 `ext:md`、`!旧版`、`&|() ` 这些**不高亮**；引号短语整体高亮；模糊模式按 n-gram 高亮。
- [ ] **预览杂项修复（#39）** — 打开一个 >50KB 的文件看预览顶部；打开一个不可读/空文件。
  期望：前者出现截断提示（previewTruncated），后者显示「无法读取文件内容」而不是「无结果」。
- [ ] **数据目录改址（#37）** — 设置页把数据目录改到 `/tmp/rstxt-manual2` → 应用提示需重启 → 重启 → 搜索。
  期望：① `~/.rstxt-location` 出现且内容为 `current=/tmp/rstxt-manual2`；② 重启后索引在新目录重建、能搜到；③ 旧目录**不被自动删除**；④ 把指针文件改坏（写入垃圾）再启动 → 回退到可用目录且 `<数据目录>/logs/data-dir.log` 有记录；⑤ 设置页文案与实际行为一致。
- [ ] **PDF CJK 回归（Step 5.5 历史项，改址后重测）** — 打开 `fixtures/corpus/pdf/` 里的中文 PDF 搜正文词。
  期望：中文可搜、预览不乱码（改址重建索引后仍正常）。
- [ ] **语法模式定型（#48）** — 模式切换到「语法」；输入 `&&`、`||`、`！全角` 算符；点正则按钮；故意输一个语法错（`"未闭合`）。
  期望：全角算符等价于半角；语法错误在查询反馈行给出可读提示（后端 code 如 `parse:unterminated_quote` 已映射成中文）；正则按钮 disabled 并提示二期；反馈行在搜索成功后显示短语/模糊的轻提醒。
- [x] **旧目录清理入口（#50 决策 / #52 实现）** — 设置页看「旧数据目录」行：① 点「在访达中显示」→ 访达定位并选中该目录；② 应用内**找不到任何删除旧目录的按钮**（手动核对，别只看文案）；③ 手动把旧目录删掉后重开设置页 → 出现「指针残留（已忽略，可清除）」行，点「清除」→ `~/.rstxt-location` 里只剩 `current=` 一行、`previous=` 消失，且**数据目录路径不变**；④ 旧目录仍在（previous 可达）时不显示残留行。
  期望：① 访达正确高亮旧目录；② 无删除入口（红线）；③ 清除只动 previous 槽位、current 保留、无需重启即生效于下次启动；④ 可达的 previous 是正常兜底能力，不该打扰用户。
- [x] **PDF 去静默截断 + 失败可见（#51）** — **已由 cargo 测试覆盖（#62 落地）**，不再需要手测；样本每次现生成（`python3 scripts/generate-pdf-fixtures.py --stress <临时目录> --pages 1000` → `stress_latin.pdf`≈2.27M 字符 / `stress_cjk.pdf`≈103 万字符），不入库、不进语料目录。
  - `cargo test --offline -p rstxt-parsers stress` → `stress_pdf_past_the_old_character_cap_keeps_its_tail`（字符数越过旧 2M 上限，末尾 `tail marker on the final page` / 倒数第二行 / page 950 那行都完整，`truncated=false`）、`stress_cjk_pdf_decodes_its_tail_without_mojibake`（`尾部标记在最后一页` / `倒数第二行的标记` / `第500页第20行…` 解码正确、零 U+FFFD；对拍基准 = poppler `pdftotext`，1,027,529 字符、两个标记都在）。
  - `cargo test --offline -p rstxt-service --test pdf_stress` → `stress_pdf_tails_are_searchable_and_a_broken_pdf_is_visible_as_a_failure`：两个大 PDF + 一个内容为 `not a pdf at all` 的坏 `.pdf` 放同一目录，一次扫描里断言 ① 末尾标记（`final` / `second` / `尾部标记在最后一页` / `倒数第二行的标记` / `压力测试内容`）经索引**都能搜到**；② `files_seen=3`、`files_indexed=2`、`files_failed=1`；③ 坏 PDF 搜不到、`scan-failures.log` 有一行含路径与 `parse:` 原因、meta.db 该行 `status=failed` 且带 `fail_detail`、`list_failed()` 只此一条。
  - 反向验证（做过一次，可信度依据）：把 `crates/parsers/src/pdf.rs` 临时改回「静默 2M 截断」后，parser 层与 service 层两条测试都会失败；改回即绿。
- [ ] **PDF 失败可见（#51 的纯 UI 残留）** — 沿用上面那批样本（`/tmp/rstxt-stress` 里的两个大 PDF + 一个坏 `.pdf`）手动扫描一次（`RSTXT_HOME=/tmp/rstxt-manual npm run tauri dev`）。
  期望：① 扫描进度里能看到「失败 1」这类汇总（不是静默跳过）；② 失败面板（#41）里查得到坏 PDF 的路径与原因；（meta.db `status=failed` 这一层已自动化，可跳）
- [ ] **csv/tsv 进索引（#53 派发收敛顺带）** — 往扫描目录放 `a.csv`（UTF-8 含中文）、`b.csv`（GBK 编码含中文）、`c.tsv`、`d.xlsx`，全量扫描后搜 csv/tsv 里的正文词。
  期望：① `a.csv`/`c.tsv` 正文**能搜到**（此前 csv/tsv 文件名都不进索引）；② GBK 的 `b.csv` 中文**无乱码、可搜**（与 `.txt` 同一条解码管线）；③ `d.xlsx` 仍走表格抽取路径、两路结果都对；④ 一个无扩展名的非特殊名文本文件（如 `/tmp/foo`）**不进索引**（`other` → 无抽取路径）。
- [x] **旧 schema 崩溃修复（下拉切换即崩的根因）** — 重启一次 dev 应用后：搜词、切「类目/时间」下拉、设置里改 间隔/主题/语言 并保存。
  期望：① 全程应用不整体崩溃（根因 = 磁盘旧 schema 与代码字段序号漂移，搜索时 `get_field_entry` 越界 abort；已在真实 `~/.rstxt` 上验证过一次：`logs/startup.log` 有 `index schema mismatch: 8 fields on disk, 10 expected…` 且索引已全量重建）；② 重建后**再次启动 `startup.log` 不再新增行**（匹配 schema 严格 no-op）；③ 各下拉切换即时生效、无崩溃。注意：新建临时 `RSTXT_HOME` 不会触发擦除路径（新目录 schema 总是匹配），旧 schema 场景由真实数据 + `ensure_index_schema` 单测覆盖。
- [x] **空查询不发搜索（类型下拉不再「凭空出结果」）** — 清空搜索框（或从未输入）：切 类型/时间 下拉、输入目录前缀、点表头排序、切 模糊/精准。
  期望：① 表格保持空态「输入关键词开始搜索…」，**不出现任何结果行**（此前过滤被当成正向查询：空查询 + 过滤 → 后端返回整类文件）；② 输入关键词后过滤正常收窄（类目只列该类）；③ 清空关键词的瞬间旧结果立即消失、反馈行无残留。

## B. 正在开发，合并后按此复测

- [ ] **过滤与设置（#34）** — 4 档时间过滤（今天/昨天/本周/全部，按本地时区）；主题切「跟随系统」；隐藏文件开关。
  期望：时间档位按**本地时区**切日界；跟随系统主题时切换 macOS 深/浅色 UI 实时跟随；skip_hidden 关闭后 `.dotfile` 从结果消失、重扫后一致。
- [ ] **悬停片段弹层（#40）** — 鼠标停在结果行上不动约 2 秒。
  期望：弹出片段摘要；移开即消失；不遮挡点击（单击仍打开预览、双击仍打开文件）。
- [ ] **office 抽取链（#41→#46）** — 放入 docx/pptx/xlsx（含 CJK、含多 sheet/多页）后全量扫描并搜索正文。
  期望：能搜到正文；超限文件**失败上报**而不是静默丢弃；百万行 xlsx 不卡死（有闸门）。
- [ ] **排除规则块折叠（#57）** — 设置页看「排除规则」块：默认态应折叠；点整行标题展开/收起；展开后在两个 textarea（目录名/文件名模式）改值，再收起点「保存设置」；保存后重开设置页。
  期望：① 默认只见标题行 + `跳过隐藏文件` 复选框（留一级），两个 textarea 连 label 收进去；chevron ▸ 向右、悬停标题行有视觉反馈、h2 `aria-expanded=false`；② 展开/收起瞬时切换无动画，chevron 变 ▾、`aria-expanded=true`，整行（含键盘 Enter/Space 聚焦时）可点；③ 折叠态点保存：先前展开时的修改照常写入 config.toml（textarea 留在 DOM，保存链路零改动）；④ 保存成功重建后回到默认折叠态（不持久化）；⑤ Esc 仍关设置页，改址向导/立即扫描/主题语言保存生效等现有交互回归正常。

## C. 待办（暂缓，等条件）

- [ ] UI 截图审计轮（等本清单 A/B 全绿后再排）
- [ ] 性能基准：1 万文件首屏 <1s、增量增删改正确性（测试数据够了再开票）

## D. 手测环境注意事项

- 改址相关测试务必带 `RSTXT_HOME` 起进程，避免写到真实数据目录。
- 生成器/脚本放 `scripts/`，**不要**丢进 `fixtures/corpus/`（会被索引搜到，污染结果）。
- vendor 相关改动后跑一次 AGENTS.md 的自检：`comm -23 <(find vendor -type f|sort) <(git ls-files vendor|sort)` 应无输出。