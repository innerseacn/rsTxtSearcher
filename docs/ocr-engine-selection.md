# OCR 引擎选型（Phase B §2）

- 状态：**接口已落地，引擎未接入**（票 #105，2026-10-19）
- 接口：`crates/parsers/src/ocr.rs`（`OcrEngine` + `FakeOcrEngine`）
- feature：`ocr`（`crates/parsers/Cargo.toml`，**默认关闭、零依赖**）
- 结论：**推荐 macOS Vision（via `objc2-vision`）作为第一个真实引擎**，跨平台引擎另开后续票。
- 本文的证据分级：**[实测]** = 本票实际执行/核对的命令或文件；**[纸面]** = 读文档/README 得出的判断，未跑过；**[未验证]** = 连文档也未能确认的项。

> 本票没有运行任何 OCR 引擎，也没有改 `Cargo.toml`/`Cargo.lock` 的依赖或 `vendor/`。
> 因此“中文质量”一栏全部是纸面判断，必须由接入前的 spike 票对拍后才能转为结论。

## 1. 候选与判据

| 判据 | macOS Vision（`objc2-vision`） | leptess（Tesseract 绑定） | ocrs（上游） |
| --- | --- | --- | --- |
| 中文质量 | **最强候选**。系统内置简/繁中文模型，截图与扫描件口碑好 [纸面] | 可用（`chi_sim`），但版面分析、低对比度、竖排弱于 Vision [纸面] | **不支持中文**：上游 README 明确“Latin alphabet only” [实测：README, 2026-10-19] |
| vendor 可行性 | 纯 Rust FFI 绑定，crates 可随 `vendor/` 离线；**无模型文件** [实测：docs.rs 依赖列表 + 源包 708.7 kB] | crates 可 vendor，但依赖系统 `libleptonica`/`libtesseract`（bindgen 编译期生成绑定），离线链路还需 C/C++ 工具链与系统库 [纸面：docs.rs “Build dependencies”] | Rust 侧可 vendor；**模型不在 crate 里**，首次运行/分发需另带 ONNX/RTen 模型 [实测：README 说明下载到 `~/.cache/ocrs`] |
| 许可 | `Zlib OR Apache-2.0 OR MIT` [实测：docs.rs] | leptess MIT；Tesseract Apache-2.0；Leptonica BSD-2-Clause [leptess/Tesseract 实测：docs.rs + GitHub API；Leptonica 纸面] | Apache-2.0（仓库另有 MIT 副本）；模型/数据集许可见 ocrs-models，需单独核对 [纸面] |
| 体积 | 绑定源包 708.7 kB + objc2 传递依赖；**不占模型体积**，用系统框架 [实测：docs.rs] | 系统 Tesseract/Leptonica（几十 MB 级）+ `chi_sim` 模型：tessdata_fast 2,469,156 B / tessdata_best 13,077,423 B [实测：GitHub raw `Content-Length`] | 引擎 + RTen + 模型资产（数 MB～十几 MB，未逐文件核）[未验证] |
| 平台支持 | macOS 10.15+（Vision `VNRecognizeTextRequest`）/ iOS / tvOS / visionOS；**无 Windows/Linux** [实测：Apple 文档 + docs.rs target 列表] | macOS / Linux / Windows（需本机库） [纸面] | 跨平台，含 wasm [实测：README] |
| 维护活跃度 | `objc2` 仓库 2026-10-17 仍有提交；`objc2-vision` 0.3.2（2025-10-04） [实测：GitHub API + docs.rs] | **停滞**：`leptess` 最后提交 2023-09-13，仓库 2024-01 后无推送 [实测：GitHub API] | 活跃（2026-10-19 有推送，1.9k stars），但 README 自称 early preview [实测：GitHub API + README] |
| 与 `OcrEngine` 的贴合度 | `VNRecognizedTextObservation` 原生给 text + confidence + bbox，映射最直接 [纸面] | 通过 TSV/hOCR 或 C API 取词框，需要额外解析 [纸面] | 原生 word/line bbox，但中文不可用 [实测/纸面] |

