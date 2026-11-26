# 多库合并查询基准（spec #219 / 票 #220）

> **状态：优化前基线（PRE-OPTIMIZATION BASELINE）**。本文件中的所有数字都来自**未修改任何查询路径与配置实现**的代码树，作为 #222（单库快路）与 #223（隔离库合并快路）的同条件对比参照。后续优化落地后请用完全相同的命令重跑，对比 `min_ms` / `median_ms`。

## 测量对象与环境

- 基准代码：**`2e16e21fe67db1b1ba0590a5dc920776a8751bad`**（`integration/219-multilib-query-perf` 起点）；测量时工作区仅新增本基准 harness 与本文档，**产品代码零改动**。
- 测量分支：`ticket/220-benchmark-baseline`（基于上述 SHA）。
- 被测接缝：`rstxt_core::search::search_with_total_multi(&[&IndexReader], query, opts)` —— 桌面端与只读 agent 共用的同一个公开入口。
- 平台：WSL2 / Ubuntu，`Linux 6.18.58.1-microsoft-standard-WSL2 x86_64`；AMD Ryzen 7 6800HS Creator Edition，16 逻辑核，7.4 GiB 内存。
- 工具链：Rust / Cargo `1.95.0`，`cargo run --offline --release`（release profile，优化开启）；vendored 依赖，零新依赖、零网络。
- 注意：WSL2 上与并发会话共享 CPU；个别 fuzzy 采样出现明显离群值，因此以 **min / median** 为准，不使用均值。

## harness 设计

工具：`crates/core/examples/multilib_bench.rs`（Cargo example，不进产品二进制）。

- 在 `tempfile::TempDir` 里按参数生成真实 on-disk Tantivy 索引库；路径为 `/bench/lib<local>/f<ordinal>.txt`，**跨库互不重复**，符合 #219「索引根互不相交」的目标不变量。
- 参数 `--locals N` = **就地库数量**；始终另有一个主库，因此传给合并函数的是 **N+1 个 reader**。覆盖 0 / 1 / 2 / 4，对应 reader 数 1 / 2 / 3 / 5。
- 查询形状：
  - `wide`：`基准样本`，**每个文档**都含该词，压满整个 fan-out、库内读回、跨库去重与最终排序。
  - `narrow`：`稀有标识`，**每库仅 1 个文档**含该词，测量快路的固定开销。
- 每次计时前做 **1 次未计入的 warm-up**（预热 mmap 页与 rayon 池）；每个采样都断言 `(hits.len(), total, total_is_lower_bound)` 与 warm-up 完全一致，否则基准直接失败。
- 查询选项固定：`SearchOptions { mode, limit: 20, offset: 0 }`。`limit` 是调用方窗口；合并函数内部按现状以 `num_docs` 读回每库全量命中，再在合并后取窗口。
- `--self-check` 在小语料上于同一公开接缝断言可观察结果（库文档数、`total`、窗口长度、路径唯一性），通过后才信任计时。已实测红→绿：把 `wide total` 期望从 `docs × readers` 改成 `+1` 时该检查以 rc=101 失败，恢复后通过。

## 复现命令

```sh
# 先跑自检
cargo run --offline --release -p rstxt-core --example multilib_bench -- --self-check

# 基线 A / B（docs=5000, runs=7）
cargo run --offline --release -p rstxt-core --example multilib_bench -- \
  --locals 0,1,2,4 --query both --mode precise --docs 5000 --runs 7
cargo run --offline --release -p rstxt-core --example multilib_bench -- \
  --locals 0,1,2,4 --query both --mode fuzzy  --docs 5000 --runs 7

# 基线 C：护栏压力（docs=25000 > SEARCH_GUARD=20000，runs=3）
cargo run --offline --release -p rstxt-core --example multilib_bench -- \
  --locals 0,1,2,4 --query wide --mode fuzzy --docs 25000 --runs 3
```

## 基线 A —— precise 模式，docs/lib = 5000，runs = 7

| locals | readers | query | min_ms | median_ms | per_run_ms | hits | total | lower_bound |
|---:|---:|---|---:|---:|---|---:|---:|---|
| 0 | 1 | wide   | 26 | 26  | 26, 26, 27, 27, 27, 26, 26     | 20 | 5,000  | false |
| 0 | 1 | narrow | 0  | 0   | 0 × 7                            | 1  | 1      | false |
| 1 | 2 | wide   | 55 | 56  | 60, 55, 56, 55, 56, 57, 59       | 20 | 10,000 | false |
| 1 | 2 | narrow | 0  | 0   | 0 × 7                            | 2  | 2      | false |
| 2 | 3 | wide   | 83 | 87  | 87, 89, 87, 83, 89, 87, 84       | 20 | 15,000 | false |
| 2 | 3 | narrow | 0  | 0   | 0 × 7                            | 3  | 3      | false |
| 4 | 5 | wide   | 139 | 147 | 165, 164, 152, 145, 140, 147, 139 | 20 | 25,000 | false |
| 4 | 5 | narrow | 0  | 0   | 0 × 7                            | 5  | 5      | false |

## 基线 B —— fuzzy 模式，docs/lib = 5000，runs = 7

| locals | readers | query | min_ms | median_ms | per_run_ms | hits | total | lower_bound |
|---:|---:|---|---:|---:|---|---:|---:|---|
| 0 | 1 | wide   | 48  | 49  | 49, 49, 49, 49, 48, 48, 48         | 20 | 5,000  | false |
| 0 | 1 | narrow | 0   | 0   | 0 × 7                                | 1  | 1      | false |
| 1 | 2 | wide   | 97  | 99  | 98, 100, 102, 99, 99, 99, 97         | 20 | 10,000 | false |
| 1 | 2 | narrow | 0   | 0   | 0 × 7                                | 2  | 2      | false |
| 2 | 3 | wide   | 153 | 157 | 155, 158, 154, 153, 157, **311, 367** | 20 | 15,000 | false |
| 2 | 3 | narrow | 0   | 0   | 0 × 7                                | 3  | 3      | false |
| 4 | 5 | wide   | 256 | 266 | **528, 670, 665**, 266, 256, 266, 260 | 20 | 25,000 | false |
| 4 | 5 | narrow | 0   | 0   | 0 × 7                                | 5  | 5      | false |

