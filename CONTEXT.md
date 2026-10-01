# CONTEXT.md — rsTxtSearcher 领域词汇表

> 单一上下文仓库（无多 app 切分）。术语在每次领域决策敲定时随手追加；ADR 只在"难逆转 + 反直觉 + 真权衡"三条同时满足时另立（见 `docs/agents/domain.md`）。
> 现行锁定决策的原始记录在 `PLAN.md`，本文件不复述架构，只定义**术语语义**。

## 索引（Step 2）

**文件（Document）**
索引的最小单元 = 磁盘上的一个文本文件。注册表行与 Tantivy 文档以 `path` 为唯一键一一对应；文件变更/删除通过 path 术语（Term）原地替换或删除。

**注册表（Registry / meta.db）**
`~/.rstxt/meta.db`（rusqlite）的 `files` 表：path(主键)、ext、category、mtime_i64、size、indexed_at。职责 = 增量扫描的比对基准（mtime+size 即变更判据，v1 不做内容哈希）。schema 版本用 `PRAGMA user_version` 迁移。

**索引（Index）**
`~/.rstxt/index` 的 Tantivy 索引。8 字段：`path`(raw,索引+存储，供删除/替换)、`name`(jieba,存储)、`ext`/`category`(raw)、`mtime_i64`/`size`(索引+fast)、`content`(jieba,存储)、`content_fuzzy`(ngram,只索引不存储)。

**正文存储（Q1a 决策）**
PLAN 中 "external content 模式" 一词歧义，经 grill 定为：**正文副本存进 Tantivy store**（预览/snippet 直接读索引，不回源原文件）。回源方案留作二期空间优化。

**精准模式（Precise）**
jieba 分词后**全词 AND**（无序）；`"引号短语"` = jieba token 序列**有序**匹配（PhraseQuery）。name 字段同规则参与匹配。

**模糊模式（Fuzzy）**
`content_fuzzy` 字段 ngram(1–2) 索引，查询同样 ngram 化 → **子串/任意位置**匹配（"京的" 命中 "北京的"）。name 字段仍按精准规则匹配（Q2 决策：模糊对文件名效果打折，v1 可接受）；引号短语在模糊模式退化为无序 AND。已知限制：模糊查询的 snippet 高亮为空（高亮词表取自 content 字段术语）。

**分词器（Tokenizer）**
- `jieba`：jieba-rs `cut(hmm=true)`，精确成词；LowerCaser 在 filter 阶段生效（**偏移不移动**，token 文本可与原文大小写不同——tokenizer 契约）。
- `cjk_ngram`：Tantivy NgramTokenizer(1,2) + LowerCaser（PLAN 原文"内置 cjk tokenizer" 实为此实现）。

**查询语法（Query syntax）**
手写 parser：`&` 与（默认，空格并列同义）、`|` 或、`!` 非、`()` 分组、`"…"` 短语、`ext:值` 扩展名精确过滤。优先级 `|` < `&`/并列 < `!`。**mtime 范围不走文本语法**，是 `SearchOptions.mtime` 结构化参数（供 Step 5 UI 筛选器）。NOT-only 查询带自锚定（tantivy 纯 MustNot 匹配不到任何文档）。

**类目（Category）**
ext → category 映射的 key 集合（Q3 定案，v1 九类）：`text · code · word · sheet · slides · pdf · email · archive · other`。存英文 key，中文标签由 Step 5 UI 映射；图片/电子书等属二期。

**摘要（Snippet）**
命中后从 content 字段截取最佳片段：`fragment()`（片段文本）+ `highlighted()`（片段内字节范围）。结果 Hit 同时携带 path/name/ext/category/mtime/size/score 等存储字段。

**数据目录（DataDir）**
`$RSTXT_HOME`（非空时整路径覆盖），否则 `~/.rstxt`；index/、meta.db、logs/、config.toml 都在其下。

## 抽取（Step 3，2026-10-01 范围缩编后）

**抽取（Extraction）**
把文件字节变成 UTF-8 文本交给索引层。v1 **只做 text/code 两类**（用户决定先跑通全流程）；docx/pptx/xlsx/xls/pdf/eml/zip/7z/tar 后置到后续增量票（清单见 PLAN Step 3 行）。

**类目派发（Category dispatch）**
`rstxt_core::category::category_for_path(path)` 是**单一事实源**：注册表 `category` 值与 parsers 派发共用同一张表（ext 九类 + 无扩展名特殊名 Makefile/Dockerfile/LICENSE/.gitignore…）。非 text/code → `ExtractError::Unsupported`，**不打开文件**（故不存在扩展的误报 Io）。无扩展名且不在特殊名表 → `other` → v1 不抽取。