补充：

- **ocrs 上游不满足中文这一硬判据，v1 直接淘汰。** 社区有 CJK fork `ocrs-cjk`（PaddleOCR 检测/识别，4 stars，2026-06 仍更新）[实测：GitHub API]，但它不是本票候选，成熟度与模型许可都未验证，不纳入本轮比较。
- Vision 只接受 `CGImage`；需要 `objc2-image-io`/ImageIO 先解码。PNG/JPEG/TIFF/BMP 大概率可用，**WebP 取决于 macOS ImageIO 版本** [未验证]。
- Tesseract 有竖排中文模型（`chi_sim_vert`），但本次没有核对文件体积/质量 [未验证]。

## 2. 推荐

**v1 用 macOS Vision（`objc2-vision`），封装成 `OcrEngine` 实现；`ocr` feature 默认关闭，并在非 macOS 上不编译该适配器。**

理由（按权重）：

1. **中文质量是生死线**：三候选中只有 Vision 的系统模型能在截图/扫描件上直接给出可接受的中文结果；Tesseract 需要更多预处理，ocrs 上游根本不支持中文。
2. **离线与 vendor 成本最低**：纯 Rust 绑定 + 系统框架，没有模型下载/分发问题，也不需要把 C/C++ OCR 栈塞进 vendored 构建。对本仓库“crates 全部离线 vendor”的约束最友好。
3. **接口映射最直接**：`VNRecognizedTextObservation` 自带文本、置信度和归一化 bbox，`OcrEngine` 的返回结构几乎 1:1。
4. **风险可控**：平台限制被 feature + `cfg(target_os = "macos")` 隔离，Linux CI 与默认构建完全不受影响；等跨平台需求出现再加第二个适配器，trait 不用改。

代价（明确接受）：

- OCR 只在 macOS 可用；Windows/Linux 需要第二个引擎（Tesseract 或未来的 CJK 纯 Rust 引擎）。
- `objc2-vision` 引入一批 objc2 系依赖（首次数 MB），需要在接入票里按 AGENTS 流程刷新 `vendor/`。
- Vision 不提供表格结构，只给文本行/框；表格还原要自己做版面后处理。
- 若用户要求“首发即跨平台”，则改推 **leptess 作为最低共同分母**，但要接受质量下降、构建复杂化和上游停滞；本票不建议。

## 3. 未验证项清单（接入前必须补齐）

**质量类（全部未跑过）**

- [ ] 中文截图：Vision 的字符准确率、中英混排、标点全半角。
- [ ] 竖排中文：Vision 是否自动识别竖排、阅读顺序（列从右到左）是否正确。
- [ ] 表格截图：Vision 的文本行切分是否把同一行的多个单元格粘成一行；bbox 能否支撑行/列重建。
- [ ] 低对比度/灰底灰字：`recognitionLevel = accurate` 是否足够，是否需要预处理。
- [ ] 长图/小字号（12px 以下）与缩放比例的影响。

**工程类**

- [ ] `objc2-vision` 0.3.2 在 macOS 26.x 的实际编译/运行与线程安全（`Send + Sync` 是否成立，Vision 请求是否必须主线程/串行）。
- [ ] 最小依赖集：是否真的只需要 `VNRecognizeTextRequest` + `objc2-foundation` + `objc2-image-io`；`objc2-vision` 的 feature flag 组合与源包实际增量。
- [ ] WebP/BMP/TIFF 的 ImageIO 解码支持；HEIC 是否顺手支持（当前图片扩展名清单不含 HEIC）。
- [ ] 语言标签映射：`zh-Hans` / `zh-Hant` / `en` 在 `recognitionLanguages` 中的实际取值与 `automaticallyDetectsLanguage` 的交互。
- [ ] 三闸门定值：单图字节上限（当前 `OcrExtractor` 复用 `MAX_BYTES` = 10 MiB）、墙钟超时、输出字符上限。
- [ ] 扫描器/索引侧：OCR 文本是否与普通抽取共用 `Extracted`、失败如何归入 `FailReason`（当前映射：引擎错误 → `Parse`，超限 → `TooLarge`，超时 → `Timeout`）。
- [ ] 图片型 PDF 页渲染（另票评估，本票不涉及）。
- [ ] `leptess` 的离线构建可行性（若走跨平台备选）：系统库版本、bindgen、模型分发。
- [ ] `ocrs-cjk` fork 的模型许可与中文质量（若重新考虑纯 Rust 路线）。

