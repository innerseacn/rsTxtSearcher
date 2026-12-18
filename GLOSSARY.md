# GLOSSARY.md — rsTxtSearcher 领域词汇表

> 单一上下文仓库（无多 app 切分）。术语在每次领域决策敲定时随手追加；ADR 只在"难逆转 + 反直觉 + 真权衡"三条同时满足时另立（见 `docs/agents/domain.md`）。
> 现行锁定决策的原始措辞在 `PLAN.md`（历史方案文档，阶段状态以 `AGENTS.md` 为准），本文件不复述架构，只定义**术语语义**。

## 索引（Step 2）

**文件（Document）**
索引的最小单元 = 磁盘上的一个**可抽取文件**——文本/代码文件，或 PDF 这样的容器格式；**不等于"文本文件"**（PDF 的字节不是文本，本期起此定义必须容纳它）。注册表行与 Tantivy 文档以 `path` 为唯一键一一对应；文件变更/删除通过 path 术语（Term）原地替换或删除。

**注册表（Registry / meta.db）**
`~/.rstxt/meta.db`（rusqlite）的 `files` 表：path(主键)、ext、category、mtime_i64、size、indexed_at。职责 = 增量扫描的比对基准（mtime+size 即变更判据，v1 不做内容哈希）。schema 版本用 `PRAGMA user_version` 迁移。

**索引（Index）**
`~/.rstxt/index` 的 Tantivy 索引。10 字段（#42 起）：`path`(raw,索引+存储+fast，供删除/替换与分片归组)、`name`(jieba,存储)、`ext`/`category`(raw)、`mtime_i64`/`size`(索引+fast)、`shard`(文件内分片序号)/`label`(分片标签)、`content`(jieba,存储)、`content_fuzzy`(ngram,只索引不存储)。

**Schema 兼容预检（DerivedPair::repair_all，三类稳定码）**
字段句柄按**序号**解析（序号取自编译期 `build_schema()`），磁盘 `meta.json` 携带的是**写入时**的 schema；两者漂移（#42 插入 `shard`/`label`，`content` 从序号 6 变 8）会让搜索在 `Schema::get_field_entry` 越界 panic——同步 Tauri 命令在主线程，整个应用直接 abort（2026-10-05 崩溃报告：`SnippetGenerator::create` → `tokenizer_for_field`）。故任何 `index/` 或 `meta.db` 打开之前必须过 `schema::DerivedPair::repair_all` 预检（三处入口：`setup_state`、`Service::start_in`、`build_local_index`；#259 起返回 `Repair { code, dir, message }` 清单，码为 `no-index-stale-baseline` / `schema-drift` / `empty-index-stale-baseline`）：不一致 → **同时**擦掉 `index/` + `meta.db`（注册表是增量扫描基准，留着旧基准则新索引永不重建），由启动全量扫描重建（ADR-0002：派生数据可丢，config.toml 不动），重建原因写 `<数据目录>/logs/startup.log`；一致 → 严格 no-op（`meta.json` 经 tantivy 序列化往返必须相等，否则每次启动都重建）。

**正文存储（Q1a 决策；2026-10 预览回源修订见 ADR-0004）**
PLAN 中 "external content 模式" 一词歧义，经 grill 定为：**正文副本存进 Tantivy store**。票 #89 起副本角色收敛为 **预览回退快照 + snippet 数据源**：文本类预览默认回源磁盘原文（分块读，ADR-0004），副本只在磁盘不可读/非 UTF-8 时顶上；容器格式（pdf/docx/…）与 snippet 仍只读索引副本。

**精准模式（Precise）**
每个原子按**字面量子串包含**匹配：原始文本包含查询子串即命中，两侧大小写折叠后比较——`aaa` 命中 `bbbaaaccc`，`京天` 命中 `北京天安门`（2026-10 定案，取代原「jieba 全词 AND」：token 相等既不子串、也不保序连续，与「精准」名实不符）。语法层不变（语法与模式解耦）：空格并列 = 多个字面量各自包含的 AND，**per-file 作用域**（各原子只需在同一文件各自出现，不要求同行）；`"引号短语"` = **一个连续字面量子串**（空格/标点原样保留、原文须连续出现——PhraseQuery 退役）；`& | ! ()` 照旧。name 字段两模式统一按字面量匹配（`aaa` 命中 `xaaaay.txt`），content/name 仍为 Should。**实现接缝**：Tantivy 无正文/name 子串检索，精确路径 = ngram 候选召回（`content_fuzzy` + 新加 `name_fuzzy`，子串存在 ⇒ 全部 1/2-gram 存在，召回完备）→ 逐候选回读存储正文/name 做 `contains`（大小写折叠比较）。候选集普遍大于真命中（查「搜索」召回所有含「搜」「索」二字的文件），全量验证对罕见字面量 ≈ 近乎全库扫描，故设**验证预算 20,000 候选分片**（与 SEARCH_GUARD 同数量级常量）：耗尽即返回——已验证命中照常展示，`total` 降级为**下界**（「≥ N」，计数行明示「结果过多，请细化查询」，延续 #70 绝不静默原则）；预算未耗尽则计数照旧精确。jieba 字段保留但退出精准查询（仅供 snippet 片段择优评分与 #33 预留的「正则」策略）。`name_fuzzy` 是 schema 变更 → 首启 `DerivedPair::repair_all` 擦除重建（ADR-0002 机制，无需迁移代码）。

**模糊模式（Fuzzy）**
`content_fuzzy` 字段 ngram(1–2) 索引，查询同样 ngram 化 → **子串/任意位置**匹配（"京的" 命中 "北京的"）。name 字段两模式统一按**字面量**规则匹配（原「name 走精准 jieba」语义随之升级，见「精准模式」；模糊对文件名不再效果打折）。引号短语在模糊模式退化为无序 AND。已知限制：模糊查询的**摘要数据为空**——snippet 空串、highlighted 空区间（高亮词表取自 content 字段术语，模糊查询只产 content_fuzzy 术语，片段无候选），该限制作用于保留备用的后端 snippet 能力（模糊模式取片段恒为空；#29，悬停弹层已随 #86 移除）。

**分词器（Tokenizer）**
- `jieba`：jieba-rs `cut(hmm=true)`，精确成词；LowerCaser 在 filter 阶段生效（**偏移不移动**，token 文本可与原文大小写不同——tokenizer 契约）。`content`/`name` jieba 字段保留但已退出查询路径（2026-10 精准字面量定案，ADR-0003）：仅存 snippet 片段择优评分与 #33 预留策略之用。
- `cjk_ngram`：Tantivy NgramTokenizer(1,2) + LowerCaser（PLAN 原文"内置 cjk tokenizer" 实为此实现）。

