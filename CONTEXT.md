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