## 4. 边界样本清单（对拍用，不入库）

样本放临时目录，例如 `/tmp/rstxt-ocr-samples/`（或 `$TMPDIR`），**不要放进 `fixtures/corpus/`**，也不要提交生成脚本/图片。每类至少一张，记录“期望文本”作为 ground truth。

| # | 类别 | 怎么造 | 对拍重点 |
| --- | --- | --- | --- |
| 1 | 中文截图 | 截一段中英混排的桌面文字：`screencapture -x -R 100,100,900,500 /tmp/rstxt-ocr-samples/zh_screenshot.png`（区域按实际窗口调整） | 中文整句连续、英文单词不粘连、全半角标点正确 |
| 2 | 竖排 | 写一个 HTML 段落并加 `writing-mode: vertical-rl; text-orientation: upright;`，用 Chrome headless 截图：`"/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" --headless --screenshot=/tmp/rstxt-ocr-samples/vertical.png --window-size=600,900 file:///tmp/rstxt-ocr-samples/vertical.html`；没有 Chrome 就手截 Pages/预览里的竖排文本 | 列顺序从右到左、每列从上到下；是否丢字/串列 |
| 3 | 表格截图 | HTML `<table>`，3 列 × 6 行，表头中文（如“姓名/部门/金额”），含数字与千分位；同样用 Chrome headless 或手截 | 单元格文本是否被合并成一行；数字/小数点/百分号是否完整；bbox 能否按行列聚类 |
| 4 | 低对比度 | 同一段中文用 `color:#777; background:#8a8a8a`（或浅灰字 + 白底），字号 14–16px；截图 | 召回率（目标 ≥80%，临时阈值，接入时再定）、是否出现整行丢失 |

建议每类记录三项：引擎原始文本、人工 ground truth、`confidence` 分布。竖排与表格额外记录 bbox 的阅读顺序是否可直接使用。

## 5. 下一步实测计划（接入票）

1. **Spike（不合并）**：在临时分支加 `ocr-vision` feature（`objc2-vision` + `objc2-foundation` + `objc2-image-io`），实现 `VisionOcrEngine`；按 AGENTS 流程刷新 `vendor/`，验证 `cargo build --offline`。
2. **跑第 4 节四类样本**（每类 ≥3 张），记录准确率、延迟、内存、崩溃；同时跑一张 A4 扫描件看长文本。
3. **过闸门再定值**：单图字节、墙钟、字符数；确认 `OcrError → ExtractError` 映射足够表达真实失败。
4. **决策点**：中文截图/竖排/表格/低对比四项全部达到临时阈值 → 接入 `default_registry`（仅 macOS + feature 开）；任一项不达标 → 回到本文档，改评 leptess 或 ocrs-cjk。
5. **跨平台另开票**：Windows/Linux 适配器 + 模型分发方案；不与 macOS 接入捆绑。

临时阈值（spike 时校准）：中文截图字符准确率 ≥95%；竖排阅读顺序正确率 ≥80%；表格单元格文本召回 ≥90% 且不粘连相邻列；低对比度召回 ≥80%；1080p 图片单张 P50 ≤2s（Apple Silicon）。以上均为**纸面目标，尚未实测**。
