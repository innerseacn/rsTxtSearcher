# Windows x64 上 Tesseract / PaddleOCR 离线打包与模型许可事实（票 #317 · map #314 research 子票）

- 产出分支：`research/ocr-offline-packaging`；本文件只写结论与出处，不改代码、不改 `vendor/`、不跑引擎实测、不开 PR。
- 边界约束（来自 #314 Notes 的 charting 轮 standing preferences）：插件形态 = 外部进程 sidecar + 声明式 manifest；全部插件由本项目自研（不允许第三方插件）；CPU 工作流插件包**全自带二进制与模型资源、宿主零下载**；失败与闸门 = **纯插件自报**；ADR-0006 Windows 原生成品。
- 体例：结论 + 逐条出处 + 待验证清单，沿用 `docs/research/anytxt-baseline.md` 的「来源与置信度约定」表。派单里提到的 `docs/research/tauri-nsis-offline.md` 在 main 与远端分支均不存在（实测：`Glob` 无匹配、`gh api repos/innerseacn/rsTxtSearcher/branches` 仅 `main` 与 `integration/219-multilib-query-perf`），故按 `docs/research/` 现存约定落盘。
- 高信任既有证据：`docs/ocr-engine-selection.md`（#105 的实测/纸面分级）与 `crates/parsers/src/ocr.rs`（`OcrEngine` seam）。本票把它们标为 [纸面] / [未验证] 的项补齐为可核对的一手出处，不重复造数据。

## 来源与置信度约定

证据分级沿用 `docs/ocr-engine-selection.md:7`（[实测] = 实际执行/核对的命令或文件；[纸面] = 读文档/README 得出的判断，未跑过；[未验证] = 连文档也未能确认）。本票的 [实测] 特指**本次**对一手来源的读取，不等于 OCR 引擎实测。

| 标记 | 来源 | 说明 |
|---|---|---|
| [实测·API] | `gh api repos/<owner>/<repo>/contents/...`、`gh api repos/.../releases`、`gh api repos/... --jq .license.spdx_id` | GitHub REST 一手元数据（文件内容 base64、release asset `size`、仓库许可 SPDX） |
| [实测·HEAD] | `curl -sIL` 官方下载站，读 `Content-Length` | 官方 BOS 主机返回的字节数，未下载文件体、未解压 |
| [实测·文档] | WebFetch 抓 `tesseract-ocr.github.io/tessdoc/*`、`paddlepaddle.org.cn/inference/*` | 官方文档正文 |
| [纸面] | 上游 README / 构建指南的自述（体积、耗时、兼容性） | 厂商自述，本机未跑引擎验证 |
| [仓库事实] | `path:line` | 本仓库已提交文件，可直接复核 |
| [未实测] | 引擎推理、解压后实际目录大小、安装包真实增量 | 本票明确不做；全部进「待验证清单」 |

所有数字都来自上述一手来源；**没有推算或估计出来的精确值**。体积与限额一律以区间/量级表述，唯「本次核对到的具体字节数」列出原值并标明它只代表该 release/版本。

---

## 0. 结论摘要

