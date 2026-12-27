# #339 预览首屏 / 滚动耗时证据（执行票 #350）

> 结论先行：在安静宿主下，真实构建的前端经 headless Chromium 实测（1 轮冷启动丢弃 + 3 轮热轮 × 4 场景 = 12 个热轮），**前端热路径代理口径下首窗最慢 53.0ms（DOM 提交最慢 12.6ms），>100ms 长任务 0 次、最长 85ms**；50,000 行 × 6 列 xlsx 级表格全程只保留 ≤71 个 DOM 行、100 个窗口追加最慢 DOM 提交 36.9ms，不存在全量重绘。**覆盖边界**：本证据只测前端热路径（mock IPC + 浏览器合成数据），不含后端 xlsx 整簿解析 / 文本抽取与真实 Tauri IPC，因此不等于完整首屏端到端 ≤300ms 达标；后端部分由 #338 负责。

## 1. 测量对象与环境

| 项 | 取值 |
|---|---|
| 被测构建 | 分支 `ticket/350-preview-perf-evidence` HEAD `8a24966c` 的 `npm run build` 产物（`frontend/dist`，Vue 3 + Vite，未改产品代码；返工提交仅改测量脚本与证据文档，`frontend/` 与该提交完全相同，故最终 HEAD 的构建产物与本证据一致） |
| 浏览器 | Google Chrome for Testing 149.0.7827.55（`~/.cache/ms-playwright/chromium-1228/chrome-linux64/chrome`），`--headless=new --no-sandbox --disable-gpu` |
| 视口 / 运行时 | 1440×900；Node v26.13.0；`PerformanceObserver('longtask')` 阈值 50ms |
| 宿主噪声 | 主证据轮次 loadavg 1.18 → 1.39（1 分钟均值；5/15 分钟 3.34→2.65 / 5.73→5.12，见 raw JSON `env.loadAvgStart` 与 `loadAvgEnd`） |
| IPC 模拟 | 仅替换 `window.__TAURI_INTERNALS__.invoke` 以注入数据；每次命令固定 2ms 延迟模拟 Tauri 传输地板；数据集在页面启动时预生成，`measureStart` 之前的观察项全部过滤（mock 预生成耗时 7.0–108.9ms，不计入产品热路径，见 raw JSON `mockSetupMs`） |
| 入口 | 真实用户路径：`search` 返回 1 条结果 → 输入框填「报告」并点击 `#q-go` → 点击 `#table-rows .row[data-idx="0"]` → App.vue 调 `PreviewPane.open(path, ext)`，后续全部为产品 Vue 代码与虚拟滚动 |

数据规模（对齐 `crates/core/src/preview.rs` 的真实常量 `TABLE_WINDOW_ROWS = 500`、`PREVIEW_CHUNK = 256 KiB`）：

- 表格：50,000 行 × 6 列（100 个 500 行窗口），每格含中文短文本与编号；每 4000 行 1 处命中 + 尾部 1 处，共 13 行含搜索词「报告」。
- 大文本：60,000 行、3,466,990 字节（3.31 MiB），按 256 KiB 行边界切为 14 个 `disk` 块；每 4000 行 1 处命中 + 尾部 1 处，共 15 行含「报告」（far / near 两档）。
- 命中位置两档：`near` = 首个命中在首窗（行 7 / 行 5），`far` = 首个命中在 50,000 行表的第 49,800 行 / 60,000 行文本的第 59,990 行，用于验证 `open()` 不被 `locateFirstMatch` 阻塞、后台流式加载不冻结首窗。

## 2. 方法与指标定义

复现脚本（新增、无新依赖、不落大数据文件）：

```sh
cd <worktree>
export PATH=/home/inner/.local/node-v26.13.0/bin:$PATH
npm ci --offline && npm run build
node scripts/measure-preview-perf.mjs   # 默认输出到 /tmp/rstxt-preview-perf-results.json
PREVIEW_OUT=docs/benchmarks/preview-perf-evidence-raw.json node scripts/measure-preview-perf.mjs
```

脚本在临时目录启 HTTP 服务承载 `frontend/dist` + 注入的 `scripts/preview-perf-harness.js`，通过 CDP 驱动 Chrome；每场景执行 1 轮冷启动（丢弃）+ 3 轮热轮，四场景 × 四轮共 16 次页面加载。每轮依次三个相位：

