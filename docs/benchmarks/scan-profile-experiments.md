# 首轮扫描性能实验链（决策 #264 → 执行 #287）

> 状态：实验与裁定已完成，相关票据全部关闭。所有数字均来自 Windows 原生 release 构建（MSVC）开启 `RSTXT_PROFILE=1` 后写入 `<数据目录>/logs/scan-profile.log` 的实测；原始结果文件位于 `D:\tmp\rstxt-*-profile-results*.txt`、`D:\tmp\rstxt-ab-results.txt`（临时目录，不在仓库）。本文件是长期归档；复现方法见文末。

## 测量对象与环境

- 平台：Windows 11 原生 release（`rstxt-app.exe`，内嵌 `frontend/dist`，非 WSLg）；源码由 WSL 工作树复制到 `D:\tmp\rstxt-verify-src` 后 MSVC 构建。
- 语料 A（生成集）：`D:\tmp\rstxt-profile`，500 个混合类目文件，含少量大文本/CSV 压长尾；每次实验用全新 `RSTXT_HOME`。
- 语料 B（真实集）：`D:\work\材料`，207 文件，含多个大 PDF（单文件抽取约 120–270ms）。
- 埋点：`RSTXT_PROFILE=1`；阶段 walk / admit / extract / index / registry / commit / emit，#282 起 commit 再拆 `commit_tantivy` / `commit_sqlite`。每阶段记 Duration、次数与最慢 Top-10。
- runner：`run-*-profile.ps1`（`D:\tmp\rstxt-verify-src`），每次新数据目录 + `config.toml` + `RSTXT_PROFILE=1`，轮询 meta.db 计数稳定判定扫描结束，并采样 `PeakWorkingSet64`。
- 结果判读：单轮对比必须超过噪声（见「噪声与判定阈值」）；首轮冷启动离群值必须丢弃或预热。

## 实验链总表（生成 500）

| 阶段 | 票 | 改动 | 总耗时 | 关键结论 |
|---|---|---|---:|---|
| 基线 | #277 | 阶段埋点，无优化 | 4910.1ms | registry 3168.3ms（65%）为最大项 |
| 批事务 | #278 | 200-op 显式 BEGIN/COMMIT；NORMAL | 3648.3 / 4109.7ms | registry 3168→29ms；开销搬到 commit |
| PERSIST | #280 | journal_mode=PERSIST | 4034.5ms | 落在 #278 波动区间；无增益，WAL 因 #106 弃用 |
| 归因 | #282 | commit 子阶段计时 | 4025.3ms | commit 99.6% 是 Tantivy，SQLite 仅 14.6ms |
| 提交频率 | #284 | COMMIT_EVERY 200→1000 | 3713.5ms（-7.7%） | 次数 3→1 但单次 1083→2815ms；未达 ≥30% |
| writer 配置 | #286 | 4 线程 / 64MB | 1623.7ms（-56% 对基线） | 首个可复现改善；8t/128MB 仅再省 6% |
| 并行抽取 | #287 | 4/2 worker + 有界队列 | 1282.3 / 1428.7ms | 单轮看似更快；交替 A/B 证明 extract 无加速 |

## 逐阶段数据

### 1. 基线（#277，run `1796663567204-5276`）

| 阶段 | 生成 500 | 真实 207（run `1796663322291-24240`） |
|---|---:|---:|
| walk | 9.4ms | 5.3ms |
| admit | 172.9ms | 274.5ms |
| extract | 620.0ms | 1383.7ms |
| index | 25.2ms | 5.6ms |
| registry | 3168.3ms | 1357.7ms |
| commit | 898.1ms | 83.7ms |
| emit | 0.2ms | 0.1ms |
| **总耗时** | **4910.1ms** | **3124.2ms** |

根因：全仓无 `journal_mode` / `synchronous` PRAGMA，`Registry::open` 默认 rollback journal + FULL；每条写入独立自动提交，每文件付 fsync。

### 2. #278 批事务与 #280 PERSIST