1. **两条工作流都存在「可执行文件 + 运行时库 + 模型/字典资源随包携带、无安装器、无联网」的 Windows x64 形态**，但 Tesseract 的最小组合是 `10^0～10^1 MB` 量级，PaddleOCR 是 `10^2 MB` 量级，相差约一个数量级 [实测·API/HEAD + 实测·文档]。
2. **Tesseract**：`tesseract.exe` + `libtesseract-*.dll` + 依赖 DLL，或 vcpkg `tesseract:x64-windows-static` 编出的自包含 exe；中文资源就是 `tessdata` 目录下若干 `.traineddata` 文件，`--tessdata-dir` / `TESSDATA_PREFIX` 可指向包内目录 [实测·文档；UB-Mannheim NSIS 脚本 `nsis/tesseract.nsi:61,248-256,265-277`]。**官方安装器在安装期联网下载 traineddata**（`inetc::get` 到 `raw.githubusercontent.com/tesseract-ocr/tessdata_fast/main`），因此「零下载」承诺下只能预置 `.traineddata`、不能复用安装器 [实测·API]。
3. **PaddleOCR**：官方 `deploy/cpp_infer` 路线 = 一个自编 exe + `paddle_inference.dll` / `onnxruntime.dll` / `paddle2onnx.dll` / `opencv_world***.dll` 等 DLL + `models/`（det/cls/rec 三个模型目录 + `dict_chinese.txt` 字典 + `config_*.txt`）[实测·API：`deploy/cpp_infer/docs/windows_vs2019_build.md@release/2.8`、`cpp/README.md` of PaddleOCR-json]。上游已有 `PaddleOCR-json` 的「解压即用、无需安装和配置环境、无需联网」发行包可作**形态参考** [纸面：其 README]，但在 #314「全部插件自研、不允许第三方插件」口径下，它只能作为**引擎二进制资源**装进本项目自研的 sidecar wrapper，不能当作第三方插件接入。
4. **许可**：Tesseract / tessdata / tessdata_fast / tessdata_best / PaddleOCR / Paddle / PaddleOCR-json = Apache-2.0；Leptonica = BSD-2-Clause 型两条件许可；Apache-2.0 §4 允许再分发（须随附 License 副本、保留 NOTICE/归属、标明改动），BSD 型须在二进制分发中复制版权与免责声明 [实测·API：各 LICENSE 与 `leptonica-license.txt`]。**模型权重的单独许可声明、以及 MKL / OpenCV / oneDNN / onnxruntime 等第三方运行库的再分发条款未逐项核实** → 待验证清单。
5. **vendor 边界**：sidecar 是外部进程，不进入 Cargo 依赖图，故 `.cargo/config.toml` → `vendor/` 零变化；#105 记录的 leptess / bindgen 风险是「Rust 绑定编译进 crate」才有的，sidecar 形态下消失 [仓库事实 + docs/ocr-engine-selection.md:17,67]。
6. **纯插件自报限额口径**：宿主不透传宿主侧定值，只按 manifest 声明的原样透传；可用的量级区间见 §5，全部为区间、不定值，且**未在本机跑引擎实测**。

---

## 1. Tesseract 工作流（Windows x64）

### 1.1 可执行文件 / 运行时库 / 资源

| 组成 | 一手事实 | 来源 |
|---|---|---|
| 可执行 | `libtesseract` (引擎) + `tesseract` (命令行程序)；Windows 为 `tesseract.exe` | [实测·API] `tesseract-ocr/tesseract/contents/README.md` §About；[实测·文档] tessdoc Command-Line-Usage.html |
| DLL 组合 | 官方 Windows 安装器打包 `tesseract.exe`、`libtesseract-*.dll`，交叉构建时再加 `../dll/*.dll`；`winpath.exe`、`tessdata/pdf.ttf`、`tessdata/configs/*`、`tessdata/tessconfigs/*` 一并安装 | [实测·API] `UB-Mannheim/tesseract/contents/nsis/tesseract.nsi:265-281` |
| 无 DLL 形态 | tessdoc 明示 `vcpkg install tesseract:x64-windows-static` 可产出**自包含 `tesseract.exe`（无 DLL 或运行时依赖）**，但**可能仍需 OpenMP 运行时 `vcomp140.dll`**（来自 VC++ 2015 Redistributable） | [实测·API] `tesseract-ocr/tessdoc/contents/Compiling.md:186-191` |
| 依赖链 | 从源码构建需 C++17 编译器与 Leptonica（含开发头）；工具链可用 Autotools/CMake/sw/vcpkg | [实测·API] 同上 `Compiling.md:7,67-90`；[实测·文档] tessdoc Compiling.html |
| 模型/字典资源 | 单一 `.traineddata` 文件即「LSTM 模型 + 字典等组件」的归档；`--tessdata-dir` 可指定含 `tessdata` 的目录，`TESSDATA_PREFIX` 应指向 `tessdata` 的**父目录** | [实测·文档] tessdoc Data-Files.html（"Save the files in a directory named tessdata"）、Command-Line-Usage.html；[实测·API] tessdata_fast README（`combine_tessdata` 组件说明） |
| 中文覆盖 | `chi_sim` / `chi_tra` / `chi_sim_vert` 均存在于 `tessdata_fast`；官方文档推荐日常 OCR 用 `tessdata_fast`（LSTM-only，`--oem 1`），`tessdata_best` 精度最高、可微调 | [实测·API] `gh api repos/tesseract-ocr/tessdata_fast/contents/<file>`；[实测·文档] tessdoc Data-Files.html |