加粗采样是离群值（同机并发负载），不参与 min / median 的口径选择。

## 基线 C —— 护栏压力：fuzzy 宽命中，docs/lib = 25000，runs = 3

每库 25,000 个文档 **超过 `SEARCH_GUARD = 20,000`**，因此现状代码的每库读取窗口 = `num_docs = 25,000`，合并端需处理 25,000×readers 行；这正是 #223 改为「每库 top-20k + total 直接求和」后应发生变化的场景。

| locals | readers | min_ms | median_ms | per_run_ms | hits | total | lower_bound |
|---:|---:|---:|---:|---|---:|---:|---|
| 0 | 1 | 334  | 344  | 349, 344, 334     | 20 | 25,000  | false |
| 1 | 2 | 682  | 684  | 684, 688, 682     | 20 | 50,000  | false |
| 2 | 3 | 1003 | 1005 | 1003, 1005, 1024  | 20 | 75,000  | false |
| 4 | 5 | 1709 | 1742 | 1742, 1709, 1794  | 20 | 125,000 | false |

## 读数说明 / 对比口径

- **宽命中随库数近线性增长**：precise 从 26ms（1 reader）到 147ms（5 readers），fuzzy 从 49ms 到 266ms，护栏压力场景从 344ms 到 1742ms。现状是逐库串行 fan-out + 全量读回 + 跨库 `HashMap`/`HashSet` 去重 + 全量排序，库越多越慢。
- **窄命中固定开销 ≈ 0ms**（<1ms 分辨率下测不到）：单库命中少时合并路径不构成瓶颈。
- 优化后同条件重跑的对比表（#222 已填；#223 行待填）：

| 场景 | 优化前 median_ms | 优化后 median_ms | 备注 |
|---|---:|---:|---|
| precise, locals=0, wide | 26 | **23** | #222 单库快路已消除合并开销 |
| fuzzy, locals=0, wide | 49 | **44** | #222 单库快路（同条件新增行） |
| fuzzy, docs=25000, locals=0, wide | 344 | **296** | #222 护栏压力单库（同条件新增行） |
| precise, locals=4, wide | 147 |  | #223 不相交合并 |
| fuzzy, docs=25000, locals=4, wide | 1742 |  | #223 每库 top-20k 边界 |

- 对比时必须保持 `--docs`、`--runs`、`--mode`、`--query`、`--locals` 一致；工具输出标签是中性的（`#220 multilib_bench`），「优化前」标记只在本文件里，避免优化后重跑仍误标。

### #222 单库快路实测（优化后）

- 测量代码：**`6239078409539d73dba41cf1c5256f9d9de2a333`**（`perf(core): add single-reader fast path to multi search (#222)`）；工作区只新增本节对比数字与手测清单 AI 节，查询实现即该提交内容。
- 平台 / 条件：与上文「优化前」基线完全相同（WSL2 / Ubuntu `Linux 6.18.58.1-microsoft-standard-WSL2 x86_64`，Rust 1.95 release，`cargo run --offline --release`，docs=5000 / runs=7 或 docs=25000 / runs=3，warmup=1）；重跑前 `--self-check` 通过。
- 复现命令（与基线文档逐字一致，仅 `--locals 0`）：

```sh
cargo run --offline --release -p rstxt-core --example multilib_bench -- --self-check
cargo run --offline --release -p rstxt-core --example multilib_bench -- \
  --locals 0 --query both --mode precise --docs 5000 --runs 7
cargo run --offline --release -p rstxt-core --example multilib_bench -- \
  --locals 0 --query both --mode fuzzy  --docs 5000 --runs 7
cargo run --offline --release -p rstxt-core --example multilib_bench -- \
  --locals 0 --query wide --mode fuzzy --docs 25000 --runs 3
```

| 场景 | 优化前 min / median | 优化后 min / median | 优化后 per_run_ms | hits / total / lower_bound |
|---|---:|---:|---|---|
| precise, docs=5000, wide | 26 / 26 | **23 / 23** | 23, 23, 25, 25, 23, 23, 24 | 20 / 5,000 / false |
| precise, docs=5000, narrow | 0 / 0 | 0 / 0 | 0 × 7 | 1 / 1 / false |
| fuzzy, docs=5000, wide | 48 / 49 | **44 / 44** | 44 × 7 | 20 / 5,000 / false |
| fuzzy, docs=5000, narrow | 0 / 0 | 0 / 0 | 0 × 7 | 1 / 1 / false |
| fuzzy, docs=25000, wide | 334 / 344 | **294 / 296** | 297, 294, 296 | 20 / 25,000 / false |

- 读数：单库宽命中 precise 中位数 26→23ms（≈12%）、fuzzy 49→44ms（≈10%）、护栏压力 344→296ms（≈14%）；窄命中仍在 <1ms 分辨率下测不到，符合预期。全部场景的 `hits` / `total` / `lower_bound` 与优化前逐项一致，证明快路只削开销、不改语义。
- min / median 口径与基线一致（同机并发负载，不取均值）；本次三组测量无离群值，未剔除任何采样。
- 本基准是**人工可复现验收**，不进 CI（时序易抖，CI 上会 flaky）；不设性能百分比门槛。