- #278：`Registry` 加显式 BEGIN/COMMIT/ROLLBACK，`synchronous=NORMAL`，200 ops 一批；`commit_timed` 先 Tantivy 后 SQLite，失败整批回滚。registry 3168.3→30.9/29.4ms；commit 898.1→2813.6/3216.4ms。
- #280：WAL 因只读 agent 打开会创建 `-wal`/`-shm`、破坏 #106「数据目录零写入」契约而弃用（实测 `cli_mcp` e2e 由 PASS 转 FAIL）；改 PERSIST 后 commit 3216.4→3145.2ms、总耗时 4109.7→4034.5ms，仍在波动区间。附带修复：应用自身 `meta.db` 边车文件不得进覆盖账（`is_db_artifact` 守卫）。

### 3. #282 commit 归因

| 样本 | run | commit | commit_tantivy | commit_sqlite |
|---|---|---:|---:|---:|
| 生成 500 | `1796741021117-20984` | 3263.9ms | 3249.3ms（n=3，99.6%） | 14.6ms |
| 真实 207 | `1796740775449-24956` | 274.8ms | 264.2ms（n=2，96%） | 10.6ms |

结论：commit 几乎全是 Tantivy；此前针对 SQLite journal 的 WAL/PERSIST 自然无效。

### 4. #284 提交频率（COMMIT_EVERY 200→1000）

| 样本 | 基线 run / 总耗时 | 候选 run / 总耗时 | commit_tantivy |
|---|---|---|---|
| 生成 500 | `1796741021117-20984` / 4025.3ms | `1796743588998-3976` / 3713.5ms | 3249.3(n=3) → 2815.4ms(n=1) |
| 真实 207 | `1796740775449-24956` / 2814.6ms | `1796743343639-1260` / 1802.4ms | 264.2(n=2) → 187.0ms(n=1) |

生成集仅 -7.7%，未达 ≥30%。单次 Tantivy commit 从约 1083ms 涨到 2815ms，说明成本随文档数近线性（约 5.6ms/文档），降频率只省固定开销。

### 5. #286 writer 线程 / 内存预算实验

| 配置 | 生成 500 总耗时 | commit_tantivy | 峰值工作集 |
|---|---:|---:|---:|
| 1 线程 / 15MB（#284） | 3713.5ms | 2815.4ms | 未采样 |
| 2 线程 / 64MB | 1937.7–2134.6ms | 1196.6–1323.6ms | 208MB |
| **4 线程 / 64MB（最终）** | **1623.7ms** | **634.8ms** | 212MB |
| 8 线程 / 64MB | 启动失败 | — | — |
| 8 线程 / 128MB | 1525.3ms | 484.6ms | 251MB |

8t/64MB 失败原因：Tantivy 要求每线程 arena ≥15MB，64/8=8MB 不足，app 在 setup 期 panic。8t/128MB 仅再省约 6% 却多 39MB，故取 4t/64MB 为收益/内存拐点。

### 6. #287 并行抽取（最终证伪）

实现：admit 留在主线程；extract 交 worker + `mpsc::sync_channel` 有界队列；结果回主线程单点写 indexer/registry；#55 取消在批次边界，worker drain 完队列再退；`RSTXT_EXTRACT_WORKERS` 环境变量 0=串行 / 4=并行，用于同一二进制 A/B。

单轮结果：4 worker 生成集 1282.3ms（extract 830.8、commit 434.0）、真实集 1792.4ms（extract 1675.4）；2 worker 生成集 1428.7ms（extract 862.9）、真实集 1556.5ms（extract 1456.0）。

**噪声基线**（串行 4t/64MB，生成集 3 轮独立数据目录，run `1796824335293-12788` / `1796824578939-11068` / `1796824824261-11844`）：

| 指标 | 均值 | 范围 | 标准差 | CV |
|---|---:|---:|---:|---:|
| 总耗时 | 1769.7ms | 1604.4–1891.3 | 121.2 | 6.8% |
| extract | 1010.9ms | 884.5–1172.3 | 120.1 | 11.9% |
| commit | 587.6ms | 527.0–665.5 | 57.8 | 9.8% |
| commit_tantivy | 582.6ms | — | 58.1 | 10.0% |
| commit_sqlite | 5.0ms | 4.8–5.3 | 0.2 | 4.6% |
| registry / admit / index / walk | 29.8 / 87.6 / 30.3 / 8.9ms | — | — | — |

峰值工作集 217.6 / 238.6 / 223.6MB。