### 1.2 能否「全部随包、无安装器、无联网」

- **能，但要绕开官方安装器**：UB Mannheim 安装器在 `Section -Main` 里预置 `tessdata` 目录结构，再通过 `!macro Download_Lang_Data` 用 `inetc::get` 从 `https://raw.githubusercontent.com/tesseract-ocr/tessdata_fast/main/${Lang}.traineddata` **下载语言模型**，失败会弹窗「Download error」[实测·API] `nsis/tesseract.nsi:61,240-256,263-281`；其 wiki 也把「Model download is broken / Fixed model download」列为版本变更项 [实测·文档] `raw.githubusercontent.com/wiki/UB-Mannheim/tesseract/Home.md`。
- 因此离线插件包的正确做法：把 `tesseract.exe` + 运行库 + 预置好的 `tessdata/*.traineddata` 一起放进插件目录，调用时带 `--tessdata-dir`（或设 `TESSDATA_PREFIX`），**不运行任何安装器、不触发任何下载** [实测·文档 + 实测·API 组合推断，[纸面] 级别：目录布局可行由官方参数保证，未在本机组装验证]。
- 额外注意：tessdoc Installation.html 只列**安装器**、Cygwin/MSYS2 包、AppVeyor CI 构建产物，**未列 Windows portable/zip 发行** [实测·文档]。即「无安装器」是本项目用预置文件 + 参数实现的形态，不是上游提供的现成包。
- 平台前提：`vcomp140.dll` / VC++ 运行库是静态 exe 形态的潜在残留依赖 [实测·API `Compiling.md:191`]；`OCR` 之外还需 Leptonica 等 DLL 时，UB Mannheim 用 `nsis/find_deps.py` 扫描 PE 导入表收集依赖 DLL [实测·API `nsis/find_deps.py`]，可作为本项目自研打包脚本的参考思路。

### 1.3 许可与再分发

| 组件 | 许可 | 来源 |
|---|---|---|
| Tesseract（`libtesseract` + `tesseract.exe`） | Apache-2.0 | [实测·API] `tesseract-ocr/tesseract --jq .license.spdx_id` = Apache-2.0；`contents/LICENSE` 正文 |
| `tessdata` / `tessdata_fast` / `tessdata_best` | Apache-2.0 | [实测·API] 三仓库 `license.spdx_id` 均 Apache-2.0；`tessdata_fast/contents/LICENSE` 为 Apache-2.0 全文；`tessdata_fast/README.md` 尾句「All data in the repository are licensed under the Apache-2.0 License」 |
| Leptonica | BSD-2-Clause 型（保留版权声明 + 二进制分发复制版权/条件/免责声明两条件） | [实测·API] `DanBloomberg/leptonica/contents/leptonica-license.txt`（GitHub `license.spdx_id` = NOASSERTION，故以许可文本为准）；把 `docs/ocr-engine-selection.md:18` 的「Leptonica 纸面」升级为 [实测] |
| leptess（Rust 绑定） | MIT | [仓库事实] `docs/ocr-engine-selection.md:18`（[实测：docs.rs + GitHub API]，本票未重复核对）；sidecar 形态下不需要它 |

Apache-2.0 §4 明确允许「以任何媒介、源码或目标形式复制与分发」，条件为 (a) 随附 License 副本、(b) 修改文件带显著改动声明、(c) 保留版权/专利/商标/归属声明、(d) 若有 NOTICE 文件则随附其归属声明 [实测·API] `tesseract-ocr/tesseract/contents/LICENSE` §4。**结论：随产品再分发许可无障碍，代价是插件包里必须带 LICENSE/NOTICE 文本与归属声明**（对 #314 的 manifest/插件包目录结构是实打实的字段约束）。

### 1.4 体积量级（本次核对到的一手数值）