**查询语法（Query syntax）**
手写 parser：`&` 与（默认，空格并列同义）、`|` 或、`!` 非、`()` 分组、`"…"` 短语。优先级 `|` < `&`/并列 < `!`。**扩展名不走查询语法**（#72 定案）：`ext:值` 原子已删除，扩展名只走结果筛选器（T6 #73）——单一机制，避免查询串条件与筛选器条件互相矛盾。`export_terms` 随之不再有 ext 词特例：`ext:md` 现在就是普通词（精准 → 字面量原文，模糊 ngram(1–2) → 11 个 gram 后照常导出）。**mtime 范围不走文本语法**（#73 起它也不走后端：见「结果筛选」）。NOT-only 查询带自锚定（tantivy 纯 MustNot 匹配不到任何文档）。**语法与模式无关**（#30 定案）：布尔/短语解析在任何模式下生效，模式只选匹配策略（模糊 ngram / 精准字面量，见「精准模式」与 ADR-0003）；「正则」是预留的第三匹配策略（独立功能票）。算符位的全角 `＆｜！（）` 与 ASCII `& | ! ( )` 等价，`“”` 与 `""` 同为短语定界符（引号内的全角字符保持字面量）。

**查询反馈行（Query feedback line）**
搜索栏下方的一行 `aria-live="polite"` 通道（#30/#48），只承载两类信息：**解析错误**（红色）与**提示**（弱化色，如模糊态输短语提醒短语降级为无序匹配）。解析错误以稳定机器码过 IPC：`parse:unterminated_quote` / `parse:unbalanced_paren` / `parse:unexpected_token:<tok>` / `parse:empty` / `empty_query`（`ParseError::code` / `SearchError::code`），前端 i18n 表映射成中/英句子；**非解析类错误（tantivy/锁/JS 异常）没有机器码，原文上屏**。表格空态只归 `noQuery`/`noResults`，不再被错误文案劫持。

**查询中反馈（Searching feedback）**
提交搜索后等待期间的**遮罩 + spinner**（2026-10 定案）：结果区盖半透明遮罩 + 居中 spinner +「查询中…/Searching…」，旧结果置灰保留在底下（提交制下旧结果属于上一个查询，遮罩已标明它 stale）；**延迟 250ms 才显示**（快查询无感），响应落地立即消失。不占用查询反馈行（#30/#48 契约：该行只载错误/提示）。同步搜索命令走 Tauri sync_threadpool 执行，不阻塞 webview，spinner 动画可行；等待时长上界由验证预算（见「精准模式」）决定。

**过滤（Filter）**
历史词条，**已退役（票 #73 / #68 §5）**。「过滤」曾指后端 `SearchOptions.{mtime, categories, dir}` + IPC `SearchReq.filters` 这一层结构化查询条件。字段条件全部改为**结果筛选**（客户端谓词），这条链路上的一切已删干净：后端不再有 filter-only 查询形态，**空查询一律报 `empty_query`**，UI 侧的空查询守卫（`runSearch` 短路不发 IPC，守 #59「UI 没有浏览模式」）因此在前后端是同一条语义。留此行只为标记「曾有此概念」，新代码不再出现。

**时间档位（Time preset）**
v1 四档：全部时间 / 今天 / 昨天 / 近60天（2026-10-02 #32 定案，替换原 today/7d/30d/365d）。**档位现在是结果筛选的一个维度**（票 #73），锚定语义不变：**日历锚定**（今天/昨天）按**本地时区**切日——昨天是闭区间 `[昨日00:00, 今日00:00)`；**滚动锚定**（近60天）= `now−60d` 起、上界敞开（未来时间的文件仍可见）。口径曾经错在 UTC 切日（北京时间每日 0:00–8:00「今天」错位），已修为本地午夜。档位与自定义起止日期**同时生效时取交集**，不是二选一。

**类目（Category）**
ext → category 映射的 key 集合（Q3 定案，v1 九类）：`text · code · word · sheet · slides · pdf · email · archive · other`。存英文 key，中文标签由 Step 5 UI 映射；图片/电子书等属二期。

**摘要（Snippet）**
命中后从 content 字段截取最佳片段：`fragment()`（片段文本）+ `highlighted()`（片段内字节范围）。**后端能力保留、UI 消费端已移除（票 #86）**：结果行悬停片段弹层（#40/#74：2s 计时器 + 独立命令 `snippet(path, query, mode)` 按需取 + `ipc.ts::snippetCached` 缓存链路）整链从前端删除，前端不再发起任何 `snippet` 请求；后端 `snippet` IPC 命令与 core 生成链路原样保留备用（预留未来详情视图摘要复用）。后端契约不变：`query` 复用 `core::export_terms` 对齐预览词条，mode 沿用当前搜索模式（未知值回退精准）；miss（文件已删/无命中分片）返回空 `text` 而非报错。精准模式的 `export_terms` 导出**字面量原子原文**（前端 `highlight_ranges` 与预览 `gi` 本就是子串扫描，天然对齐）；片段择优仍用 jieba term 评分，**取行**优先选包含查询中某字面量原子的行，找不到退化为整段最佳窗口。core 侧入口 `search.rs::snippet_for_path`（复用 `SnippetGenerator`，多分片文件取 `FileGroup.best_addr` 代表分片）。结果 Hit 仍携带 path/name/ext/category/mtime/size 等存储字段。预览已改回源磁盘（ADR-0004）后，snippet 是唯一仍**纯读索引副本**的正文消费口，不回源、不受预览路径影响。

**数据目录（DataDir）**
`$RSTXT_HOME`（非空时整路径覆盖），否则 `~/.rstxt`；index/、meta.db、logs/、config.toml 都在其下。

**指针层（#31/#37，ADR-0002）**
指针文件 `~/.rstxt-location`（与默认目录同级、位于**数据目录之外**——否则 config.toml 的存放位置就成了先有鸡还是先有蛋；不用平台配置目录是因为 paths.rs 的 home 解析已跨平台统一且零新依赖）。格式 `current=` / `previous=` 两行 UTF-8，tmp+rename 原子写。解析顺序：`$RSTXT_HOME`(非空) > 指针 current > previous > `~/.rstxt`，逐级回退；回退与损坏写入 `<最终数据目录>/logs/data-dir.log`（健康路径不写日志）。改址（relocate）= ADR-0002 五步事务：预检(建目录+试写，失败=就地报错不翻转) → 复制 config.toml(tmp+rename) → 翻指针(唯一提交点) → 确认弹窗(明示重启后从头重建) → 重启；重启后 `setup_state` 重走解析链 + `Service` 初始全量扫描在新位置重建索引。不做索引/meta.db 迁移（派生数据，迁移只增加 GB 级失败面）；旧数据目录**不自动删除**（留给后续增量票）。**旧目录清理（#50 决策）：只显示、不删除、不算体积**——设置页显示旧目录路径 + 「在访达中显示」（复用已 vendored 的 opener，`revealDir` 封装已在用），删除判断与执行全在访达里由用户自己完成；应用内无任何删用户目录的路径。旧目录（不再被读写的索引）与指针 `previous`（current 不可达时的兜底目录）语义相反，UI 分开建模，残留指针只在 `previous` 不可达时露出，清除动作只清 `previous` 槽位（保留 `current=`）、不删整个指针文件——后者等于隐式改址回默认。指针只有**一个** `previous` 槽位，更早的孤儿目录应用不记录（接受）。

## PDF 抽取（Step 5 之后的增量，2026-10-02）

