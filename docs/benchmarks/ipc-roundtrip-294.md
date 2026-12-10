# 搜索 IPC 往返分段定位（决策 #294 → 执行 #295）

> 状态：**定位手段已落地；Windows 原生 release 实测基准待交接运行。** 本文只记录已交付的埋点、预声明阈值与复现方法。在拿到 `D:\tmp\rstxt-ipc-bench-*\summary.txt` 前，任何分段数字都不填写、不推算、不编造；WSL 静态闸门不能代替 Windows 实测。

## 1. 动机（#293 既有实测，引用非本票测量）

- 真实语料 `D:\work\材料`（263 文件 / 50.9 MB），Windows 原生 release。
- 前端 `submit_to_ipc` 13–23ms，后端 `wall_ms`（core 查询）只有 2–4ms；0 命中与 186 命中的 `submit_to_ipc` 同为 ~14ms（见 issue #293 与原始日志 `D:\tmp\rstxt-290-front.log`，临时目录）。
- 这条已间接否定「载荷大小 / 序列化」是固定开销主体（#294 定案把 C 分支降级），但当时所有测量量都是混合量，没有任何分段能指认那 ~14ms。

## 2. 本次交付的埋点

### 2.1 后端（`crates/app/src/ipc.rs`，`RSTXT_SEARCH_PROFILE=1`）

在 `<RSTXT_HOME>/logs/search-profile.log` **同一行行尾**追加 4 个 token；#290 既有 token 的名称、顺序、语义一律不动：

| token | 含义 | 计时窗口 |
|---|---|---|
| `reload_us` | `readers.reload_all()` | `search` 命令内、readers 锁持有期 |
| `opts_us` | `build_opts` + `export_terms` | core 查询之前 |
| `hits_us` | `hits.iter().map(HitOut::from)` | core 查询之后、DTO 构造 |
| `serde_us` | 对同一 `SearchOut` 干跑一次 `serde_json::to_vec` 后丢弃 | 线上序列化成本的上界估计 |

`wall_ms` 语义不变（仍 = core 查询）。gate 关闭时无额外 `Instant::now()`、无新分配（所有新计时都走 `profiled.then(Instant::now)`）。输出是 append-only：新 token 在 `libN=…` 段之后，旧解析器按前缀读取不受影响。

### 2.2 前端（`?profile=1` 或 localStorage `rstxt-search-profile=1`）

- `submit_to_ipc` 保留作总量（起点与 detail 不变）；新增两行：
  - `dispatch` — 从 `tSubmit`（`patch({loading:true})` 之前取）起算、到 `invokeSearch()` 调用前，**只量 loading 态 patch 的渲染耗时**；
  - `ipc_roundtrip` — `invokeSearch()` 起到 resolve。
  - 恒等式：`submit_to_ipc ≈ dispatch + ipc_roundtrip`。
- `ipc_floor` — gate 开时 `invoke("ping")` 的往返（零工作量命令）。与搜索**前后交替**采样：`floorProbeFirst(turn)` 奇数轮 ping 在搜索前、偶数轮在搜索后，剥离「空闲后第一条更贵」对地板的系统性偏差。探针失败被吞掉，绝不进入结果态的 `patch` / `renderEmpty`（`runFloorProbe`）。
- 新增阶段的纯策略有单测（`frontend/test/search-profile.test.ts`）；交替函数的纯性质可在无 WebView 环境验证。

## 3. 预声明判决阈值（#294 定案，先于数据固定）

记缺口 `G = ipc_roundtrip − wall_ms`，σ 取 ≥3 轮实测标准差（首轮冷启动丢弃）。

1. **运输地板同价**：若 `|ipc_floor − ipc_roundtrip| < 1σ` → 运输地板是主因。**不改契约、不动 DTO、不做传输改造**，按 D 收口，在此记负结果。
2. **后端段达标**：某段 `≥ 0.3 × G` 且改动后降幅 `> 2σ` → 修那段：
   - `reload_us` 达标 → 在 `crates/core/src/library_set.rs` 加 commit 代际门控（service 提交时递增，reader 代际一致即跳过 reload），**search 与 preview 两个读面共用**；
   - `serde_us` / 载荷达标 → 另开票评估裁 `ext_group`（前端由 `ext` 推导），本轮不改契约，只给线载荷上界数字。