| 项 | 字节数 | 来源 |
|---|---|---|
| `tessdata_fast/chi_sim.traineddata` | 2,469,156 B | [实测·API] `contents/chi_sim.traineddata --jq .size`；与 [仓库事实] `docs/ocr-engine-selection.md:19` 完全一致 |
| `tessdata_best/chi_sim.traineddata` | 13,077,423 B | [实测·API] 同上；与 `docs/ocr-engine-selection.md:19` 一致 |
| `tessdata_fast/chi_sim_vert.traineddata` | 1,927,902 B | [实测·API]（补足 `docs/ocr-engine-selection.md:28` 的「未核对文件体积」） |
| `tessdata_fast/chi_tra.traineddata` | 2,366,642 B | [实测·API] |
| `tessdata_fast/eng.traineddata` | 4,113,088 B | [实测·API] |
| UB Mannheim `tesseract-ocr-w64-setup-5.5.3.20260724.exe` | 26,573,224 B | [实测·API] `tesseract-ocr/tesseract/releases/tags/5.5.3` |
| UB Mannheim `tesseract-ocr-w64-setup-5.4.0.20240606.exe` | 50,175,248 B | [实测·API] `UB-Mannheim/tesseract/releases` |

量级结论：中文模型 `10^0～10^1 MB`（fast）到 `10^1 MB`（best）；含引擎的整套安装器 `10^1～10^2 MB` 以下。[仓库事实] `docs/ocr-engine-selection.md:19` 的「系统 Tesseract/Leptonica（几十 MB 级）」属 [纸面]，本票未跑安装器，**安装后实际目录体积 [未实测]**。

---

## 2. PaddleOCR 工作流（Windows x64）

### 2.1 可执行文件 / 运行时库 / 资源

**(a) 官方 `deploy/cpp_infer` 自建路线** [实测·API: `PaddlePaddle/PaddleOCR/contents/deploy/cpp_infer/docs/windows_vs2019_build.md?ref=release/2.8`]

| 组成 | 一手事实 |
|---|---|
| 推理库 | Windows CPU 预编译库 `paddle_inference.zip`（3.0.0，MSVC 2019，AVX，MKL）；解压后为 `paddle/`（核心库与头文件）、`third_party/`（第三方依赖库与头文件）、`version.txt` [实测·文档 `download_lib.html#windows`；实测·API 构建指南 1.2.1] |
| 构建前提 | VS2019 Community、CMake 3.22+、OpenCV（官网 exe 自解压包）、`OPENCV_DIR`/`PADDLE_LIB` 等 CMake 参数、`WITH_MKL` 默认开 [实测·API 构建指南 1.1/2] |
| 必须随 exe 拷的运行库 | `paddle_inference/paddle/lib/paddle_inference.dll`、`third_party/install/onnxruntime/lib/onnxruntime.dll`、`third_party/install/paddle2onnx/lib/paddle2onnx.dll`、`opencv/build/x64/vc15/bin/opencv_world455.dll`；openblas 版另需 `openblas.dll` [实测·API 构建指南 §「拷贝必要的运行库」] |
| 模型资源 | `det_model_dir` / `cls_model_dir` / `rec_model_dir` / `rec_char_dict_path` 四参数，对应检测、方向分类、识别模型目录与字典文件；`config_*.txt` 预设可一次指定 [实测·API `hiroi-sora/PaddleOCR-json/contents/cpp/README.md:199-258`] |
| Windows 小坑 | 需下载 `dirent.h` 放进 VS include；`0xc0000142` + TensorRT 动态库缺失报错的处理说明 [实测·API 构建指南 FAQ] |

**(b) 上游已打包形态 `PaddleOCR-json`（形态参考，非本项目的第三方插件）** [实测·API `hiroi-sora/PaddleOCR-json/contents/README.md`、`contents/cpp/README.md`]

- README 自述：基于 PaddleOCR v2.6 / v2.8 `cpp_infer` 的离线图片 OCR 组件，「**部署方便，解压即用，无需安装和配置环境，无需联网。发布方便，可嵌入程序包也可作为外挂组件**」；可作为子进程被上层调用，也可 TCP 调用；`PaddleOCR-json.exe -image_path="test.jpg"` [纸面：厂商自述]。
- 发行包默认附带 `简中,繁中,英,日,韩` 语言库与 `models/` 下配置文件；`models_path` 可让模型库与 exe 不同目录 [实测·API README 163-198 行区段]。
- 兼容性：Win7 x64+ / Linux x64；CPU 必须有 AVX（Atom/Itanium/Celeron/Pentium 不支持）；Win7 缺 `VCOMP140.DLL` 时需 VC 运行库 [纸面：README 兼容性段]。
- 组件体积（README 对比表）：压缩 100MB、部署 369MB、建议预留内存 2000MB、初始化耗时约 0.6s、`mkldnn` 加速 [纸面：README 自述，本机 [未实测]]。
- 默认 `limit_side_len = 960`（把图像边长限制后识别，建议为 32 与 48 的公倍数如 960/2880/4320）、`enable_mkldnn = true` [实测·API README 参数表] —— 对「单图字节/耗时」口径是有用的一手锚点。
- 一组语言的 `rec_infer` 库「大约占用 10MB 空间（未压缩）」，删到仅剩 1 组可省约 60MB；`cls_infer` / `det_infer` 为各语言公用，不可删 [纸面：README]。