- 类目 `pdf` 从"只登记不抽取"转为**真抽取**：扫描器对 `.pdf` 不再 Ignored，走 `rstxt_parsers` 的 PDF 路径。
- 抽取可行性判断收敛到 parsers 的 `is_extractable`，扫描器不再自带一份 Text|Code 副本（原来那份会随格式增加而漂移）。
- 页与页之间用空行拼接，**不插入页码标记**——标记会污染分词与高亮，且将来要页码时可以从"拼接"增量迁移到"页偏移字段"，反向不行。
- 预览对 `.pdf` 加注"行号取自文本层"，避免行号语义混淆。
- `ExtractError` 新增 `Parse` / `TooLarge` / `Timeout` 三个词汇（见「解析失败」「抽取护栏」）。

## doc/ppt 抽取（Phase A 增量，2026-10-16）

- 旧二进制 Office（Word 97–2003 `.doc` / PowerPoint 97–2003 `.ppt`，OLE/CFB 容器）自 #97 起**真抽取**，实现在 `rstxt_parsers::ole`（vendored `cfb` 只负责容器读写，格式解析全在自家代码）。
- 两条文本路径合同不同：`.doc` 读 FIB → CLX/Pcdt **piece table** → 逐 piece 解码（`fCompressed` 位二选一：CP1252 单字节 / UTF-16LE 双字节），**字符级契约**；`.ppt` 只做**线性 atom 扫描**（从 Document 容器递归下降，取 `TextCharsAtom`/`TextBytesAtom`/`CString` 三类文本记录），其余记录一律不解析。
- 文本清理只在 doc 侧：piece 拼接后 `\r`→`\n`、`\x07`/`\x0B` 丢弃、Word 域（`\x13…\x14` 指令段丢弃、结果段保留）；ppt 侧每个 atom 原样（尾部 NUL 截掉）。
- 四类结局，判定顺序即语义：**加密**（`.doc` fEncrypted/fCrypto、`.ppt` EncryptedSummary 流、CFB 内出现 `EncryptionInfo`/`EncryptedPackage` 流对——OOXML 加密包被改名成 `.doc`/`.ppt` 的情形）→ `Encrypted`（#129 起落 `files` 行、单列「加密」组，不再静默）；**Word 6/95**（`nFib < 0xC1`）→ `Unsupported`（静默跳过，同"没有抽取路径"——旧版 FIB 形状压根没有读者，口令也救不了）；**魔数不符/结构损坏**（非 CFB、CLX 越界、atom 溢出容器）→ `Parse`；加密/版本标记**先于结构解析**判——加密文件的结构必然面目全非，先判才能给出「缺口令」而不是误报「坏了」。
- 预览无需特判：`ipc.rs::serves_disk_text` 按 category（Word/Slides）自动落入 `source: extract`（ADR-0004 的容器语义）。

## 抽取（Step 3，2026-10-01 范围缩编后 + 2026-10-02 增补 pdf / 2026-10-16 增补 doc/ppt）

**抽取（Extraction）**
把文件变成 UTF-8 文本交给索引层。覆盖 **text/code**（字节→文本，走解码管线）、**delimited sheet**（csv/tsv，与 text 同一解码管线）、**xlsx/xls**（calamine）、**docx/pptx**（zip + quick-xml）、**doc/ppt**（OLE/CFB + cfb，见上节）、**pdf**（unpdf 文本层）；eml/zip/7z/tar 仍后置到后续增量票（清单见 PLAN Step 3 行）。派发依据是 **category 而非内容嗅探**：同一段字节挂在 `.txt` 下走解码管线、挂在 `.pdf` 下走 PDF 路径。

**抽取可行性（Extractability）**
"这个文件有没有抽取路径"的**单一事实源**是 `rstxt_parsers::is_extractable(path)`；它与 `extract` / `extract_bytes` 问同一张格式表（`parsers::dispatch::ExtractorRegistry`），三者不可能各说各话。调用方（扫描器）只问它，不自己复写一遍类目表——复制品会随每加一种格式而漂移。

**类目派发（Category dispatch）**
`rstxt_core::category::category_for_path(path)` 是**单一事实源**：注册表 `category` 值与 parsers 派发共用同一张表（ext 九类 + 无扩展名特殊名 Makefile/Dockerfile/LICENSE/.gitignore…）。派发**两步**——category 先筛注册表，再由该 category 下第一个 `handles(path)` 为真的抽取器接手（所以 `Category::Sheet` 里 csv 先于 xlsx，`Category::Word`/`Slides` 里 OOXML 与 OLE 抽取器按扩展名各接各的）；两步都不命中 → `ExtractError::Unsupported`，**全程不打开文件**（故不存在扩展的误报 Io）。无扩展名且不在特殊名表 → `other` → 不抽取。加一种新格式 = 在 `dispatch::default_registry` 加一行注册，不再改三处 `match`。

**解码管线（Decode pipeline）**
顺序不可换：① BOM 优先（`Encoding::for_bom`，UTF-8/16LE/16BE/32，UTF-16 BOM 含 NUL 必须先于嗅探）→ ② 前 8KB NUL 嗅探（命中且无 BOM → `Binary`）→ ③ chardetng 探测（`Iso2022JpDetection::Allow` + `Utf8Detection::Allow`）→ ④ encoding_rs lossy 解码。v1 政策：**无 BOM 的 UTF-16 视为二进制拒绝**（短文本探测不可靠）；纯 ASCII 判定 UTF-8。

**截断（Truncation）**
单文件读取上限 10 MiB（`parsers::MAX_BYTES`），超出返回 `Extracted.truncated=true`，截断点按字节切、尾部残缺字符由解码器容错。巨型文件保护，防单文件打爆索引内存。

**解析失败（Parse failure）**
容器格式（pdf / docx / pptx / xlsx / xls）的字节不是合法的该容器：magic 不符、结构损坏 → `ExtractError::Parse`（例外：加密自 #129 起是独立的 `Encrypted`；Word 6/95 旧版仍是 `Unsupported`，见「doc/ppt 抽取」——能否解读先于字节好坏）。它与 `Binary`（文本路径的 NUL 嗅探）、`Unsupported`（根本没有抽取路径，读都没读）、`Encrypted`（有解读路径，缺的是口令）四者语义不同：**前两者一个在读之后判、一个在读之前判**，混为一谈会让"这个文件坏了"和"这个格式没做"在计数与提示上无法区分。

**不支持格式（Unsupported format）**
白名单外、或有扩展名但抽取器自己拒收（如 Word 6/95 旧版 doc、没有提取器的格式）→ `ExtractError::Unsupported`。加密自 #129 起迁出这一类，见「加密（Encrypted）」。它**不是**失败：没有原因、没有解析器消息、不重试、源文件没坏、也无从「修好」。v1 之前这类文件被静默跳过，用户无从得知哪些格式从未进过索引（#98 决策）。现记两本互不相干的账：`unsupported_ext(ext, count, last_seen)` 是按扩展名的滚动聚合，`unsupported_file(ext, path, size, mtime, seen_at)` 是逐文件明细（**唯一事实源**，`count` 由它重算，故聚合与下钻永不相左）。

