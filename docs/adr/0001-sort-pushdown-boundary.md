# 排序下推边界：mtime/size 后端排，name/dir/type 客户端窗口排

结果排序分两层下推：修改时间与大小是已有的 fast 数值字段，下推给 Tantivy（`TopDocs::order_by_fast_field` + `and_offset` 分页）在全结果集上排序；名称/目录/类型是非 fast 字符串字段，下推需改 schema 并全量重建索引，成本与三个低价值列的收益不匹配，留在客户端对相关度召回窗口（排序封顶）排序并以 UI 提示明示。相关度是引擎默认序（score 主、mtime 次），经表头三态循环永远可回（票 #28，2026-10-03 决策）。

## Considered Options

- **全量下推**（name/path/category 加 fast string 字段，tantivy 0.26 `order_by_string_fast_field`）：被否——schema 变更触发全量重建索引，为低价值列买单。
- **纯前端缓解**（保留 SORT_CAP=2000，只强化提示）：被否——mtime/size 在超 2000 条时是真错序（取相关度前 2000 再排时间），与 `PLAN.md:32`「修改时间排序」承诺冲突。

## Consequences

- 排序正确性是混合的：mtime/size 全结果集正确；name/dir/type 仅召回窗口内正确（UI 有提示）。
- IPC `SearchReq.sort` 枚举只认 `mtime | size`（+ `null` = 相关度），字符串排序键永不进后端；想让字符串列也全结果集正确，必须回来重开本 ADR（代价 = schema 重建）。