**解码管线（Decode pipeline）**
顺序不可换：① BOM 优先（`Encoding::for_bom`，UTF-8/16LE/16BE/32，UTF-16 BOM 含 NUL 必须先于嗅探）→ ② 前 8KB NUL 嗅探（命中且无 BOM → `Binary`）→ ③ chardetng 探测（`Iso2022JpDetection::Allow` + `Utf8Detection::Allow`）→ ④ encoding_rs lossy 解码。v1 政策：**无 BOM 的 UTF-16 视为二进制拒绝**（短文本探测不可靠）；纯 ASCII 判定 UTF-8。

**截断（Truncation）**
单文件读取上限 10 MiB（`parsers::MAX_BYTES`），超出返回 `Extracted.truncated=true`，截断点按字节切、尾部残缺字符由解码器容错。巨型文件保护，防单文件打爆索引内存。

**验证语料（fixtures/corpus/）**
Q4 约定的自建语料，git 跟踪：`utf8.txt` / `gbk.txt`（iconv 生成的真 GBK 字节）/ `utf16_bom.txt`（UTF-16BE + BOM）/ `sample.rs`。每个文件带可断言的唯一关键词；单元测试用内嵌字节字面量，真文件只给端到端冒烟用。

## 扫描服务（Step 4）

**增量判据（Incremental criterion）**
`mtime_i64 + size` 与注册表比对，无内容哈希（锁定决策）。两者全等 → 视为新鲜跳过。

**幂等单点（Idempotent single point）**
`Scanner::update_if_changed(path)` 是唯一写入口——批量扫描、notify 事件、定时扫描、扫描期间挤入的竞态事件全部汇流于此；注册表已新鲜即无操作，因此乱序/重复事件天然安全。删除走 `remove_file`（registry+index 双删）。

**双删规则（Double-delete rule）**
已入库文件变更后再抽取失败（Binary/Io/Unsupported）→ registry 与 index 同步删除，防旧内容残留；从未入库的文件抽取失败 → 不入库。文件消失（metadata 失败）同理触发双删。

**排除语义（Exclusion semantics）**
- `skip_hidden`（默认 true）：**仅目录**——点前缀目录在遍历入口剪枝；隐藏文件交由 category 表判断（`.gitignore`/`.env` 是 text 照常索引，`.DS_Store` 是 other 自然跳过）。
- `exclude_dirs`：目录名（大小写不敏感、全等）命中即剪枝。
- `exclude_patterns`：文件名（小写后）**首或尾**匹配——后缀模式带点（`.db`/`.tmp`），前缀模式如 `moc_`；裸词放 dirs 而非 patterns（避免 `logic.rs` 撞 `log`）。
- 规则变更的后果：曾入库但新规则下遍历不到的文件，在**下轮清扫中被移除**（规则即语义）。

**进度/ETA**
200ms 节流回调；`eta` 用扫描开始时"本轮根下 registry 计数"作 total_hint——首轮无历史 → `eta=None`，二轮起可估算。每 200 个操作分批 commit + 收尾 commit。

**去抖（Debounce）**
notify 事件按路径 500ms 静默期去抖，重命名（Rename Both）拆成 旧→删 / 新→更新；drain 用 `try_lock`——绝不阻塞在全量扫描持有的锁上，未及处理的事件留在队列下一拍再按幂等单点消化（代价：stop 时可能丢最后一个事件，下轮扫描兜底）。

**默认扫描根为空（Q1c，2026-10-01 用户选定）**
开箱不索引任何目录，`include_roots` 由 Step 5 设置页配置；默认排除名单（node_modules/vendor/Library/…）在加入根后生效。

**界面（Step 5）**
- 类目显示标签：registry/index 存英文 key（`text`…），UI 经 `categoryLabel()` 映射 zh/en（下拉选项与表格类型列共用；语言切换后 `applyStaticText` 重标选项、`renderAll` 重渲表格行）。
- 结果加载：首屏 200 + 滚到底追加 200（`onNearEnd` 距底 240px 触发）；**排序仅对已加载批次生效**（提示"排序在已加载的 N 条内生效"，`total>hits` 才显示）；排序态下 loadMore 一次取 `SORT_CAP` 上限。
- 预览 = Tantivy store 快照（索引时点），行号/高亮在前端按 snippet 偏移切分；打开文件/所在目录走 opener 插件（`open_path` 需 `/**` scope）。
- 设置保存分级：`scan_relevant`（roots/excludes/interval…）触发 保存→服务重启→状态轮询联动；theme/language/hotkey 即时生效。
- 状态双轮询：footer 与设置页各自 3s `service_status` 轮询；进度走 `scan_progress` 事件（200ms 节流，`done` 即隐藏进度条）。
