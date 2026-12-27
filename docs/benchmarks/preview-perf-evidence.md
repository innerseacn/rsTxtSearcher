# #339 预览首屏 / 滚动耗时证据（执行票 #350）

> 结论先行：在安静宿主下，真实构建的前端经 headless Chromium 实测（1 轮冷启动丢弃 + 3 轮热轮 × 4 场景 = 12 个热轮），**首窗热路径最慢 50.9ms（DOM 提交最慢 9.9ms）≤ 300ms 量级**；**>100ms 长任务 0 次，最长 92ms**；50,000 行 × 6 列 xlsx 级表格全程只保留 ≤71 个 DOM 行、100 个窗口追加最慢 DOM 提交 35.4ms，不存在全量重绘。高 CPU 争用（loadavg 5.6–9.7）下复测出现过 100–4095ms 的长任务尖峰，见「噪声与遗留」。本证据只覆盖前端热路径，不含后端 xlsx 解析 / 文本抽取（#338 后端执行票）。

## 1. 测量对象与环境

| 项 | 取值 |
|---|---|
| 被测构建 | 分支 `ticket/350-preview-perf-evidence` HEAD `52e75975` 的 `npm run build` 产物（`frontend/dist`，Vue 3 + Vite，未改产品代码） |
| 浏览器 | Google Chrome for Testing 149.0.7827.55（`~/.cache/ms-playwright/chromium-1228/chrome-linux64/chrome`），`--headless=new --no-sandbox --disable-gpu` |
| 视口 / 运行时 | 1440×900；Node v26.13.0；`PerformanceObserver('longtask')` 阈值 50ms |
| 宿主噪声 | 主证据轮次 loadavg 2.41 → 1.43（1/5/15 分钟均值，见 raw JSON）；对照噪声轮次 loadavg 5.12–9.71 |
| IPC 模拟 | 仅替换 `window.__TAURI_INTERNALS__.invoke` 以注入数据；每次命令固定 2ms 延迟模拟 Tauri 传输地板；数据集在页面启动时预生成，`measureStart` 之前的观察项全部过滤（mock 预生成耗时 6.9–76.2ms，不计入产品热路径） |
| 入口 | 真实用户路径：`search` 返回 1 条结果 → 输入框填「报告」并点击 `#q-go` → 点击 `#table-rows .row[data-idx="0"]` → App.vue 调 `PreviewPane.open(path, ext)`，后续全部为产品 Vue 代码与虚拟滚动 |

数据规模（对齐 `crates/core/src/preview.rs` 的真实常量 `TABLE_WINDOW_ROWS = 500`、`PREVIEW_CHUNK = 256 KiB`）：

- 表格：50,000 行 × 6 列（100 个 500 行窗口），每格含中文短文本与编号；每 4000 行 1 处命中 + 尾部 1 处，共 13 行含搜索词「报告」。
- 大文本：60,000 行、3,466,990 字节（3.31 MiB），按 256 KiB 行边界切为 17 个 `disk` 块；每 4000 行 1 处命中 + 尾部 1 处，共 15–16 行含「报告」（far / near 两档）。
- 命中位置两档：`near` = 首个命中在首窗（行 7 / 行 5），`far` = 首个命中在 50,000 行表的第 49,800 行 / 60,000 行文本的第 59,990 行，用于验证 `open()` 不被 `locateFirstMatch` 阻塞、后台流式加载不冻结首窗。

## 2. 方法与指标定义

复现脚本（新增、无新依赖、不落大数据文件）：

```sh
cd <worktree>
export PATH=/home/inner/.local/node-v26.13.0/bin:$PATH
npm ci --offline && npm run build
node scripts/measure-preview-perf.mjs   # 默认输出到 /tmp/rstxt-preview-perf-results.json
```

脚本在临时目录启 HTTP 服务承载 `frontend/dist` + 注入的 `scripts/preview-perf-harness.js`，通过 CDP 驱动 Chrome；每场景执行 1 轮冷启动（丢弃）+ 3 轮热轮，四场景 × 四轮共 16 次页面加载。每轮依次三个相位：