**解析失败 vs 不支持格式（互斥账本）**
`files.status='failed'` 与 `unsupported_file` 永不同时持有同一路径：白名单外扩展名不写 `files`；白名单内但抽取失败的文件会从覆盖账本里删掉（`record_failure` / 索引成功路径各调一次 `remove_unsupported`）；删除走 `remove_file` 时两本账一起清。判据是「**能否解读**」先于「字节好坏」：能解读但字节坏了 = 解析失败；压根没有解读路径 = 不支持格式（#97 期把加密 doc/ppt 当成「没有解读路径」而静默跳过；#129 起加密迁出这一类，仍落 `files` 行并单列成组，两本账的互斥不变量不变）。UI 两分区呈现，`files_failed` 与 `files_unsupported` 两个计数器永不相加。

**内部扫描错误（Internal scan error）**
`update_if_changed` 自身返回 `Err`（registry / SQL / Tantivy），不是文件抽取失败：文件可能完全正常，只是扫描器写不进注册表或索引。它独立计入 `ScanProgress.files_errors` 并单独打一条 stderr warn，绝不进 `files_failed`（#101 决策）。**互斥**：`files_failed` 只由 `UpdateOutcome::Failed`（抽取器拒收）抬升，`files_errors` 只由 `Err(ScanError)` 抬升，两者永不相加；内部错误只落在 service 内，本期不上报 UI。

**PDF 文本层（PDF text layer）**
PDF 页面上的字符本身（由字体与字符映射表描述），与"页面看起来的样子"无关。本期**只索引文本层，不做 OCR**，因此纯扫描件抽出为空。字符映射的可靠性排序：`/ToUnicode` > 预定义 CJK CMap（Type0 + `/UniGB-UCS2-H`，在无 `/ToUnicode` 时是唯一出路）> 字体内置编码。选哪个库等于选这套映射能力，事实与理由记在 PLAN。

**文本层行（Text-layer line）**
PDF 预览里的"行"= 抽取器按文本块切出的行（通常由字形 y 坐标聚类），**不是文件的行**——PDF 字节流里本就没有行。UI 必须在 PDF 预览里标注这一点，否则用户会把"第 12 行"误当成能对应回编辑器同一位置。

**无文本层（No text layer）**
抽不出任何字符的 PDF（扫描件、纯图片）。决策（#270 定案 A′，2026-12-10）：**照常入库、正文为空**——静默跳过等于告诉用户"这文件不存在"，而文件名仍可搜是实打实的价值；这一点不变。变化在于该事实不再被丢弃：抽取时按三信号（有页面 + 抽出文本为空 + 存在图像资源）判定扫描件，写进 `files.no_text_layer`（`user_version 4`，其他格式恒 0），由「未索引文件」面板的**图片组读时派生**并集进来并标注「扫描件 / 无文本层」，与 jpg/png 这类「无抽取器」的行明确区分。不写 `unsupported_file` / `unsupported_ext`：两本账仍互斥，扫描件只在 `files`，不会出现「既已索引又被判未索引」的矛盾。

被否分支：A（写进 coverage 账本，两本账并存——会被索引成功后的 `remove_unsupported` 立即删掉）；B（改判 Unsupported，失去文件名搜索）；C（OCR——推荐引擎只有 macOS Vision，ADR-0006 的目标平台不可用）；D（只加徽标、不进图片组）。空白 PDF（无图像资源）不满足第三信号，不划入图片组。判定使用同一次 unpdf 解析的图像资源清单，不二次解析，不改 `plain_text()` 语义与 CJK 映射。

**抽取护栏（Extraction guards）**
护栏按各格式自己的失败模式设，不共用一个数字：
- text/code：**字节**上限 10 MiB → 截断（尾部残缺字符由解码器容错），`truncated=true`。
- PDF：**只失败，不截断**（#47/#51 定案）。原先的「**字符**上限 2,000,000 → 截断」已删除：截断发生在 `unpdf` **完整解析之后**，峰值内存早已是全文，它不降低任何内存峰值，只丢掉尾部，而被截断的 PDF 在注册表里与正常文件一模一样——尾部不可搜且无任何提示。现行三条闸一律**拒收**、绝不部分入库：**文件**上限 64 MiB → `TooLarge`；**抽出字符**上限 20,000,000 → `TooLarge`（唯一真正约束峰值内存的一条，量级远高于现实：实测 64 MiB 级 PDF 约 16M 字符，只留给病态文件；PDF 的字节数与文本量不成比例，这也是它按字符而不按字节设闸的原因）；**墙钟**上限 5s → `Timeout`（PDF 解析没有我们够得着的取消点，只能把解析丢到独立线程后走人——被放弃的线程仍会跑完再死，期间占着那份 PDF 的内存）。失败经扫描器写入 `<数据目录>/logs/scan-failures.log` 并计入 `files_failed`；逐文件状态列随 #26 E1 落地。
- doc/ppt（#97）：同样**只失败，不截断**。**文件**上限 128 MiB → `TooLarge`（piece table/atom 扫描的内存由文件字节数约束，不需要 PDF 那样的字符闸）；**墙钟**上限 120s → `Timeout`（体量比 PDF 大一个量级，预算相应放宽）。旧版 Word 6/95 不在此列——那是 `Unsupported`，根本不计失败；加密自 #129 起是 `Encrypted`（仍落 `files` 行，但单列成「加密」组，不与解析失败合计数）。

**验证语料（fixtures/corpus/）**
Q4 约定的自建语料，git 跟踪：`utf8.txt` / `gbk.txt`（iconv 生成的真 GBK 字节）/ `utf16_bom.txt`（UTF-16BE + BOM）/ `sample.rs`。每个文件带可断言的唯一关键词；单元测试用内嵌字节字面量，真文件只给端到端冒烟用。**PDF 语料是例外**：`scripts/generate-pdf-fixtures.py` 确定性生成（无时间戳、固定对象号，产物可 byte 级复现并入库），判定基准是 **poppler `pdftotext`**——与应用实现完全独立的对照物。PDF 体积大、CJK PDF 还需内嵌字体，单元测试改用"读入库产物"而非内嵌字节字面量；断言用 `contains` 而非全等（unpdf 拥有自己的块/空白排布，但**字符**才是契约）。其中 `cjk_predefined.pdf`（Type0 + `/UniGB-UCS2-H`、**无** `/ToUnicode`）是整个 PDF 增量的试金石。
**Office 语料**（`fixtures/corpus/office/`，#26 E5 / 票 #45）同理由 `scripts/generate-office-fixtures.py` 确定性生成（zip 成员时间戳钉在 DOS 纪元、BIFF8 定长记录、纯标准库），`--verify` 自证"重生成同字节 + 基准一致"。文档基准由 macOS **`textutil -convert txt`** 产出并入库（与 PDF 基准同思路：**与应用实现独立的对照物**；仅空白排布归一，字符全等），改 fixture 文本后必须跑 `--refresh-textutil` 同步基准——docx 与 doc 各一份（`docx/cjk_doc.txt`、`doc/cjk_doc.txt`）。xlsx/xls/pptx 用手工 `contains` 断言 + 锚点文件，docx/pptx 另备失败样本（截断 zip、错误魔数）；doc/ppt（#97）另备三类边界样本——加密（fEncrypted 标记 / EncryptedSummary 流）、Word 6/95（nFib < 0xC1）、错误魔数——前两类期望静默跳过、末类期望 `Parse`，且 doc 语料覆盖 `\r` 段落与两个 fCompressed 分支。超闸值（64/128 MiB）与"合法但慢"的 Timeout 样本**只在测试运行时生成**，不入库（`fixtures/corpus/office/generated/` 已 gitignore）。xls 覆盖 BIFF8 的 65,536 行物理上限——自造 65536 行而非第三方真实样本，正是为了避开许可与出处问题。