1. **首窗**：从 `PreviewPane.open` 触发的结果行点击开始，记录 `invoke` 返回前的到达时刻 `firstArrivalAt`（即模拟后端首窗数据到达）。MutationObserver 记录 `#preview-body` 首次出现渲染行的 DOM 提交时刻；随后一帧 rAF 回调作为「可绘制」代理。`arrivalToPaint = rAF时刻 − firstArrivalAt`、`clickToPaint = rAF时刻 − 点击时刻`。
2. **滚动**：沿 `#preview-body` 的 `scrollHeight` 等分 60 步，每步设置 `scrollTop` 后等 2 帧 rAF，记录每步 2 帧耗时与 DOM 行数；`PerformanceObserver('longtask')` 持续记录 >50ms 任务。
3. **窗口追加**：反复把 `scrollTop` 跳到已加载内容末端触发 `maybePrefetch`，直到 EOF（表格 100 窗、文本 14 块）；每次 `invoke` 返回时打 `lastArrivalAt`，MutationObserver 按到达批次记录 `DOM提交耗时 = mutation时刻 − lastArrivalAt`，取该相位最大值 `append.domCommitMaxMs`。

原始轮次记录中的 `longtasks` 为三个相位合并后的长任务原始条目，`longtasksOver100` / `longtasksOver50` 为其中 >100ms / >50ms 的条数；`append.arrivals` 为累计数据到达次数（表格 100 窗 / 文本 14 块）。汇总 `summary` 全部由这些真实字段计算得出；`cv` 为变异系数 `sd / mean × 100%`。以上数字全部由页面 `performance.now()` 实测后经 CDP `returnByValue` 取回，无任何硬编码常量。逐轮原始数值见 `docs/benchmarks/preview-perf-evidence-raw.json`，该文件由 `scripts/measure-preview-perf.mjs` 实跑直接生成。

## 3. 热轮原始结果（3 轮，冷轮已丢弃）

### 3.1 汇总（min / mean / max / sd / cv%，单位 ms）

| 场景 | 首窗 arrival→DOM提交 | 首窗 arrival→可绘制 | 点击→可绘制 | 窗口追加最慢 DOM提交 | 滚动 2 帧最慢 | 最长长任务 | >100ms / >50ms 任务数 | DOM 行峰值 | 累计到达次数 |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| table-far（50k 行，命中在尾） | 9.1 / 9.50 / 9.7 / 0.35 / 3.65 | 20.5 / 21.00 / 21.8 / 0.70 / 3.33 | 26.0 / 27.13 / 27.9 / 1.00 / 3.69 | 10.7 / 20.53 / 36.9 / 14.27 / 69.50 | 54.5 / 62.10 / 77.1 / 12.99 / 20.92 | 59 / 68.33 / 75 / 8.33 / 12.19 | 0 / 49 | 71 | 100 |
| table-near（50k 行，命中在首窗） | 8.9 / 10.23 / 12.6 / 2.06 / 20.08 | 19.1 / 22.20 / 26.0 / 3.50 / 15.78 | 24.6 / 28.57 / 33.2 / 4.34 / 15.19 | 13.4 / 21.37 / 36.0 / 12.69 / 59.39 | 37.8 / 39.50 / 40.9 / 1.57 / 3.98 | 79 / 81.33 / 85 / 3.21 / 3.95 | 0 / 48 | 71 | 100 |
| text-far（3.31 MiB，命中在尾） | 7.5 / 8.17 / 8.5 / 0.58 / 7.07 | 45.0 / 49.57 / 53.0 / 4.12 / 8.31 | 60.9 / 66.10 / 70.0 / 4.69 / 7.09 | 7.2 / 7.87 / 8.4 / 0.61 / 7.77 | 55.5 / 68.97 / 94.5 / 22.12 / 32.08 | 0 / 41.33 / 70 / 36.68 / 88.74 | 0 / 3 | 76 | 14 |
| text-near（3.31 MiB，命中在首窗） | 7.8 / 7.87 / 8.0 / 0.12 / 1.47 | 27.4 / 28.33 / 29.1 / 0.86 / 3.04 | 44.7 / 44.97 / 45.4 / 0.38 / 0.84 | 7.2 / 7.47 / 7.9 / 0.38 / 5.07 | 53.4 / 59.53 / 66.1 / 6.36 / 10.68 | 0 / 18.33 / 55 / 31.75 / 173.21 | 0 / 2 | 76 | 14 |

注：`text-far` 的 arrival→可绘制 比 DOM 提交多约 41ms，来自该轮 rAF 调度间隔而非 Vue 计算；因此同时给出 DOM 提交与 rAF 可绘制两个口径。窗口追加与最长长任务的 CV 较高（最高 88.74%），样本仅 3 轮，应按波动区间而非均值单点解读。

### 3.2 逐轮明细（热轮 2/3/4；单位 ms）