1. **首窗**：从 `PreviewPane.open` 触发的结果行点击开始，记录 `invoke` 返回前的到达时刻 `firstArrivalAt`（即模拟后端首窗数据到达）。MutationObserver 记录 `#preview-body` 首次出现渲染行的 DOM 提交时刻；随后一帧 rAF 回调作为「可绘制」代理。`arrivalToPaint = rAF时刻 − firstArrivalAt`、`clickToPaint = rAF时刻 − 点击时刻`。
2. **滚动**：沿 `#preview-body` 的 `scrollHeight` 等分 60 步，每步设置 `scrollTop` 后等 2 帧 rAF，记录每步 2 帧耗时与 DOM 行数；`PerformanceObserver('longtask')` 持续记录 >50ms 任务。
3. **窗口追加**：反复把 `scrollTop` 跳到已加载内容末端触发 `maybePrefetch`，直到 EOF（表格 100 窗、文本 17 块）；每次 `invoke` 返回时打 `lastArrivalAt`，MutationObserver 按到达批次记录 `DOM提交耗时 = mutation时刻 − lastArrivalAt``。

以上数字全部由页面 `performance.now()` 实测后经 CDP `returnByValue` 取回，无任何硬编码常量。逐轮原始数值见 `docs/benchmarks/preview-perf-evidence-raw.json`。

## 3. 热轮原始结果（3 轮，冷轮已丢弃）

### 3.1 汇总（min / mean / max / sd，单位 ms）

| 场景 | 首窗 arrival→DOM提交 | 首窗 arrival→可绘制 | 点击→可绘制 | 窗口追加最慢 DOM提交 | 滚动 2 帧最慢 | 最长长任务 | >100ms / >50ms 任务数 | DOM 行峰值 | 数据到达次数 |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| table-far（50k 行，命中在尾） | 8.7 / 9.17 / 9.9 / 0.64 | 18.6 / 19.80 / 21.0 / 1.20 | 24.4 / 25.77 / 27.2 / 1.40 | 11.4 / 27.00 / 35.4 / 13.52 | 48.9 / 58.30 / 76.1 / 15.42 | 66 / 80.00 / 92 / 13.11 | 0 / 43 | 71 | 113.33 |
| table-near（50k 行，命中在首窗） | 8.8 / 9.10 / 9.5 / 0.36 | 19.8 / 19.93 / 20.1 / 0.15 | 25.2 / 25.47 / 25.6 / 0.23 | 11.3 / 11.93 / 12.7 / 0.71 | 38.0 / 39.37 / 41.8 / 2.11 | 63 / 75.67 / 87 / 12.06 | 0 / 52 | 71 | 103 |
| text-far（3.31 MiB，命中在尾） | 8.0 / 8.57 / 9.2 / 0.60 | 49.1 / 50.10 / 50.9 / 0.92 | 65.0 / 66.20 / 67.5 / 1.25 | 7.0 / 7.63 / 8.5 / 0.78 | 45.0 / 53.13 / 57.6 / 7.06 | 56 / 66.67 / 88 / 18.48 | 0 / 4 | 76 | 17 |
| text-near（3.31 MiB，命中在首窗） | 7.6 / 8.03 / 8.8 / 0.67 | 27.3 / 27.83 / 28.3 / 0.50 | 42.5 / 43.97 / 45.9 / 1.75 | 7.1 / 7.80 / 8.2 / 0.61 | 53.6 / 73.40 / 109.0 / 30.90 | 0 / 34.33 / 53 / 29.77 | 0 / 2 | 76 | 17 |

注：`text-far` 的 arrival→可绘制 比 DOM 提交多约 41ms，来自该轮 rAF 调度间隔而非 Vue 计算；因此同时给出 DOM 提交与 rAF 可绘制两个口径。`text-near` 第 4 轮出现一次 109ms 的「2 帧滚动步」，同轮最长 JS 长任务仅 50ms，差值来自 rAF/CDP 调度抖动，并非单个 >100ms 主线程任务。

### 3.2 逐轮明细（热轮 2/3/4；单位 ms）

| 场景 · 轮 | 首窗 arrival→DOM | 首窗 arrival→可绘制 | 窗口追加最慢 DOM提交 | 滚动 2 帧最慢 | 最长长任务 | >50ms 任务数 |
|---|---:|---:|---:|---:|---:|---:|
| table-far · 2 | 9.9 | 21.0 | 11.4 | 49.9 | 66 | 12 |
| table-far · 3 | 8.7 | 18.6 | 34.2 | 76.1 | 82 | 17 |
| table-far · 4 | 8.9 | 19.8 | 35.4 | 48.9 | 92 | 14 |
| table-near · 2 | 9.5 | 20.1 | 11.3 | 38.0 | 63 | 16 |
| table-near · 3 | 9.0 | 19.8 | 11.8 | 38.3 | 77 | 18 |
| table-near · 4 | 8.8 | 19.9 | 12.7 | 41.8 | 87 | 18 |
| text-far · 2 | 8.0 | 49.1 | 7.4 | 56.8 | 56 | 1 |
| text-far · 3 | 9.2 | 50.3 | 7.0 | 57.6 | 88 | 2 |
| text-far · 4 | 8.5 | 50.9 | 8.5 | 45.0 | 56 | 1 |
| text-near · 2 | 8.8 | 27.3 | 8.1 | 53.6 | 53 | 2 |
| text-near · 3 | 7.6 | 27.9 | 7.1 | 57.6 | 0 | 0 |
| text-near · 4 | 7.7 | 28.3 | 8.2 | 109.0 | 50 | 0 |

四场景全部无 console error / unhandledrejection（raw JSON `errors: []`）。现有纯函数断言 `frontend/test/preview-derive.test.ts:194-218`（500 行增量派生 <100ms）与本次 DOM 级实测互相印证。

## 4. 对照 #339 验收口径

| 验收口径 | 实测 | 判定 |
|---|---|---|
| 首窗数据到达后立即渲染，热路径 ≤300ms 量级，不等待 `locateFirstMatch` | 表/文本 arrival→DOM 提交 7.6–9.9ms；arrival→可绘制 18.6–50.9ms；点击→可绘制 24.4–67.5ms。`far` 场景首个命中在文件尾部（第 49,800 行 / 59,990 行），首窗仍在 21.0 / 50.9ms 内可绘制，随后后台流式加载 113 / 17 次数据才定位到命中 | 达标（远低于 300ms） |
| 滚动/追加无 >100ms 长任务 | 12 个热轮中 `>100ms` 长任务 **0 次**，最长 92ms（`table-far`）；`>50ms` 长任务表格场景 43–52 次、文本 0–4 次，仍有优化空间 | 安静宿主达标；50–92ms 区间偏多，见遗留 |
| 50k 行 xlsx 级滚动不因全量 DOM 重绘/全量 `classifyLine` 卡顿 | 全程 DOM 行峰值 71 行（表）/ 76 行（文本），100 窗追加最慢 DOM 提交 35.4ms，60 步滚动 2 帧均值 32.8–73.4ms（≈2 帧基线 32ms + 少量布局/调度） | 达标；DOM 规模与总行数解耦 |

## 5. 噪声、局限与遗留

- **宿主争用**：在并行 cargo 编译导致 loadavg 5.6–9.7 的两次复测中，`table-far` 出现 100–4095ms 的长任务尖峰（例如 loadavg 9.71 一轮 39 次 >100ms、最大 4095ms），`text-near` 也偶发 467ms。尖峰与并发编译时间重合，主证据因此取 loadavg 2.41→1.43 的安静窗口；这不构成「任何负载下都无 >100ms 长任务」的保证。
- **CPU 归因**：对表格追加相位做 CDP CPU profile（带采样开销，数值仅用于归因不作达标判据），26.4% 样本落在 `getBoundingClientRect`，其次为 `removeChild` 3.6% / `insertBefore` 1.5% / GC 2.2%。对应 `PreviewPane.vue` 每次 `version` 变化时 `minimapWindowRows` 读取表格行几何触发强制同步布局；后续若需把 50–92ms 长任务进一步压低，可另开票消除该同步几何读取（本票不改产品代码）。
- **后端边界**：50k 行 xlsx 的首次整簿解析与后续每窗解析耗时由后端执行票 #338 负责；本证据的 `firstArrivalAt` 取在模拟 IPC 返回前，因此首窗数字不含后端解析。若在真机 Tauri 上复测，应加上后端解析与 IPC 实际耗时再对比 300ms 总预算。
- **免手测**：UI/perf 证据类，无需在 `docs/manual-test-checklist.md` 新增 checkbox。