## 派生文本与扩展索引插件（#316 定案，2026-12-13）

**派生文本（Derived text）**
内置抽取拿不到正文时（图片、无文本层扫描 PDF），由扩展索引插件按路径生成并回注索引的正文。与 `Extracted` 并列而非取代：内置抽取仍产出 `Extracted`，派生文本走独立接缝；两者各自成为 `FileShard`，派生分片恒占 ordinal 0 并以插件 id 为 `label`（来源标识），内置正文随后。与 `OcrOutput` 不同：后者是宿主内 `OcrEngine` 抽象的返回结构，派生文本不经该抽象，由插件二进制自行渲染/取图，宿主只传 path。

**扩展索引插件（Extension plugin）**
按 manifest 声明的扩展名与 `no_text_layer` 条件提供派生文本的外部 sidecar；`handles()` 只读这份清单，不改 `category_for_path` 与 `Category::Other`，因此不是新类目，也不动「扩展名分组（Extension group）」那张结果筛选器词表。manifest 错误码归入既有四档 `FailReason`，未知码保守落 `Parse`，明细记 `[plugin-id] code: detail`。

## 扫描服务（Step 4）

**增量判据（Incremental criterion）**
`mtime_i64 + size` 与注册表比对，无内容哈希（锁定决策）。两者全等 → 视为新鲜跳过。

**幂等单点（Idempotent single point）**
`Scanner::update_if_changed(path)` 是唯一写入口——批量扫描、notify 事件、定时扫描、扫描期间挤入的竞态事件全部汇流于此；注册表已新鲜即无操作，因此乱序/重复事件天然安全。删除走 `remove_file`（registry+index 双删）。

**路径键归一（Path key normalization）**
注册表与索引的主键是**配置里那个根的拼写**，不是文件级 `canonicalize` 的结果（票 #84）。同一文件经两条路进来时拼写不同——walkdir 按配置根拼路径，notify/FSEvents 报的是解析后的（macOS `/var/folders/…` → `/private/var/folders/…`，Linux 挂载点同理，Windows junction 每次事件都解析），照原样入库就是同一文件两行、且删除事件只删得掉解析那行、原拼写那行成幽灵。`Scanner::key_for` 在 `update_if_changed` / `remove_file` 单点把任一拼写重写成配置拼写。不用文件级 canonicalize 的理由：删除事件到达时文件已消失，canonicalize 失败，键恰好在最不该变的时候变；根重写是纯路径代数。**边界**：同一目录配成两个根（`/link` 与 `/real` 各一根）仍会各入一行——跨根去重不在本票范围。

**双删规则（Double-delete rule）**
已入库文件变更后再抽取失败（Binary/Io）→ registry 与 index 同步删除，防旧内容残留；从未入库的文件抽取失败 → 不入库。文件消失（metadata 失败）同理触发双删。#41 起失败本身**留行**（`status=failed`，只删索引条目）——「文件坏了」是必须可见的事实，不是残留；`Unsupported` 自 #98 起则完全不写 `files`，只进覆盖账本。

**排除语义（Exclusion semantics）**
- `skip_hidden`（默认 true）：**根以下的每一个路径成分**——点前缀目录在遍历入口剪枝，点前缀**文件**（根级 `.dotfile`/`.env`）在 `should_skip_file` 被挡（票 #81：开关必须真的管到文件名，设置文案才兑现）；两条路（walkdir 全量扫描与 notify 增量事件）都汇流到同一套 root 相对判定，notify 报的是符号链接解析后的路径，故 root 的两种拼写都要认。扫描根自身点前缀不算隐藏（加了隐藏目录当根，它里面的普通文件照常索引）。隐藏文件交由 category 表判断的部分（`.gitignore`/`.env` 是 text）只在 `skip_hidden=false` 时可达；`.DS_Store` 是 other 自然跳过。
- `exclude_dirs`：目录名（大小写不敏感、全等）命中即剪枝。
- `exclude_patterns`：文件名（小写后）**首或尾**匹配——后缀模式带点（`.db`/`.tmp`），前缀模式如 `moc_`；裸词放 dirs 而非 patterns（避免 `logic.rs` 撞 `log`）。
- 规则变更的后果：曾入库但新规则下遍历不到的文件，在**下轮清扫中被移除**（规则即语义）。清扫判定认每个根的**所有拼写**，故旧版本写入的重复行（解析拼写）也会被下轮全量扫掉，无需数据迁移。

**进度/ETA**
200ms 节流回调；`eta` 用扫描开始时"本轮根下 registry 计数"作 total_hint——首轮无历史 → `eta=None`，二轮起可估算。每 200 个操作分批 commit + 收尾 commit。

**阶段耗时（Stage timing）**
扫描流水线各阶段的墙钟账，按阶段累计 Duration 与次数，并留每阶段最慢 Top-10 文件的 path 与耗时；extract 阶段按 `Category` 细分（与派发/注册表同一套类目，不另造格式标签）。受 `RSTXT_PROFILE` 环境变量控制（存在且非 `0` 即开，启动时读一次；关时计时代码完全不执行），开启时每轮结束追加到 `<数据目录>/logs/scan-profile.log`，首行带 run id（时间戳+pid）、app 版本、平台与 `include_roots` 原样拼写。用途是定位首轮大目录扫描的真实瓶颈（walk / admit / extract / indexer.upsert_shards / registry / commit / progress emit），为「是否并行、在哪并行」提供证据；它不是给 UI 展示的进度指标，与「进度/ETA」的 200ms 节流回调是两套口径。串行基线与并行候选两轮都必须开着该开关跑，否则埋点开销会混入对比。#278 后 `commit` 阶段除 Tantivy 提交外还包含 SQLite 批次事务的提交耗时（原先记在 `registry` 阶段的每文件 fsync 随之消失）；WAL 因只读 agent 打开会新建 -wal/-shm、破坏 #106 数据目录零写入契约而弃用，改用 `synchronous=NORMAL` + 200-op 批事务。 #280 进一步试过 `journal_mode=PERSIST`（只读契约保持，但真实重测无可见收益，已停）；应用自身的 `meta.db` 与其 -journal/-wal/-shm 边车文件永不作为语料，即便数据目录位于扫描根内。 #282 再把 `commit` 拆成 `commit_tantivy` / `commit_sqlite` 两个子阶段 token（原 `commit` 保留为总计）：实测 3.2s 的 commit 中 Tantivy 占 99.6%、SQLite 批提交仅约 15ms，故后续优化对象是 Tantivy 提交而非 SQLite 写路径。 #286 把生产 writer 改为 2 线程 / 64MB 预算后，Tantivy 提交从 2815ms 降到约 1200–1324ms（生成集总耗时 -43%~-48%），峰值工作集约 191–208MB；这是首个可复现的性能改善。 后续实验继续加并行度：8 线程需每线程 ≥15MB arena（64MB/8 不足，app 启动期 panic），4 线程/64MB 是实测拐点（生成集 1623.7ms、峰值 212MB），8 线程/128MB 仅再降约 6%（1525.3ms、峰值 251MB）。 #287 试过 worker 池并行 extract（4 worker + 有界队列 + 单写者）：生成集总耗时 1623.7→1282.3ms（-21%，未达 ≥30%），extract 阶段 826.2→830.8ms 几乎不变；真实集 1630.8→1792.4ms（+9.9%），extract 1493.5→1675.4ms 反而变慢。本样本集上重格式抽取器自带 worker、轻格式为磁盘 I/O，外层并行未带来收益。 2 worker 复测同样无 extract 加速（生成集 862.9ms、真实集 1456.0ms），总耗时 1428.7/1556.5ms——worker 数不是关键。用户已裁定**回退并行实现**，仅保留无害的 extract/store 拆分。 交替 A/B 复测（同一二进制、S1 P1 S2 P2 S3 P3、丢弃 S1 冷启动离群）：热轮总耗时 串行 1425.1ms vs 并行 1392.6ms（-2.3%），extract 656.3 vs 664.1ms（+1.2%），commit 643.7 vs 702.9ms（+9.2%），峰值 +15–20MB——并行抽取确认无 extract 加速，反而增加提交与内存开销。