3. **dispatch 占大头** → 只修前端 loading 渲染，不动传输。
4. `< 1σ` 的差异一律视为噪声；单一轮次不称稳定。

## 4. 测量设计（待运行）

- 平台：Windows 11 原生 release（MSVC，`target\release\rsTxtSearcher.exe`，内嵌 `frontend/dist`，非 WSLg、非 devUrl）。
- 语料：`D:\work\材料`（263 文件），专用 `RSTXT_HOME = D:\tmp\rstxt-ipc-bench-*\home`。
- 查询集：沿用 #293 的 `公司` / `的` / `项目`，补一条 0 命中 `zzzqqqxxx`；每查询 ≥3 轮（脚本默认 4，首轮丢弃），记录实际 hits。
- 门控：后端 `RSTXT_SEARCH_PROFILE=1`，前端注入 `localStorage["rstxt-search-profile"]="1"`；同一查询同时产出 `search-profile.log` 行与 `[search-profile]` console 行。
- 采集：脚本注入的 `console.info` wrapper 把 `[search-profile]` 行 POST 到本地 `127.0.0.1:18765/log`，写入 `front.log`；`backend.log` 从 `search-profile.log` 复制。仓库 `frontend/dist` 在构建后已还原，注入只存在于基准 exe。

### 4.1 逐轮逐段数据表（模板 — 待填）

| 轮 | 查询 | hits | wall_ms | reload_us | opts_us | hits_us | serde_us | dispatch | ipc_roundtrip | ipc_floor | submit_to_ipc |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|

### 4.2 汇总表（模板 — 待填）

| 查询 | 指标 | mean | min | max | sd | CV |
|---|---|---:|---:|---:|---:|---:|

## 5. 判决

**未出。** 无 Windows 原生实测数据，按常驻令不编造、不以静态闸门代替实测。拿到结果后按第 3 节阈值逐项填写；若全部未命中，按 D 收口并在此记负结果（运输地板同价 / 各段均 < 缺口 30% 且无 >2σ 降幅）。

本轮**未改** `crates/core/src/library_set.rs`，也未改 `preview` 读面：commit 代际门控只在 `reload_us` 命中阈值后才实施，当前没有证据支撑这一改动。

## 6. 复现步骤

1. 把 #295 改动同步到 Windows 检出 `D:\dev\rsTxtSearcher`，确认 `git log` 含本票提交。
2. PowerShell（管理员非必需）运行：
   ```powershell
   powershell -ExecutionPolicy Bypass -File scripts\run-ipc-roundtrip-bench.ps1
   ```
   脚本会 `npm run build` → 注入 collector → `npm run tauri build` → 还原 `dist` → 用专用 `RSTXT_HOME` 启动 release exe。
3. 等语料首轮扫描完成（状态 watching），按屏幕提示对 `公司` / `的` / `项目` / `zzzqqqxxx` 各按 Enter `Rounds` 次（首轮丢弃）。
4. 回到 PowerShell 按 Enter 停止；读 `<OutDir>\summary.txt`、`front.log`、`backend.log`，把逐轮数据填回第 4.1 节。
5. 原始日志留在 `D:\tmp`；本文件只保留汇总与结论。

## 7. 已知限制 / 遗留

- WSL 无法运行 Windows 原生 WebView2；本票在 WSL 只有静态闸门（cargo test / clippy / npm build / node --test），实测由用户运行脚本交接、agent 读结果文件。
- 前端 console 采集依赖注入的 fetch POST，只有基准 exe 含该注入；仓库 dist 已在构建后还原，不影响正常构建。
- `serde_us` 是 `serde_json::to_vec` 的上界估计，不等于 Tauri IPC 传输层的真实编码成本，只用于横向比较。
- 未新增 `docs/manual-test-checklist.md` checkbox：本票交付物是基准文档与埋点，UI 变更按 2026-12-09 常驻令免手测；Windows 实测走脚本交接。