### 2.2 能否「全部随包、无安装器、无联网」

- **能**：(a) 路线的所有产物都是 zip 解压后的文件集合（exe + DLL + `models/`），构建期需要下载 `paddle_inference.zip` / OpenCV / 模型库，**但分发给用户的插件包只含已解压文件**，运行期不需要安装器与联网 [实测·API 构建指南 1.2/部署章节；组合推断 [纸面] 级别：未在本机组装验证]。(b) 路线由上游 README 直接承诺「解压即用、无需联网」[纸面]。
- 代价：`paddle_inference` 是 `10^2 MB` 量级依赖，且 MKL/AVX 是硬前提（`x86-64_avx-mkl-vs2019`），与 #314 的 Windows 原生成品 + CPU 工作流一致，但把「CPU 必须 AVX」变成了插件 manifest / 文档要声明的硬件前提 [实测·文档 `download_lib.html#windows` + 实测·API README 兼容性]。

### 2.3 许可与再分发

| 组件 | 许可 | 来源 |
|---|---|---|
| PaddleOCR 代码 | Apache-2.0 | [实测·API] `PaddlePaddle/PaddleOCR --jq .license.spdx_id`、`contents/LICENSE`、`readme/README_cn.md:292-293`「本项目采用 Apache 2.0 许可证发布」、`docs/index/index.md:121-123` |
| PaddlePaddle / Paddle Inference | Apache-2.0（`Copyright (c) 2016 PaddlePaddle Authors`） | [实测·API] `PaddlePaddle/Paddle --jq .license.spdx_id` + `contents/LICENSE` |
| PaddleOCR-json | Apache-2.0 | [实测·API] `hiroi-sora/PaddleOCR-json --jq .license.spdx_id` + `contents/LICENSE` |
| 官方模型权重（`paddle-model-ecology.bj.bcebos.com/.../*_infer.tar`、`models_v*.zip`） | **未找到随文件/仓库的独立许可声明** | [未实测/纸面]：本次只读到 `docs/version3.x/pipeline_usage/OCR.md` 的模型下载链接与「模型存储大小（MB）」列，以及 README 的模型引用；`deploy/cpp_infer/THIRD_PARTY_LICENSES` 目录仅含 `tensorRT_Pro/LICENSE` [实测·API] |
| MKL / OpenCV / onnxruntime / paddle2onnx / oneDNN 等运行库 | 各有独立许可，未逐项核对 | [未实测]；`third_party/` 目录存在且不为空由官方构建指南证实 [实测·API] |

Apache-2.0 §4 同样允许再分发（见 §1.3），所以**代码/引擎二进制随产品分发许可无障碍**；但**模型权重与第三方运行库的再分发条款是本 effort 未闭合的许可风险**，必须在第 2 波定案前逐项核对（待验证清单）。

### 2.4 体积量级（本次核对到的一手数值）

| 项 | 字节数 | 来源 |
|---|---|---|
| `paddle_inference.zip` 3.0.0 Windows CPU `x86-64_avx-mkl-vs2019` | 83,959,479 B | [实测·HEAD] `paddle-inference-lib.bj.bcebos.com/3.0.0/cxx_c/Windows/CPU/x86-64_avx-mkl-vs2019/paddle_inference.zip` |
| `paddle_inference.zip` 3.0.0-beta1 同路线（PaddleOCR-json 构建指南引用） | 79,915,351 B | [实测·HEAD] |
| `PP-OCRv5_mobile_det_infer.tar` | 4,935,680 B | [实测·HEAD] 官方 `paddle-model-ecology` |
| `PP-OCRv4_mobile_det_infer.tar` | 4,935,680 B | [实测·HEAD] |
| `PP-OCRv4_mobile_rec_infer.tar` | 11,048,960 B | [实测·HEAD] |
| `PP-OCRv5_mobile_rec_infer.tar` | 16,834,560 B | [实测·HEAD] |
| `PP-OCRv5_server_rec_infer.tar` | 84,869,120 B | [实测·HEAD] |
| `PaddleOCR-json_v1.4.1_windows_x64.7z` | 92,736,768 B | [实测·API] `hiroi-sora/PaddleOCR-json/releases/latest` |
| `models_v1.4.1.zip` | 58,091,983 B | [实测·API] `releases/tags/v1.4.1-dev` |
| 官方 `OCR.md` 中模型存储大小（MB）列 | 检测 1.9～109 MB；识别 4.4～182 MB（不同档位） | [实测·API] `docs/version3.x/pipeline_usage/OCR.md` 的「模型存储大小（MB）」列 |