**去抖（Debounce）**
notify 事件按路径 500ms 静默期去抖，重命名（Rename Both）拆成 旧→删 / 新→更新；drain 用 `try_lock`——绝不阻塞在全量扫描持有的锁上，未及处理的事件留在队列下一拍再按幂等单点消化（代价：stop 时可能丢最后一个事件，下轮扫描兜底）。

**批次边界（Batch boundary）**
stop（#55）的取消口径：停止一个扫描批次 = 不再接收新的文件任务，但允许已在处理的抽取任务跑完；「有界」由各格式自己的墙钟预算兜底（见「抽取护栏」），不为取消另设更短的硬截止。因此 stop 返回只保证扫描流水线不再前进，不保证后台解析线程已终结——它们可能仍在跑完已被放弃的任务。与「去抖」的 stop 尾部语义（可能丢最后一个事件、下轮扫描兜底）互补：前者管流水线何时停，后者管事件队列如何收尾。

**扫描触发（Scan triggers，票 #99）**
索引更新的四条入口，互相独立，全部汇流到「幂等单点」：
- **启动增量续扫**：`Service::start_in` 起一轮全量扫描；`mtime+size` 未变的文件按「增量判据」跳过。关闭期/停机期落下的改动主要靠它兜底。
- **事件监控**：`Watcher` 递归监听各扫描根，按路径 500ms 去抖（「去抖」）后即时入索引——改动秒级可搜。由 `watch_enabled`（config.toml，默认 true = 既有行为）控制；设置页「服务」分区可运行期开关（`Service::set_watching`，**不重建服务、不动索引**）：开→关 停 watcher 线程、去抖队列随线程丢弃（无事后补发）；关→开 复用既有 `Watcher::start` 路径即时重起。关闭窗口内的改动交给周期/手动/下轮启动扫描。
- **周期重扫**：scheduler 按 `scan_interval` 自服务启动起每隔一个间隔触发一轮全量扫描（首拍 = 启动 + 一个间隔，不即时；50ms 切片检查停止位，shutdown 及时）。与事件监控独立：监控开着它照跑（补漏纠偏），监控关着它是主要自动通道。
- **手动触发**：设置页「立即扫描」（`scan_now` IPC）随时触发一轮全量扫描；已有扫描进行中则合并（coalesce，不排队）。

**默认扫描根为空（Q1c，2026-10-01 用户选定）**
开箱不索引任何目录，`include_roots` 由 Step 5 设置页配置；默认排除名单（node_modules/vendor/Library/…）在加入根后生效。

**界面（Step 5）**
- 类目显示标签：registry/index 存英文 key（`text`…），UI 经 `categoryLabel()` 映射 zh/en（下拉选项与表格类型列共用；语言切换后 `applyStaticText` 重标选项、`renderAll` 重渲表格行）。
- 结果加载：**一次全量**（后端护栏 20,000 为唯一上限）+ 虚拟滚动连续渲染——无无限滚动、无翻页、无 `loadMore`（票 #71）。计数行形态：命中数 / 筛选后 N / 共 M / 护栏截断时的「已取 N / 命中 M」/ 验证预算耗尽时的下界口径（「≥ N · 结果过多，请细化查询」，见「精准模式」）。
- 预览数据源（票 #89/ADR-0004）：文本类读**磁盘原文**（256KB 分块 + `next_offset` 续读、UTF-8 边界切断、触底自动续读），磁盘不可读/非 UTF-8 退索引快照并顶部标注（`source: snapshot` + reason）；容器格式（pdf/docx/pptx/doc/ppt/xlsx/xls）走 `source: extract` 一次性返回索引抽取文本；50KB 截断上限退役。行号按已加载文本累计换行、跨块连续（sticky 行号列 + 单一横滚容器）；命中导航 `⌃ n/m ⌄` + F3/Shift+F3（打开自动定位首命中、越过已载范围先续读）；打开文件/所在目录走 opener 插件（`open_path` 需 `/**` scope）。
- 设置保存分级：`scan_relevant`（roots/excludes/interval）触发 保存→服务重启→状态轮询联动；`watch_enabled` 原地翻转（`Service::set_watching`，不重启，见「扫描触发」）；theme/language/hotkey 即时生效。
- 状态双轮询：footer 与设置页各自 3s `service_status` 轮询；进度走 `scan_progress` 事件（200ms 节流，`done` 即隐藏进度条）。

## 索引根与库边界（#219 / #221，2026-11-26）

**主库（Main library）**
默认扫描根（配置中的 `include_roots`）汇总出的索引；用户不设置就地库时，整个应用只有这一本书。

**就地库（In-place library）**
以某个扫描根为目录、把索引就地放在该目录内的库（配置中的 `local_index_roots`，必须是主库扫描根之一）。它随目录复制而带走、随目录删除而消失，用于把隐私目录与主库物理隔离。归属判定（哪条路径由哪个库服务）认目录的每一种拼写——配置拼写与解析后的拼写，规则集中在 `core::library_set::owner`；而注册表 / 索引主键始终用配置拼写，二者不可互相替代。

**隔离根（Isolated root）**
满足「两两不相交」的一组索引根：每个就地库与其余就地库、以及主库覆盖的目录互不包含。相等写法（同一目录在两类列表里以相同拼写出现）不算两个根。

**相交（Intersecting）**
两个索引根互为**严格祖先目录**——一个目录在另一个目录之下，且两者不相等。判定认目录的每一种拼写：配置里写的拼写，以及符号链接 / junction 解析后的拼写；Windows 上大小写不同视为同一目录，其余平台按字节区分。相等不算相交。