**交替 A/B**（同一二进制，顺序 S1 P1 S2 P2 S3 P3，各独立数据目录，证据 `D:\tmp\rstxt-ab-results.txt`）：

| 轮次 | 模式 | 总耗时 | extract | commit | admit | 峰值 |
|---|---|---:|---:|---:|---:|---:|
| S1 | 串行 | 2211.8 | 1286.8 | 667.1 | 149.8 | 214.6MB |
| P1 | 4 worker | 1489.6 | 647.6 | 813.6 | 76.0 | 261.6MB |
| S2 | 串行 | 1416.3 | 652.2 | 638.3 | 64.1 | 252.0MB |
| P2 | 4 worker | 1372.1 | 637.6 | 709.8 | 74.5 | 268.6MB |
| S3 | 串行 | 1433.8 | 660.3 | 649.1 | 62.5 | 250.8MB |
| P3 | 4 worker | 1413.1 | 690.5 | 695.9 | 75.6 | 263.5MB |

S1 为冷启动离群（约为后两轮 2 倍），丢弃后热轮：

| 指标 | 串行均值（S2/S3） | 并行均值（P2/P3） | 差异 |
|---|---:|---:|---:|
| 总耗时 | 1425.1ms | 1392.6ms | -2.3% |
| extract | 656.3ms | 664.1ms | +1.2%（无加速） |
| commit | 643.7ms | 702.9ms | +9.2%（更慢） |
| admit | 约 63ms | 约 75ms | 更慢 |
| 峰值工作集 | 214–252MB | 261–268MB | +15–20MB |

结论：并行抽取对 extract 无加速，反而增加提交/内存开销。单轮「并行更快」是冷启动方差误读。实现已回退，仅保留无害的 `extract_and_store` → 纯抽取 + `store_extracted` 拆分。

## 噪声与判定阈值

- 总耗时 1σ≈121ms（6.8%）、extract 1σ≈120ms（11.9%）、commit 1σ≈58ms（9.8%）。
- 单轮对比需 ≥2σ（总耗时约 14%）才可信；更稳妥用交替 A/B 多轮或同条件下 ≥3 轮取中位数。
- 首轮冷启动可使 extract 翻倍（S1 1286.8ms vs 后续约 656ms）；任何实验必须预热或丢弃首轮。

## 当前最终配置与落地 commit

- 写侧：`synchronous=NORMAL` + `journal_mode=PERSIST` + 200→1000 ops 显式批事务；先 Tantivy 后 SQLite 提交，失败整批回滚；应用自身 db 边车文件不进覆盖账。
- 索引：Tantivy writer 4 线程 / 64MB；`COMMIT_EVERY=1000`；抽取串行。
- 生成集首扫总耗时相对原基线 4910.1→1623.7ms（约 -67%）；真实集 3124.2→约 1630ms。
- 落地 commit：`b8c8e137`（实现）、`444b6e8a`（基线）、`91c2a7d0`（手测勾验）、`e8ef6fe4`（回退并行）、`cb3ab56c`（A/B 归档）。
- 票据：本链决策票与多数执行票已关闭；执行票 #278（SQLite 批事务 + PERSIST）仍 OPEN，其工作已随上述 commit 落地，待单独结案。

## 复现方法（要点）

1. 用当前源码构建 Windows 原生 release（从 WSL 复制到 `D:\tmp\rstxt-verify-src`，MSVC `cargo build --offline --release -p rstxt-app`）。
2. 每个采样用全新 `RSTXT_HOME`：`config.toml` 设 `include_roots` 为生成集或真实集，`watch_enabled=false`，`scan_interval="daily"`。
3. 设 `RSTXT_PROFILE=1` 启动 release 二进制；轮询 `meta.db` 的 `files` 计数稳定后停止进程（比依赖日志行更可靠）。
4. 读取 `<RSTXT_HOME>/logs/scan-profile.log` 的 `elapsed_us` 与各阶段 `us=`；同时记录 `PeakWorkingSet64`。
5. 至少 3 轮并丢弃首轮；比较时用中位数/均值±σ，不用单轮极值。
6. A/B 实验用同一二进制 + 环境变量切换，避免构建差异；顺序交替（S/P/S/P/…），按轮配对比较。
