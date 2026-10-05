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
- [ ] **PDF 去静默截断 + 失败可见（#51）** — 生成大文件并加入扫描目录：`python3 scripts/generate-pdf-fixtures.py --stress /tmp/rstxt-stress --pages 1000`（产出 `stress_latin.pdf`≈2.3M 字符 / `stress_cjk.pdf`≈80 万汉字）；再单独放一个坏掉的 `.pdf`（内容写成 `not a pdf at all`）。
  期望：① 拉丁大文件**末尾**的 `tail marker on the final page` 能被搜到（不再被 2M 截断）；② 中文大文件末尾的 `尾部标记在最后一页` 能搜到、中文无乱码；③ 坏 PDF 搜不到，扫描进度 `files_failed` 计 1，且 `<数据目录>/logs/scan-failures.log` 有一行含该路径与原因；④ 坏 PDF 在失败面板（#41）里能查到、meta.db 里 `status=failed` ——「可被找到为已拒绝」，不是静默消失。
- [ ] **csv/tsv 进索引（#53 派发收敛顺带）** — 往扫描目录放 `a.csv`（UTF-8 含中文）、`b.csv`（GBK 编码含中文）、`c.tsv`、`d.xlsx`，全量扫描后搜 csv/tsv 里的正文词。
  期望：① `a.csv`/`c.tsv` 正文**能搜到**（此前 csv/tsv 文件名都不进索引）；② GBK 的 `b.csv` 中文**无乱码、可搜**（与 `.txt` 同一条解码管线）；③ `d.xlsx` 仍走表格抽取路径、两路结果都对；④ 一个无扩展名的非特殊名文本文件（如 `/tmp/foo`）**不进索引**（`other` → 无抽取路径）。
- [x] **旧 schema 崩溃修复（下拉切换即崩的根因）** — 重启一次 dev 应用后：搜词、切「类目/时间」下拉、设置里改 间隔/主题/语言 并保存。
  期望：① 全程应用不整体崩溃（根因 = 磁盘旧 schema 与代码字段序号漂移，搜索时 `get_field_entry` 越界 abort；已在真实 `~/.rstxt` 上验证过一次：`logs/startup.log` 有 `index schema mismatch: 8 fields on disk, 10 expected…` 且索引已全量重建）；② 重建后**再次启动 `startup.log` 不再新增行**（匹配 schema 严格 no-op）；③ 各下拉切换即时生效、无崩溃。注意：新建临时 `RSTXT_HOME` 不会触发擦除路径（新目录 schema 总是匹配），旧 schema 场景由真实数据 + `ensure_index_schema` 单测覆盖。
- [x] **空查询不发搜索（类型下拉不再「凭空出结果」）** — 清空搜索框（或从未输入）：切 类型/时间 下拉、输入目录前缀、点表头排序、切 模糊/精准。
  期望：① 表格保持空态「输入关键词开始搜索…」，**不出现任何结果行**（此前过滤被当成正向查询：空查询 + 过滤 → 后端返回整类文件）；② 输入关键词后过滤正常收窄（类目只列该类）；③ 清空关键词的瞬间旧结果立即消失、反馈行无残留。

## B. 正在开发，合并后按此复测

- [ ] **过滤与设置（#34）** — 后端过滤逻辑已自动化（#67），**只剩「跟随系统」主题需手测**：设置页把主题切到「跟随系统」，再在 macOS 系统设置里切深色/浅色外观。
  期望：跟随系统主题时切换 macOS 深/浅色 UI 实时跟随、无需重启应用。

  已由 cargo 测试覆盖（不再手测，#67）：
  - ① 时间档位按**本地时区**切日界 — `crates/core/tests/time_filter.rs`：`time_filter_day_boundary_is_local_midnight_not_utc`（断言日界随非 UTC 时区偏移，不是 UTC 午夜）、`time_filter_today_preset_keeps_exactly_the_local_day`、`time_filter_yesterday_preset_is_a_closed_local_day`、`time_filter_60d_preset_is_a_rolling_window_with_open_upper_end`、`time_filter_all_preset_applies_no_mtime_bound_at_all`、`time_filter_bounds_are_inclusive_at_both_ends`；档位→mtime 区间的映射（缺边界张开到 i64::MAX/MIN，两端闭区间）— `crates/app/src/ipc.rs::time_filter_preset_bounds_map_to_inclusive_mtime_range`。
  - ② skip_hidden 关闭后隐藏目录内容进入索引、重扫一致 — `crates/service/tests/hidden_files.rs`：`skip_hidden_on_prunes_hidden_directories_from_hits_and_registry`、`skip_hidden_off_admits_hidden_dir_contents_and_rescan_stays_identical`（含二次重扫 hits/registry 完全一致）、`skip_hidden_off_admits_a_hidden_nested_file_inside_a_visible_dir`。

  ⚠️ 与手测期望不符、已另开 bug 票（不随本项手测结论）：**「本周」档位实现是 `60d` 滚动窗口**（UI/票面写的本周，见 #80），根级 `.dotfile` **不受 skip_hidden 影响**（该开关只剪枝隐藏目录，见 #81 与 `hidden_root_dotfile_is_indexed_regardless_of_the_flag_known_divergence`）。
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