## 排序（票 #28 决策，2026-10-03）

**相关度（Relevance）**
结果与查询的匹配强度，值为后端评分（score）；默认排序依据，经表头三态循环（降序→升序→清回）会话内永远可回。同一次查询内可跨结果比较、跨查询不可比，数值不上屏。_Avoid_: 相似度（AnyTXT 文案用语，仅对标引用时保留）

**默认序（Default order）**
相关度降序为主、最近修改时间为平分次键——对标 AnyTXT「相似度+最近修改」（ini:1236）。

**排序封顶（Sort cap）**
**已作废（2026-10-06，票 #71）**——曾指名称/目录/类型三列的排序只在「相关度召回的前 N 条」窗口内正确。前提是客户端只有 `SORT_CAP = 2000` 的召回窗口；一次全量返回之后窗口不存在，本词条连同 ADR-0001 的下推边界一起退场。保留此行只为标记「曾有此概念」，新代码不再出现。

**排序下推（Sort pushdown）**
**已作废（同上）**——曾指 mtime/size 由引擎在全结果集上排序、三个字符串列留客户端。历史与取代理由见 `docs/adr/0001-sort-pushdown-boundary.md`。

**排序（票 #71 起）**
五个表头（名称/目录/类型/修改时间/大小）一律纯前端排序，`SearchReq` 无 `sort`/`asc`/`offset`/`limit`。三态循环降 → 升 → 相关度不变；相关度态（`state.sort === null`）= 后端返回的原始顺序，同分按后端序打破，不重排同分行。

**全量结果集（Full result set）**
一次 `search` IPC 取回全部命中（上限内），`total` 是命中总数、`hits.length` 是实际取回数，二者只在后端护栏切开时才不等。相关后果：无限滚动整层删除（`loadMore`/`PAGE`/`SORT_CAP`/`seq` 去重），虚拟滚动只管**渲染**窗口（`table.ts` 的 `ROW_H` + spacer），不管**结果**窗口；排序与结果筛选都作用于全量数组，因此不再有「哪几列排错了」的分裂状态。护栏之上的截断由计数行明示「已取 N / 命中 M」，绝不静默（见「结果集护栏」）。

**查询条件 vs 结果筛选（两层模型）**
- **查询条件**：写进查询串、进索引、影响相关度与命中总数。关键字 + 布尔/短语 `& | ! ( ) "…"` + 全角算符。`crates/core/src/query.rs` 是其解析器。
- **结果筛选**：视图层谓词，不发请求、不改后端语义、不影响 `total`，只作用于**已取回的全量结果集**（票 #71 起的 `state.rows`）。票 #73 落地为 `frontend/src/filters.ts`：六个维度（文件名 / 路径包含 / 类别分组 / 扩展名多选 / 时间 / 大小）、工具栏 + 展开面板 + 生效条件 chips，纯客户端、**不持久化**到 `config.toml`。
界线的判据只有一条：**这个条件会不会改变「命中总数」**。会 → 查询条件；不会 → 结果筛选。文件名/路径/类别/扩展名/时间/大小六维全部落在结果筛选侧（T6 落地），因此 UI 上「类型/目录/时间」下拉逐步从 IPC 查询条件退役为客户端谓词。混用两套机制去表达同一维度是 bug（同名条件互相矛盾且只有一半生效）。

**扩展名分组（Extension group，票 #73）**
结果筛选器「类别」四选项（文档/表格/图片/其他）的映射，`rstxt_core::ext_group_for_ext` / `ext_group_for_path`（清单 `EXT_GROUPS`，无扩展名特殊名 `EXTENSIONLESS_NAMES`）是它的**单一事实源**，随 `Hit.ext_group` 过 IPC 到前端。_与**类目（Category）**是两个独立词表、不得混用_：类目答「能不能抽、怎么存」（text/code/word/sheet/…，驱动 parsers 派发与注册表 `category` 值），扩展名分组答「筛选器四选项里归哪一格」。两者恰好重叠的名字（`document`/`sheet`/`other`）纯属巧合；`Hit` 同时带 `category` 与 `ext_group` 两个字段正因如此。

**结果筛选谓词（Result predicate，票 #73）**
`filters.ts` 的六个维度都是**纯函数**、作用于全量数组 `hits`，唯一的写入口是 `state.setFilters`（改完重算 `rows`，零 IPC）。文件名维度默认忽略大小写子串，可切「区分大小写」与「glob 模式」（glob → Regex，编译结果带缓存）；扩展名多选的取值 = **当前结果集实际出现**的 ext 去重 + 计数（不是全局清单）；空查询不发搜索的守卫不变——筛选只收窄结果，从不构成一次查询。

**结果内排除（Exclusion polarity，票 #76 / T9）**
每个结果筛选维度各带一个「排除」开关（`FilterState.<dim>Exclude`，筛选面板 6 个 checkbox）：维度**生效**时其谓词整体取反——勾「文档」= 只要文档，开排除 = 只要非文档；维度**无条件时开关不参与**（排除是维度的极性、不是独立条件，永远不会把一切过滤掉）。维度间恒为**合取**：类别排除 × 扩展名包含 = `¬(类别命中) ∧ (扩展名命中)`，跨维度没有优先级也不互相抵消；每维度只有一个极性，维度**内部**做不出混合极性（「文档都包含、但其中 pdf 再排除」这类维度内反选表达不了，属边界外）。语义仍是纯客户端：不发 IPC、不重跑查询、不影响 `total`；计数行口径不变——「筛选后 N / 共 M」的 N = 含排除在内的整套谓词存活数、M = 已取回条数，排除若无净收窄（N = M）沿用普通「共 M 条」形态，绝不把排除量单独成一种计数。chips 用 `≠ ` 前缀标极性（时间/大小维度的多枚 chip 共用同一极性，同带前缀）；删掉维度**最后一枚** chip（条件清空）时该维极性复位，「清空全部条件」整体复位。与查询语法的 `!` 是两层：`!` 是查询条件（进索引、改命中总数），结果内排除只是视图谓词，「查询条件 vs 结果筛选」的判据仍是唯一一条「会不会改变命中总数」。

**结果集护栏（Search result guard，#70）**
一次全量返回的绝对条数上限 = 20,000（`ipc.rs` `SEARCH_GUARD`）：后端忽略客户端 `limit`、不分页（`SearchReq.sort/asc/offset` 已删，排序全归客户端，见 T4/#71），超限只返回上限条数并如实带 `total` + `truncated: true`，前端明示「已取 N / 命中 M」，绝不静默截断。残余风险：tantivy 查询没有 per-query 取消点（与 #47 记录的 unpdf 抽取取消点缺失同族）——命中数十万级时检索阶段无法中途放弃，护栏只限制返回条数，挡不住检索本身的耗时。

## 高亮与预览（#29 决策，2026-10-03）

**预览高亮（Preview highlight）**
前端在预览**全文**中标记命中的渲染，词元须对齐检索语义（随模式变化）；与**摘要（Snippet）**的 `highlighted()` 相对——后者是单个 ~150 字符 fragment 的**片段内**字节区间，定位不了整篇预览，两条数据链路不可互喂。