量级结论：引擎运行库 `10^2 MB`；中文最小 det+cls+rec 组合 `10^1 MB` 量级、服务端档可到 `10^2 MB`；整套 CPU 插件包 `10^2 MB`（压缩）到 `10^2～10^3 MB`（部署态，README 自述 369MB）。**解压后实际目录体积、安装包真实增量均 [未实测]**。

---

## 3. 与 vendored 离线构建的边界

- 本仓库的离线构建只覆盖 **Cargo 依赖**：`.cargo/config.toml:1-5` 把 `crates-io` 替换为 `directory = "vendor"`；CI 用 `cargo build/test/clippy --offline` [仓库事实 `.cargo/config.toml:1-5`、`.github/workflows/ci.yml:57-64,120-127`]；`AGENTS.md` 要求「crates 全部离线 vendor」且`vendor/` 零变化为默认。
- sidecar 是**外部进程 + 声明式 manifest**，不产生 `Cargo.toml` 依赖、不进 `Cargo.lock`、不走 `cargo build`，因此**确实不触碰 `vendor/`**：「外部进程插件是否真的不触碰 vendor/」的答复是**是**（就 Cargo 层而言）[仓库事实 + #314 Notes charting 轮口径 1、6]。
- #105 记录的风险是「Rust 绑定编译进 crate」才有的：`docs/ocr-engine-selection.md:17` 写 leptess「依赖系统 `libleptonica`/`libtesseract`（bindgen 编译期生成绑定），离线链路还需 C/C++ 工具链与系统库」[纸面：docs.rs Build dependencies]，`docs/ocr-engine-selection.md:67` 把「`leptess` 的离线构建可行性（系统库版本、bindgen、模型分发）」列为未验证项。**sidecar 形态下这条编译期风险消失**：没有 bindgen、没有系统库链接、没有 `vendor/` 刷新；风险转移为「插件包自身的 Windows 二进制/资源如何随 NSIS 安装包分发」——即 #314「Not yet specified」里的「离线安装单位」，本票只提供体积/形态事实，不裁定安装流程。
- `crates/parsers/src/ocr.rs:165` 的 `OcrEngine` trait、`crates/parsers/src/dispatch.rs:147` 的 `register_ocr`、`ocr` feature 默认关 [仓库事实；`crates/parsers/src/ocr.rs:9-11,264,352`] 是**进程内** seam，与 sidecar 契约并行不悖：#105 的选型文档推荐 macOS Vision，`#314` Notes 已把它标注为「与 ADR-0006 的 Windows 首版不符，视为历史口径」，本票不重开该裁定。

---

## 4. 体积量级对离线安装包与数据目录的影响

| 维度 | Tesseract 工作流 | PaddleOCR 工作流 |
|---|---|---|
| 引擎 + 中文模型（压缩/发行态） | `10^1 MB` 量级（fast 中文 2.4 MB；整套安装器 26.6～50.2 MB） | `10^2 MB` 量级（推理库 84.0 MB；整套 7z 92.7 MB；模型 zip 58.1 MB） |
| 量级差 | 基准 | 约高 1 个数量级（引擎侧） |
| 数据目录影响 | `tessdata/` 与 exe 同包或由 `--tessdata-dir` 指向；`TESSDATA_PREFIX` 需父目录语义 [实测·文档] | `models/` 与 exe 同目录是默认约定，`models_path` 可解耦 [实测·API `PaddleOCR-json/README.md`] |
| 与 NSIS 安装包关系 | 随包目录即可，无需注册表/安装器 | 随包目录即可，但 `10^2 MB` 级资源进入 NSIS per-user 包（ADR-0006 §5「Windows 10 1809+ x64，NSIS per-user」[仓库事实 `docs/adr/0006-windows-native-build-and-deferred-platform-capabilities.md:11`]）会显著增大安装包；是否外挂/按需安装由第 2 波裁定 |

以上均为**量级**，不是承诺值；真实安装包增量须在 Windows 原生构建下量一次 [未实测]。

---

## 5. 「纯插件自报」限额口径可用的量级（只给区间，不定值）

#314 已裁定「限额与错误分类由插件负责，宿主原样透传；插件进程挂死无宿主兜底」。因此本票**不提定值**，只给能支撑 manifest 字段设计/验收区间的量级锚点：

| 口径 | 可用量级区间 | 依据 |
|---|---|---|
| 单图输入字节 | 上限 `10^0～10^2 MiB` 区间（常见图片 `10^0 MiB` 量级；仓库既有抽取上限 10 MiB；PDF 文件上限 64 MiB） | [仓库事实] `crates/parsers/src/lib.rs:58` `MAX_BYTES = 10 * 1024 * 1024`；`crates/parsers/src/pdf.rs:55` `PDF_MAX_FILE_BYTES = 64 * 1024 * 1024`；`docs/ocr-engine-selection.md:64` 记「单图字节上限（当前 `OcrExtractor` 复用 `MAX_BYTES` = 10 MiB）」并标为未定项 |
| 输出字符 | 上限 `10^6～10^7 字符` 区间；单图 OCR 实际输出应远低于此 | [仓库事实] `crates/parsers/src/pdf.rs:50` `PDF_MAX_EXTRACTED_CHARS = 20_000_000`；`pdf.rs:270` 用 `chars > 2_000_000` 作压力样本判据；`pdf.rs:44-49` 注明 64 MiB PDF 约 16M 字符、守卫是「比现实高一阶」；`docs/ocr-engine-selection.md:64` 把「输出字符上限」列为未定项 |
| 墙钟耗时 | `10^0～10^1 s` 区间（识别）；初始化另计 `10^{-1}～10^0 s` | [仓库事实] `crates/parsers/src/pdf.rs:21` `PDF_TIMEOUT = 5s`；`docs/ocr-engine-selection.md:91` 的「1080p 图片单张 P50 ≤2s（Apple Silicon）」明确标为**纸面目标、尚未实测**；[纸面] `PaddleOCR-json/README.md` 自述初始化约 0.6s、`limit_side_len = 960`、`enable_mkldnn`；`docs/version3.x/pipeline_usage/OCR.md` 的「CPU推理耗时（ms）」列为模型推理耗时、不含前后处理 |
| 内存 | `10^2～10^3 MB` 量级（Paddle 路线） | [纸面] `PaddleOCR-json/README.md` 对比表「建议预留内存 2000MB」「组件体积（部署）369MB」 |
| 失败分类词汇 | `TooLarge` / `Timeout` / `Engine` / `InvalidImage` / `UnsupportedLanguage` 五档可复用 | [仓库事实] `crates/parsers/src/ocr.rs:135-148` `OcrError`、`ocr.rs:341-350` 到 `ExtractError` 的映射；但 sidecar manifest 的字段全集是 #315 的 fog，本票不裁定 |

**全部未实测**：本票没有跑任何引擎、没有量单图字节/字符/耗时，上述区间是仓库既有守卫与上游纸面数据给出的**量级边界**，用于第 2 波定案时收敛区间，不是可写进 manifest 的定值。

---

## 6. 待验证清单（第 2 波 #318 / 执行票必须补齐）

**许可类（本 effort 未闭合）**
- [ ] PP-OCR 官方推理模型权重（`*_infer.tar` / `models_*.zip`）是否有独立许可声明、是否允许随商业/免费桌面产品再分发；本次只在 `docs/version3.x/pipeline_usage/OCR.md` 找到下载链接与大小，未找到许可文本。
- [ ] `paddle_inference/third_party/` 内 MKL / oneDNN(mkldnn) / onnxruntime / paddle2onnx / OpenCV 各 DLL 的许可与再分发条款（尤其是 Intel MKL 的运行时再分发）。
- [ ] Apache-2.0 §4(d) 的 NOTICE 归属声明在各仓库是否存在、插件包内如何随附。

**组装 / 体积类**
- [ ] `vcpkg install tesseract:x64-windows-static` 在 Windows 原生 MSVC 下产出的自包含 `tesseract.exe` 实际体积、以及是否仍依赖 `vcomp140.dll` / VC++ Redistributable。
- [ ] 预置 `tessdata/` + `--tessdata-dir` / `TESSDATA_PREFIX` 的 Windows 相对路径语义（父目录 vs 目录）实测。
- [ ] `paddle_inference.zip` 解压后 `paddle/` 与 `third_party/` 的实际目录体积，以及最小可运行 DLL 集合。
- [ ] 官方 PP-OCR det/cls/rec 中文最小组合解压后的实际体积（本次只有 `.tar` 的 `Content-Length` 与 README 的「约 10MB / 组」纸面值）。
- [ ] 插件包进入 NSIS per-user 安装包后的真实增量，与「外挂组件/按需安装」取舍。

**引擎实测类（本票明确不做）**
- [ ] 两条工作流在 Windows x64 CPU（含无 AVX 机器）上的单图字节/字符/耗时分布，用于把 §5 的区间收敛成 manifest 定值。
- [ ] 中文截图/竖排/表格/低对比度的质量对拍（`docs/ocr-engine-selection.md` §3/§4/§5 的清单仍有效，只是目标平台换成 Windows）。
- [ ] `PaddleOCR-json` 自述的 100MB 压缩 / 369MB 部署 / 0.6s 初始化 / 2000MB 内存，在目标机器上的复核。

**契约类（属第 1 波 #315/#316 的 fog，本票只标出依赖）**
- [ ] manifest 是否声明「硬件前提（AVX / VC++ 运行库）」「资源目录（`tessdata/` 或 `models/`）」「LICENSE/NOTICE 随附方式」。
- [ ] 插件自报限额与错误分类如何落到 #98 的 `FailReason` / CSV / coverage 面板而不破坏其口径（#314 Notes 记下的命名代价）。

---

## 7. 本次可复核命令（一手来源清单）

```sh
# 许可 SPDX 与许可文本
gh api repos/tesseract-ocr/tesseract --jq .license.spdx_id
gh api repos/tesseract-ocr/tessdata_fast/contents/LICENSE --jq .content | base64 -d
gh api repos/DanBloomberg/leptonica/contents/leptonica-license.txt --jq .content | base64 -d
gh api repos/PaddlePaddle/PaddleOCR/contents/LICENSE --jq .content | base64 -d

# 文件/发行包体积
gh api repos/tesseract-ocr/tessdata_fast/contents/chi_sim.traineddata --jq .size
gh api repos/tesseract-ocr/tessdata_best/contents/chi_sim.traineddata --jq .size
gh api repos/tesseract-ocr/tesseract/releases/tags/5.5.3 --jq '[.assets[]|{name,size}]'
gh api repos/hiroi-sora/PaddleOCR-json/releases/latest --jq '[.assets[]|{name,size}]'
curl -sIL https://paddle-inference-lib.bj.bcebos.com/3.0.0/cxx_c/Windows/CPU/x86-64_avx-mkl-vs2019/paddle_inference.zip | grep -i Content-Length
curl -sIL https://paddle-model-ecology.bj.bcebos.com/paddlex/official_inference_model/paddle3.0.0/PP-OCRv5_mobile_rec_infer.tar | grep -i Content-Length

# 形态 / 依赖 / 部署
gh api repos/UB-Mannheim/tesseract/contents/nsis/tesseract.nsi --jq .content | base64 -d | sed -n '61p;240,305p'
gh api 'repos/PaddlePaddle/PaddleOCR/contents/deploy/cpp_infer/docs/windows_vs2019_build.md?ref=release/2.8' --jq .content | base64 -d
gh api repos/hiroi-sora/PaddleOCR-json/contents/cpp/README.md --jq .content | base64 -d
```

官方文档：tessdoc `Installation.html` / `Data-Files.html` / `Command-Line-Usage.html` / `Compiling.md`（`tesseract-ocr/tessdoc` 仓库）、`paddlepaddle.org.cn/inference/master/guides/install/download_lib.html#windows`、`PaddlePaddle/PaddleOCR/docs/version3.x/pipeline_usage/OCR.md`。