| 场景 · 轮 | 首窗 arrival→DOM | 首窗 arrival→可绘制 | 窗口追加最慢 DOM提交 | 滚动 2 帧最慢 | 最长长任务 | >50ms 任务数 |
|---|---:|---:|---:|---:|---:|---:|
| table-far · 2 | 9.1 | 20.5 | 10.7 | 54.5 | 59 | 14 |
| table-far · 3 | 9.7 | 21.8 | 14.0 | 54.7 | 71 | 7 |
| table-far · 4 | 9.7 | 20.7 | 36.9 | 77.1 | 75 | 28 |
| table-near · 2 | 8.9 | 19.1 | 13.4 | 40.9 | 79 | 20 |
| table-near · 3 | 12.6 | 26.0 | 36.0 | 37.8 | 85 | 20 |
| table-near · 4 | 9.2 | 21.5 | 14.7 | 39.8 | 80 | 8 |
| text-far · 2 | 8.5 | 53.0 | 8.4 | 94.5 | 0 | 0 |
| text-far · 3 | 8.5 | 50.7 | 8.0 | 56.9 | 70 | 2 |
| text-far · 4 | 7.5 | 45.0 | 7.2 | 55.5 | 54 | 1 |
| text-near · 2 | 7.8 | 27.4 | 7.3 | 53.4 | 55 | 2 |
| text-near · 3 | 7.8 | 29.1 | 7.2 | 59.1 | 0 | 0 |
| text-near · 4 | 8.0 | 28.5 | 7.9 | 66.1 | 0 | 0 |

四场景全部无 console error / unhandledrejection（raw JSON 所有轮次 `errors: []`）。现有纯函数断言 `frontend/test/preview-derive.test.ts:194-218`（500 行增量派生 <100ms）与本次 DOM 级实测互相印证。

## 4. 对照 #339 验收口径（仅前端热路径代理口径）

| 验收口径 | 实测（mock IPC + 浏览器合成数据） | 判定 |
|---|---|---|
| 首窗数据到达后立即渲染，热路径 ≤300ms 量级，不等待 `locateFirstMatch` | 表/文本 arrival→DOM 提交 7.5–12.6ms；arrival→可绘制 19.1–53.0ms；点击→可绘制 24.6–70.0ms。`far` 场景首个命中在文件尾部（第 49,800 行 / 59,990 行），首窗仍在 21.8 / 53.0ms 内可绘制，随后后台流式加载 100 窗 / 14 块才定位到命中 | **前端热路径代理口径达标**（≤300ms 量级）；非完整端到端首屏达标，见下方覆盖边界 |
| 滚动/追加无 >100ms 长任务 | 12 个热轮中 `>100ms` 长任务 **0 次**，最长 85ms（`table-near`）；`>50ms` 长任务表格场景 48–49 次、文本 2–3 次，仍有优化空间 | 安静宿主下前端代理口径达标；50–85ms 区间偏多，见遗留 |
| 50k 行 xlsx 级滚动不因全量 DOM 重绘/全量 `classifyLine` 卡顿 | 全程 DOM 行峰值 71 行（表）/ 76 行（文本），100 窗追加最慢 DOM 提交 36.9ms，60 步滚动中每轮最慢单步 2 帧耗时的均值 39.50–68.97ms（raw JSON `summary.*.maxTwoFrameScrollStepMs.mean`，即每轮 60 步取最慢一步、再对 3 轮求均值；逐轮 60 步全部步的真实均值仅 32.88–39.27ms，`rounds[].scroll.twoFrameElapsed.mean`，≈2 帧基线 32ms + 少量布局/调度；`text-far` 单步最慢 94.5ms 但该轮 0 次 >50ms 长任务，属 rAF/CDP 调度抖动） | 达标；DOM 规模与总行数解耦 |

**覆盖边界（不要外推为完整首屏达标）**：以上「达标」仅指前端热路径——即模拟后端数据到达 `firstArrivalAt` 之后的 Vue 渲染与虚拟滚动，IPC 以固定 2ms 延迟模拟，数据集为浏览器内合成。它**不含**后端 xlsx 整簿解析 / 每窗抽取、文本磁盘读取、真正的 Tauri IPC 传输与真实文件 I/O；因此不能用这 53.0ms 去对照 300ms 声称完整首屏达标。真机 Tauri 端到端验收需在后端耗时落地后另行实测。

## 5. 噪声、局限与遗留

- **小样本与波动**：每场景仅 3 个热轮，`maxWindowDomCommitMs` 与 `maxLongTaskMs` 的 CV 可达 69.50% / 173.21%（raw JSON `summary.*.cv`），结论以量级与上限为准，不代表任意负载下都无 >100ms 长任务。`>50ms` 长任务在表格场景仍有 48–49 次（最长 85ms），文本场景 2–3 次，后续可另开票优化。
- **后端边界**：50k 行 xlsx 的首次整簿解析与后续每窗解析耗时由后端执行票 #338 负责；本证据的 `firstArrivalAt` 取在模拟 IPC 返回前，因此首窗数字不含后端解析。若在真机 Tauri 上复测，应加上后端解析与 IPC 实际耗时再对比 300ms 总预算。
- **免手测**：UI/perf 证据类，无需在 `docs/manual-test-checklist.md` 新增 checkbox。