**预览来源（Preview source，#89 决策，2026-10-16，ADR-0004）**
`preview` IPC 响应 `{text, next_offset?, eof, source, reason?}` 携带来源标注：`disk` = 文本流分块读成功（正常路径，无标注）；`extract` = 容器格式的设计内路径（磁盘字节非文本，索引抽取文本即预览，无警告标注，PDF 保留「行号取自文本层」注）；`snapshot` = 回退，文本取索引时点副本且前端顶部标注——`reason: unreadable`（已删/无权限/移动）或 `reason: non_utf8`（磁盘字节非法 UTF-8，如 GBK 原文）。变更感知只靠既有 watcher（运行期 500ms 防抖）+ 启动增量扫描（关闭期），不建 per-file 重扫链路。

## 跨平台开发（2026-11-01 决策，ADR-0006）

**Windows 原生成品（Windows native build）**
最终交付给 Windows 用户的 Win32 + WebView2 桌面应用。它索引 Windows 盘符和普通 UNC 路径；Linux/WSL 构建不是 Windows 交付物。区分于「WSL2 开发壳」。

**WSL2 开发壳（WSL development shell）**
在这台 Win11 机器上只承担 Rust 测试、clippy、脚本与前端构建的 Linux 环境。它不产出 Windows 安装包，也不以 WSLg 里的 Linux GUI 作为 Windows 成品。

**双检出（Dual checkout）**
同一仓库在两个文件系统各有一份工作副本：Windows 侧（`D:\dev\rsTxtSearcher`）跑原生 MSVC 构建与 `npm run tauri dev`，WSL 侧（`~/work/rsTxtSearcher`）跑 Linux 测试。两边通过 git 同步；不把 `/mnt/c` 或 `\\wsl$\` 当作常规构建目录。

**延迟平台能力（Deferred platform capability）**
ADR-0006（2026-11-01）对 Windows 首版延后、但保留代码路径的系统集成的称呼：`rstxt://` URL scheme、开机自启、Explorer 右键「在此搜索」、NSIS 打包。这是**历史决策口径**：这些能力已由 #121 / #122 / #123 / #126（2026-11-07）在 Windows 侧落地（协议只在 release 构建注册、自启写 HKCU `Run` 且设置页开关不再隐藏、右键菜单写 HKCU `Directory\shell\rsTxtSearcher`、per-user NSIS 安装包）。ADR 原文按历史快照保留，现状见各 ADR 的「后续状态」注记与 `AGENTS.md`。相关代码多为 `#[cfg(windows)]`，WSL 三闸不编译，真机验收见 `docs/manual-test-checklist.md` E/L 区。macOS 侧沿用 `tauri-plugin-autostart` 与 `RunEvent::Opened`，行为一字未改。

**Windows 路径键归一（Windows path-key normalization）**
Windows 上把配置拼写保留为显示/主键，但前缀比较按大小写不敏感处理，以吸收盘符大小写与 junction 解析差异。v1 不引入文件 ID；`skip_hidden` 仍按点前缀，不读 Windows hidden 属性。

## 扫描问题归类（2026-11-01 决策，#127–#130）

真实语料手测（`D:\work\材料`，215 个文件）暴露的口径问题：**「文件没进索引」的几种原因被压成了两个桶**。本轮把原因拆成互不重叠的语义，账本结构不变。

**加密（Encrypted）**
有解读路径、缺的只是口令：`.xls` 的 BIFF `FILEPASS`、OOXML 的 `EncryptionInfo`/`EncryptedPackage` 流、以及 doc/ppt 的 `fEncrypted`。它不是 `Parse`（字节没坏），也不是 `Unsupported`（格式我们支持），而是**用户自己能解决**的第三种状态：去掉密码再扫一次就好了。落库为 `files` 行 + `fail_reason='encrypted'`（仍属失败账，故与覆盖账的互斥不变量照旧）。#129 之前 doc/ppt 的加密被塞进 `Unsupported`、xls 的加密被 calamine 冒泡成 `Parse`——同一语义落在两本账上，这是纠正。

**未索引原因（Unindexed reason）**
面板上并列的五组，取值：解析失败 / 加密 / 压缩包 / 图片 / 其它不支持。前两组来自 `files` 失败账，后三组来自覆盖账，**分组在读取时派生**（压缩包 = `Category::Archive`，图片 = `Category::Image`），不新增表、不合并两本账。判据只有一条：用户能不能自己处理——加密能（去密码）、压缩包以后可能能（展开索引）、图片要看 OCR 开关、其它不支持是软件的事。

**容器嗅探回退（Container sniff fallback）**
扩展名声明的是一个容器、文件里装的是同族另一个容器时的补救：`.doc` 里装 OOXML、`.xlsx` 里装 BIFF、`.wps`/`.et` 里装 doc/xls。**只发生在 extractor 内部、只在同族之间**——`category_for_path` 与 `is_extractable` 仍是纯路径判断，dispatch 不读文件系统这条契约不变。它纠正的是"打不开"，不是"分类"：入库的 `category` 仍按扩展名（那是文件名的事实），失败与否按真实容器（那是内容的事实）。

**WPS 系（WPS aliases）**
`.wps` / `.et` 是 Office 二进制容器的别名，不是新格式：`.wps` 与 `.doc` 同为 CFB + `WordDocument` 流，`.et` 与 `.xls` 同为 CFB + `Workbook` 流（2026-11-01 真实语料 11 + 3 个样本逐个验证）。因此接入方式是**扩白名单**，不是新提取器。#128 起归 `Word`/`Sheet`；老金山私有格式既非 CFB 也非 ZIP，交给容器嗅探回退，仍打不开就保持解析失败（可见、不静默）。


## 搜索阶段埋点（#290，2026-12-09）

- **搜索阶段埋点**（search-stage profiling）：可选查询链路计时，后端由 `RSTXT_SEARCH_PROFILE`、前端由 `?profile=1` / localStorage `rstxt-search-profile` 门控。后端写 `<数据目录>/logs/search-profile.log`，逐库记录 parse / recall_rank / collect 与 merge；前端以 `[search-profile]` console 行记录提交→IPC 响应、project+patch 落地、renderAll。与「阶段耗时」（扫描埋点：`RSTXT_PROFILE` / `scan-profile.log`）不同——后者测索引扫描，前者测查询响应。属诊断产物，不是 UI 进度通道；gate 关闭时无额外计时与日志开销。
- **多库 fan-out**：`search_with_total_multi` 串行遍历 main + 就地库（`crates/core/src/search.rs` 的 `for reader` 循环），总耗时近似各库之和，而非「最慢的库决定」；#290 的 per-library 阶段行用于观测这一成本。
## 复刻方案（AnyTXT → rsTxtSearcher）

- 方案文档：docs/research/anytxt-replication-plan.md（2026-10-16 锁定，v1 收口版）
- 执行票：Phase A = #97（doc/ppt 抽取）/ #98（失败上报增强）/ #99（监控开关）；grilling 存证 = #96；Phase B 存档 = #100
- 基线研究：docs/research/anytxt-baseline.md（RE 证据）
