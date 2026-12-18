# OCR 插件的许可与硬件前提核对（票 #321 · map #314 research 子票）

- 产出分支：`research/ocr-plugin-prerequisites`（基于 `main`）；本文件只写结论与出处，不改代码、不改 `vendor/`、不实现插件、不跑引擎实测、不开 PR、不合入 main。
- 前置事实：`research/ocr-offline-packaging` 分支 `docs/research/ocr-offline-packaging.md`（commit `27f68ab8`，票 #317）。本票不重复 #317 已闭合的打包/体积事实，只核对 #317 §6 待验证清单中属于 #318 定案第 6 条的部分，并补上 #318 定案第 3 条点名的跨平台前提。
- 边界：只取事实与许可，不裁定引擎。结论供 #318 终裁与第 2 波执行票 #323 使用。
- 环境：WSL2 Ubuntu 24.04.5（Linux），无 Windows / macOS 原生机；Windows 构建、PE 依赖、macOS 构建、引擎运行均未实测。一手来源经 `gh api`（GitHub 仓库/文件/issue）、`curl`（Paddle BOS 归档、Apple 文档 JSON、Microsoft Learn、Intel 官方页）读取。

## 来源与置信度约定

沿用 `docs/research/ocr-offline-packaging.md` 与 `docs/ocr-engine-selection.md:7` 的分级：

| 标记 | 含义 |
|---|---|
| [实测·API] | 本次经 `gh api` 读到的 GitHub 仓库/文件/元数据/issue（附仓库路径与 ref） |
| [实测·归档] | 本次把公开发行包下载到 `/tmp/321/`、用 `unzip -l`/`unzip -p`/`tar -tvf`/`strings` 读到的内容（只读元数据与文本，不执行二进制、不跑引擎） |
| [实测·本地包] | 本机 Ubuntu `apt-cache` / `apt-get download` 后 `dpkg-deb -x` 读到的包元数据、版权文件与 man page |
| [实测·文档] | 官方文档/源码行/Apple、Microsoft、Intel 官方页面直接文本 |
| [纸面] | 依据上述一手事实推断的可行性/行为，未在目标平台跑过 |
| [未实测] | 本机无法执行（Windows 原生构建、PE dump、解压后实际运行、macOS 构建） |
| [未核实] | 下载失败 / 来源无公开文本 / 官方未答复，未取得一手确认 |

所有结论附出处；没有推算出来的精确数值。

---

## 0. 结论摘要

### A. Paddle 路线（第二插件前置，不阻塞 Tesseract 方向）

1. **官方 PP-OCR 模型权重没有找到独立许可声明**。`PP-OCRv5_mobile_det_infer.tar` 内只有 `inference.yml` / `inference.pdiparams` / `inference.json`，没有 LICENSE/NOTICE [实测·归档]；`docs/version3.x/pipeline_usage/OCR.md` 全文无 license/许可/版权字样 [实测·API]；仓库级 Apache-2.0（PaddleOCR / PaddleX / Paddle / PaddleOCR-json）只明确覆盖仓库代码。PaddleX issue #5187、#5102 追问权重许可/再分发，截至 2026-12-18 无官方答复 [实测·API]。→ **权重能否随桌面产品再分发仍是未闭合的法律风险**，不阻塞 Tesseract 方向；PaddleOCR-json `models_v1.4.1.zip` 下载中断，内容 [未核实]。
2. **Paddle 运行库许可条款已逐项定位，但官方发行 zip 不带任何许可文本**：
   - 官方 `paddle_inference.zip` 3.0.0 Windows CPU `x86-64_avx-mkl-vs2019`（83,959,479 B）的 `third_party/install/` 只有 `cryptopp / gflags / glog / mklml / onednn / protobuf / utf8proc / xxhash / yaml-cpp`，**没有 onnxruntime / paddle2onnx / opencv**，也**没有任何 LICENSE/NOTICE/COPYING** [实测·归档]。
   - **Intel MKL**：`mklml.dll` + `libiomp5md.dll`（MKL 2019.0.5）来自构建脚本下载的 `mklml_win_2019.0.5.20190502.zip`；其 `license.txt` = **Intel Simplified Software License (Version April 2018)**，`third-party-programs.txt` = 无第三方程序 [实测·归档]。ISSL 允许不改动再分发，须随附版权与条款文本、不得背书、禁止逆向；无版税/份数限制（Intel FAQ ID 747319、页面 ID 658455）[实测·文档]。
   - **oneDNN** `mkldnn.dll` 3.6.2 = Apache-2.0 [实测·归档/API]；仓库另有 `src/common/ittnotify/LICENSE.BSD` [实测·API]。
   - **onnxruntime** MIT（含 334,795 B `ThirdPartyNotices.txt`）、**paddle2onnx** Apache-2.0、**OpenCV** 4.5.5/4.7.0 Apache-2.0 [实测·API]；三者不在 3.0.0 zip 内（2.8 构建指南要求从 `third_party/install/{onnxruntime,paddle2onnx}` 拷 DLL；3.x Windows 指南只列 `paddle_inference.dll`、`common.dll`、`abseil_dll.dll`、`polyclipping.dll`、`opencv_world470.dll`）[实测·API]。
   - 结论：许可类型上可行，但**插件包必须自行补齐全部许可/归属文本**。

### B. Tesseract 路线（本轮必查）

3. **`vcpkg install tesseract:x64-windows-static` 的默认构建不依赖 `vcomp140.dll` / VC++ Redistributable** [纸面，基于构建配置]：triplet `x64-windows-static` = `VCPKG_CRT_LINKAGE static`（`/MT`、静态 CRT，`scripts/toolchains/windows.cmake:3,59-62`）；Tesseract CMake `OPENMP_BUILD` 默认 `OFF`（`CMakeLists.txt:91`），vcpkg portfile 不开启 OpenMP，故不链接 OpenMP 运行时。`Compiling.md:191` 的「may still require ... `vcomp140.dll`」是条件性提醒，当前默认配置不触发 [实测·API]。**实际 PE 依赖未在 Windows 上用 `dumpbin /dependents` 验证** [未实测]，列为 #323 验收/手测项。

4. **`--tessdata-dir` 与 `TESSDATA_PREFIX` 在 5.5.x 源码里都指向 tessdata 目录本身，不是父目录** [实测·文档·源码]：`src/tesseract.cpp:398-400` 把 `--tessdata-dir` 存为 datapath；`src/ccutil/ccutil.cpp:56-60` 令 `datadir = argv0`（命令行）或 `datadir = tessdata_prefix`（环境变量）；`src/ccmain/tessedit.cpp:83-93` 直接拼 `datadir + lang + ".traineddata"`，报错文案也是「set ... to your "tessdata" directory」。相对路径按**进程 CWD** 解析；仅当两者均未提供（或 `TESSDATA_PREFIX` 指向不存在的路径→告警并忽略）时，`_WIN32` 分支才探测 `<exe 目录>/tessdata`（`ccutil.cpp:49-77`）。man page（`doc/tesseract.1.asc@5.5.5:304-305`）与 tessdoc `Command-Line-Usage.md:29,33` 的「父目录」说法与源码矛盾，`Data-Files.md:14` 的 `--tessdata-dir ./tessdata` 示例才与源码一致。**#317 的「TESSDATA_PREFIX 应指向父目录」应更正为目录本身**。建议始终传绝对路径 `--tessdata-dir <plugin>/tessdata`。

5. **官方 DLL 组合（`UB-Mannheim/tesseract` `nsis/tesseract.nsi:265-281`）可作 fallback，但成本高于静态 exe** [纸面]：安装清单为 `tesseract.exe`、`libtesseract-*.dll`、`../dll/*.dll`（由 `nsis/find_deps.py` 收集的 MSYS2 运行时依赖 DLL）、`winpath.exe`、`doc/`（AUTHORS/LICENSE/README.md）、`tessdata/{pdf.ttf,configs/*,tessconfigs/*}`，**不含 `.traineddata`**（安装期用 `inetc::get` 从 tessdata_fast 下载，`nsi:248-258`）[实测·API]。官方构建显式 `--disable-openmp`（`nsis/build.sh:185-186`），故该组合也不需 `vcomp140.dll`；运行 exe 不读安装器写的注册表，拷贝目录 + 自备 traineddata + `--tessdata-dir` 即可。代价：需从官方安装器提取文件（需 7z 或 Windows）、要另行随附 MSYS2 运行时 DLL 的许可文本、仍要自备 traineddata；未实测提取与运行 [未实测]。

### C. 许可随附

6. **Apache-2.0 §4(d) 的 NOTICE 在 Tesseract / tessdata_fast / tessdata_best / Leptonica 四个仓库均不存在** [实测·API·全树检索]；根目录只有 `LICENSE`（Tesseract 与 tessdata_fast 的 11,358 B Apache-2.0 全文逐字节相同；tessdata_best 为 10,173 B 同文去附录）与 Leptonica 的 `leptonica-license.txt` (1,521 B)。因此 §4(d) **不触发**；二进制随附义务 = §4(a) 给接收者一份许可证副本 + Leptonica 第 2 条**在随附文档/材料中复制版权声明、条件与免责声明全文**。插件包建议：`LICENSES/Apache-2.0.txt` + `LICENSES/leptonica-license.txt` + `THIRD_PARTY_NOTICES.md`。vcpkg 静态构建会在 `installed/x64-windows-static/share/<port>/copyright` 产出聚合文本（`ports/tesseract/portfile.cmake:122`、`ports/leptonica/portfile.cmake`；`scripts/cmake/vcpkg_install_copyright.cmake:21,41`），打包时可直接收集 [实测·API]。Leptonica 全文见 §3.2。

### D. 跨平台前提

7. **Linux `poppler-utils`**：Ubuntu 24.04 noble/main 有 `poppler-utils 24.02.0-1ubuntu9.11`（安装后 718 KiB，依赖 libpoppler134/libc6/libcairo2/libfreetype6/liblcms2-2/libstdc++6），**本 WSL 未预装**（`which pdftoppm` 无结果）[实测·本地包]。上游 COPYING 为 GPL v2（1991-06）；Ubuntu copyright 记「GPL-2 or GPL-3，Poppler contributions = GPL v2+」[实测·本地包]。作为**系统包、不随包分发、外部子进程调用**，本项目发行物不承担 GPL 分发义务；插件必须检测缺失并报出 `requires_system_pdf_renderer` 类错误。调用约定见 §4.1（`pdftoppm -png -r 150 -f N -l N -singlefile in.pdf outprefix`，`-singlefile` 输出确定名 `<outprefix>.png`）。
8. **macOS / Windows API 版本地板均低于项目发布目标**：PDFKit 框架与 `PDFDocument`/`PDFPage` macOS 10.4+，`PDFPage.thumbnail(of:for:)` macOS **10.13+**（#318 定案写的「10.4+」只对框架成立）；CoreGraphics 框架文档记 macOS 10.8+，`CGPDFDocument`/`CGContext` 符号页仅列 macOS（无 introducedAt）[实测·文档·Apple JSON]。`Windows.Data.Pdf` 的 `PdfDocument`/`PdfPage`/`PdfPageRenderOptions` 属 `UniversalApiContract v1.0`，**introduced in 10.0.10240.0（Windows 10 1507）**[实测·文档·Microsoft Learn]。ADR-0006 决策 5 的发布目标是 Win10 1809+ x64、macOS 12+，两者均高于上述 API 地板，**无版本冲突** [纸面]。

### 对 #318 终裁与 #323 的含义（不裁定引擎，只列事实）

- Tesseract 方向的硬件/许可前提**在本票范围内已闭合**：无 VC++ 运行库/OpenMP 默认依赖（待 Windows `dumpbin` 复核）；目录语义已按源码纠正为「指向 tessdata 目录本身」；许可文本可随附且无 NOTICE 障碍。执行票应把「Windows 原生验证 `dumpbin /dependents`、`--tessdata-dir` 绝对路径行为、许可文件随包」列入验收。
- Paddle 第二插件：运行库许可均可再分发（MKL 为 ISSL）且能补齐文本；**唯一未闭合项是官方模型权重许可/再分发书面确认**（[未核实]）。

---

## 1. Paddle 路线（第二插件前置，不阻塞本轮方向）

### 1.1 官方 PP-OCR 模型权重

| 检查项 | 结果 | 出处 |
|---|---|---|
| 官方 `PP-OCRv5_mobile_det_infer.tar` | 4,935,680 B；tar 内只有 `PP-OCRv5_mobile_det_infer/{inference.yml, inference.pdiparams (4,692,937 B), inference.json (229,777 B)}`，**无 LICENSE/NOTICE** | [实测·归档] `curl https://paddle-model-ecology.bj.bcebos.com/paddlex/official_inference_model/paddle3.0.0/PP-OCRv5_mobile_det_infer.tar` + `tar -tvf` |
| `docs/version3.x/pipeline_usage/OCR.md` | 2,879 行模型表（含 `*_infer.tar` 链接与大小），全文检索 `license/许可/apache/商用/版权/开源协议` **0 命中** | [实测·API] `PaddlePaddle/PaddleOCR@main` |
| 仓库级许可 | PaddleOCR / PaddleX / Paddle / PaddleOCR-json 均 Apache-2.0；README 均写「released under Apache 2.0」（PaddleOCR `README.md:292-293`、PaddleX `README.md:1157-1159`） | [实测·API] `.license.spdx_id` + LICENSE |
| 官方是否回应权重许可 | PaddleX #5187（UVDoc 权重来源/Apache-2.0 范围/离线再分发，8 问）与 #5102（PP-LCNet 行人属性权重许可）均 OPEN、无官方维护者回复（#5102 仅一条催问） | [实测·API] 2026-12-18 `gh issue view` |
| `models_*.zip` | PaddleOCR-json `v1.4.1-dev` 的 `models_v1.4.1.zip`（58,091,983 B）两次下载在 3.4–5.2 MB 处被重置，未能检查内容；它本身是第三方再封装，不是 Paddle 官方权重发布 | [未核实] |

**结论**：官方未对权重文件本身给出独立许可文本或再分发许可说明；代码许可证不当然等于权重许可证。**Paddle 作为第二插件的前置因此仍未闭合**，需要产品/法务向 Paddle 官方确认或显式承担风险；不影响 Tesseract 方向终裁。

### 1.2 `paddle_inference` 第三方 DLL 许可与再分发

下载并完整检查 `https://paddle-inference-lib.bj.bcebos.com/3.0.0/cxx_c/Windows/CPU/x86-64_avx-mkl-vs2019/paddle_inference.zip`（83,959,479 B，2025-03-24 打包）[实测·归档]：

| 组件 | 文件与字节数 | 许可 / 再分发条款 | 出处 |
|---|---|---|---|
| Paddle Inference | `paddle/lib/paddle_inference.dll` 121,158,656 B、`common.dll` 687,104 B；`version.txt` = Paddle 3.0.0（commit `6ed5dd38`，WITH_MKL: ON，WITH_ONEDNN: ON，MSVC 19.29） | Apache-2.0（仓库级）→ §4(a) 随附许可证 | [实测·归档/API] |
| Intel MKL (mklml) + libiomp | `third_party/install/mklml/lib/mklml.dll` 92,649,344 B、`libiomp5md.dll` 1,726,848 B；`mkl_version.h` = 2019.0.5 / 2019-05-02 | **ISSL Version April 2018**（见 §1.3 文本）；`third-party-programs.txt` 写明无第三方程序 | [实测·归档] `mklml_win_2019.0.5.20190502.zip` |
| oneDNN | `third_party/install/onednn/lib/mkldnn.dll` 47,322,112 B；`dnnl_version.h` = 3.6.2 | Apache-2.0；仓库另含 `src/common/ittnotify/LICENSE.BSD` | [实测·归档/API] |
| 其余静态库/头 | cryptopp-static、gflags、glog、libprotobuf、utf8proc、xxhash、yaml-cpp（各自 `.lib` + include） | Crypto++（public domain + Boost 1.0）、gflags BSD-3-Clause、glog BSD-3-Clause、protobuf BSD-3-Clause、utf8proc MIT、xxHash BSD-2-Clause、yaml-cpp MIT | [实测·归档/API] 各仓库 License 文件 |
| 许可文本是否在 zip 内 | **0 个 LICENSE/NOTICE/COPYING/README 文件**（`unzip -l` 711 行全表检索） | 分发时必须自行补齐 | [实测·归档] |

### 1.3 Intel MKL / mklml 的许可与再分发（重点）

`paddle` 的 `cmake/external/mklml.cmake`（WIN32 分支）下载 `https://paddlepaddledeps.bj.bcebos.com/mklml_win_2019.0.5.20190502.zip`（29,411,961 B）；该 zip 内 **`license.txt` 是唯一许可文件**，`third-party-programs.txt` 全文为「There are no Third Party Programs ... included in this version of the Intel(R) Math Kernel Library.」[实测·归档]。`license.txt` 关键条款（Intel Simplified Software License, Version April 2018, Copyright (c) 2018 Intel Corporation）：

- 「Use and Redistribution. You may use and redistribute the software (the "Software"), without modification, provided the following conditions are met:」
  - 「Redistributions must reproduce the above copyright notice and the following terms of use in the Software and in the documentation and/or other materials provided with the distribution.」
  - 「Neither the name of Intel nor the names of its suppliers may be used to endorse or promote products derived from this Software without specific prior written permission.」
  - 「No reverse engineering, decompilation, or disassembly of this Software is permitted.」
- 另有 limited patent license（仅限单独使用 Software）、无支持/终止/反馈归属等条款。

Intel 当前官方页（页面 ID 658455，2024-08-23 更新）把 Intel MKL 列为 ISSL 适用产品；MKL License FAQ（ID 747319）明确「Can I redistribute oneMKL? Yes, redistribution is allowed per the terms of the ISSL」「No royalty fees」「No redistribution limits」[实测·文档]。**结论：MKL 运行时随 Paddle 插件再分发可行（无版税/无份数限制），但插件 LICENSE 目录必须原样放入 `license.txt`（April 2018 版，随包控制版本）及其版权/条款文本，不得宣称获得 Intel 背书、不得逆向**。

### 1.4 onnxruntime / paddle2onnx / OpenCV

- 三者**都不在**本次检查的 3.0.0 `paddle_inference.zip` 中 [实测·归档]；`PaddleOCR/deploy/cpp_infer/docs/windows_vs2019_build.md@release/2.8:110-115` 要求从 `paddle_inference/third_party/install/onnxruntime/lib/onnxruntime.dll` 与 `.../paddle2onnx/lib/paddle2onnx.dll` 拷贝，外加 `opencv/build/x64/vc15/bin/opencv_world455.dll` [实测·API]；3.x 的 `docs/version3.x/inference_deployment/local_inference/cpp/OCR_windows.md:134-138` 只列 `paddle_inference.dll`、`common.dll`、abseil `abseil_dll.dll`、`polyclipping.dll`、`opencv_world470.dll`（未再提 onnxruntime/paddle2onnx）[实测·API]。
- 许可：OpenCV 4.5.5 与 4.7.0 的 `LICENSE` 均为 Apache-2.0（11,358 B）[实测·API]；`microsoft/onnxruntime` = MIT（`LICENSE` 1,073 B，仓库根有 334,795 B 的 `ThirdPartyNotices.txt`，使用其二进制时须一并携带）[实测·API]；`PaddlePaddle/Paddle2ONNX` = Apache-2.0（`develop` 分支 `LICENSE` 11,437 B）[实测·API]。
- 若第二插件按要求重新自编 PaddleOCR `deploy/cpp_infer`，具体取哪个版本的 onnxruntime/paddle2onnx DLL 由该插件执行票钉死；本票只给出各自许可与「必须随附 notice」的事实 [纸面]。

---

## 2. Tesseract 路线（本轮必查）

### 2.1 `vcpkg install tesseract:x64-windows-static` 的依赖与 VC++ 运行库

| 事实 | 出处 |
|---|---|
| vcpkg `tesseract` port 5.5.5；portfile 调 `vcpkg_cmake_configure` 时**未传** `-DOPENMP_BUILD=ON`，仅传 `USE_SYSTEM_ICU=True`、`CMAKE_REQUIRE_FIND_PACKAGE_Leptonica=ON`、`CMAKE_DISABLE_FIND_PACKAGE_OpenCL=ON`、`Leptonica_DIR=YES`、`LEPT_TIFF_RESULT=ON` 等 | [实测·API] `microsoft/vcpkg` `ports/tesseract/portfile.cmake:29-42` |
| Tesseract CMake：`option(OPENMP_BUILD "Build with openmp support" OFF)`；`find_package(OpenMP)` 与 `target_link_libraries(libtesseract PUBLIC OpenMP::OpenMP_CXX)` 都在 `if(OPENMP_BUILD)` / `if(OpenMP_CXX_FOUND)` 内 → 默认 OFF 不链 OpenMP | [实测·API] `tesseract-ocr/tesseract@5.5.5` `CMakeLists.txt:91,337-375,815-817` |
| vcpkg triplet `x64-windows-static`：`VCPKG_CRT_LINKAGE static` + `VCPKG_LIBRARY_LINKAGE static`；vcpkg Windows toolchain 据此设 `CMAKE_MSVC_RUNTIME_LIBRARY "MultiThreaded..."` 与 `/MT` → 静态 CRT，不依赖 `vcruntime140.dll` / `msvcp140.dll` / VC++ Redistributable | [实测·API] `microsoft/vcpkg` `triplets/x64-windows-static.cmake:2-3`、`scripts/toolchains/windows.cmake:3,59-62` |
| tessdoc 自述的注意：`vcpkg install tesseract:x64-windows-static` 构建「self-contained `tesseract.exe` (without any DLLs or runtime dependencies)」，但「It may still require one DLL for the OpenMP runtime, `vcomp140.dll`」 | [实测·API] `tesseract-ocr/tessdoc` `Compiling.md:184-191` |
| vcpkg `tesseract` 的**默认 features = `curl` + `libarchive`**（`vcpkg.json`）；`vcpkg install tesseract:x64-windows-static` 不带参数会把它们和 `leptonica` 默认 features（gif/openjpeg/webp）一起静态编入，并引入 zlib/libjpeg-turbo/libpng/tiff/giflib/openjpeg/libwebp 等静态依赖。要最小化可用 `tesseract[core]:x64-windows-static` | [实测·API] `ports/tesseract/vcpkg.json`、`ports/leptonica/vcpkg.json`、`ports/curl/vcpkg.json`、`ports/libarchive/vcpkg.json` |

**回答**：按当前 vcpkg port + Tesseract 5.5.5 CMake 默认值，`x64-windows-static` 构建**不启用 OpenMP（无 `vcomp140.dll` 依赖）、静态链接 CRT（无 VC++ Redistributable 依赖）**，故 `Compiling.md:191` 的 `vcomp140.dll` 提醒在默认路径下不触发 [纸面·构建配置推理]。**但未经实际二进制验证**（本机无 Windows 工具链，未跑 `dumpbin /dependents`，也未构建 vcpkg）[未实测]。若在 Windows 上手动加 `-DOPENMP_BUILD=ON` 会重新引入 OpenMP DLL；插件构建脚本应保持默认 OFF。

### 2.2 `--tessdata-dir` 与 `TESSDATA_PREFIX` 的语义（含 Windows 相对路径）

源码（`tesseract-ocr/tesseract`，5.5.0 / 5.5.3 / 5.5.5 / main 四版逐字一致）[实测·API]：

1. `src/tesseract.cpp:398-400@5.5.5`：`--tessdata-dir PATH` 把 `PATH` 存入 `datapath`，`api.Init(datapath, ...)` 传入 `TessBaseAPI::Init`。
2. `src/ccutil/ccutil.cpp:47-60@5.5.5`（`CCUtil::main_setup`）：
   - 先读 `getenv("TESSDATA_PREFIX")`；若该路径 `std::filesystem::exists()` 为 false，打印 `Warning: TESSDATA_PREFIX %s does not exist, ignore it` 并忽略（`:49-53`）。
   - `if (!argv0.empty()) datadir = argv0;`（`:56-57`，`--tessdata-dir` 的值直接作为数据目录）。
   - `else if (tessdata_prefix) datadir = tessdata_prefix;`（`:58-60`，环境变量值也直接作为数据目录）。
   - `_WIN32` 分支只在二者都未提供时用 `GetModuleFileName` 探测 `<exe目录>/tessdata`（`:61-77`）。
   - 仍为空时用编译期宏拼 `TESSDATA_PREFIX "/tessdata/"`，否则 `"./"`（`:81-90`），并补末尾 `/`（`:93-96`）。
3. `src/ccmain/tessedit.cpp:83-93@5.5.5`：`language_data_path_prefix = datadir; += lang; += "."; tessdata_path = prefix + ".traineddata"`；打不开时提示 `Please make sure the TESSDATA_PREFIX environment variable is set to your "tessdata" directory.` —— 源码自身明确「指向 tessdata 目录」。

**Windows 相对路径语义**：
- 两个选项传入的路径都会被**直接**当作 `tessdata` 目录（里面直接放 `chi_sim.traineddata`、`configs/`、`tessconfigs/`），**不会**在路径后自动追加 `tessdata`；传父目录会去找 `<父目录>/<lang>.traineddata` 而失败 [纸面·源码逻辑]。
- 相对路径由 `std::filesystem::exists()` 与后续文件打开按**进程当前工作目录（CWD）**解析；CWD 取决于 sidecar 的启动方式，不是 exe 所在目录。只有两项都缺省时的 `_WIN32` 分支才以 **exe 目录**为基准找 `tessdata/`（`ccutil.cpp:61-77`）[纸面·源码逻辑]。
- 官方文档存在**矛盾**：`doc/tesseract.1.asc@5.5.5:304-305` 写 `TESSDATA_PREFIX/tessdata/foo.traineddata`；tessdoc `Command-Line-Usage.md:29,33` 写「TESSDATA_PREFIX should be set to the parent directory of "tessdata"」，且同页示例 `--tessdata-dir /usr/share` 假设 `/usr/share/tessdata/`；但 tessdoc `Data-Files.md:14` 的示例是 `tesseract --list-langs --tessdata-dir ./tessdata` [实测·API]。以源码为准，**#317 文档里「TESSDATA_PREFIX 应指向 tessdata 的父目录」的说法应更正**。
- **建议（给 #323）**：manifest/宿主一律传**绝对路径** `--tessdata-dir <插件目录>/tessdata`，不依赖 `TESSDATA_PREFIX` 与 CWD；Windows 上 `/` 分隔符源码可接受（`datadir += '/'`）。真机行为仍待 Windows 手测 [未实测]。

### 2.3 官方 DLL 组合作为 fallback 的可行性

- `UB-Mannheim/tesseract` `nsis/tesseract.nsi:260-288`：`Section -Main` 安装 `tesseract.exe`、`libtesseract-*.dll`、`../dll/*.dll`（交叉构建时由 `nsis/build.sh:217-227` 的 `make_dll_links` 调 `nsis/find_deps.py --dlldir "$MINGW/bin"` 收集的 MSYS2/编译器运行时 DLL，含 C++ 标准库、unwinder、threads）、`winpath.exe`、`doc/*.html`、`tessdata/pdf.ttf`、`tessdata/configs/*`、`tessdata/script/`、`tessdata/tessconfigs/*`；`doc/` 下还有 `AUTHORS`、`LICENSE`、`README.md`（`nsi:282-287`）[实测·API]。
- `tessdata/*.traineddata` **不在安装器内**：`!macro Download_Lang_Data` 用 `inetc::get` 从 `https://raw.githubusercontent.com/tesseract-ocr/tessdata_fast/main/${Lang}.traineddata` 联网下载（`nsi:61,248-258`）[实测·API]；因此 fallback 仍需自备模型文件。
- 官方构建命令 `configure --disable-openmp`（`nsis/build.sh:185-186`）→ 该组合**不依赖 `vcomp140.dll`** [实测·API]；exe 仍是 MSYS2 clang 交叉编译产物，依赖清单里的 MSYS2/Lec/图像编解码 DLL 全部随安装器复制在同一目录。
- 运行期不依赖注册表：Tesseract 代码只读命令行、`TESSDATA_PREFIX`、exe 目录、编译期宏或 `./`（§2.2），安装器写的 HKLM 键只用于卸载/开始菜单；故把安装后的目录复制为插件目录，配 `--tessdata-dir <目录>/tessdata` 即可运行 [纸面·源码]。
- **可行性结论**：作为 fallback **技术可行** [纸面]，但要接受三项额外成本/前提：(a) 从官方 NSIS 安装器提取文件需要 Windows 或 7z 类工具，本机未试 [未实测]；(b) 许可随附范围扩大到 MSYS2 运行时及 leptonica 依赖的每个 DLL（远超 Tesseract/Leptonica 两份文本），须逐个收集 `copyright`；(c) 仍需自备 traineddata。相较静态 `x64-windows-static` 方案，只推荐在 2.1 的静态 exe 出现 Windows 原生问题（如仍依赖 VC++ 运行库）时启用。

---

## 3. 许可随附（Apache-2.0 §4(d) / NOTICE / Leptonica BSD）

### 3.1 NOTICE 文件存在性核查

对 `tesseract-ocr/tesseract@5.5.5`、`tesseract-ocr/tessdata_fast@main`、`tesseract-ocr/tessdata_best@main`、`DanBloomberg/leptonica@master` 做**递归全树路径检索**，筛选 `notice/copying/license*` [实测·API]：

| 仓库 | 找到的文件 | 是否存在 NOTICE |
|---|---|---|
| tesseract | `LICENSE`（11,358 B，Apache-2.0 全文含 APPENDIX） | 否 |
| tessdata_fast | `LICENSE`（11,358 B，与 Tesseract 的 LICENSE SHA-256 相同） | 否 |
| tessdata_best | `LICENSE`（10,173 B，同 Apache-2.0 正文去 APPENDIX） | 否 |
| leptonica | `leptonica-license.txt`（1,521 B；`src/` 与 `prog/` 另有同名副本） | 否 |

Apache-2.0 §4(d) 原文条件为「If the Work includes a "NOTICE" text file as part of its distribution, then any Derivative Works that You distribute must include a readable copy of the attribution notices contained within such NOTICE file...」[实测·API `tesseract/LICENSE` §4(d)]。四仓库均无 NOTICE（`tessdata_fast/README.md` 末句也仅写「All data in the repository are licensed under the Apache-2.0 License, see file LICENSE」）[实测·API]，故 **§4(d) 不触发**。仍须履行：
- §4(a)：任何接收者都要拿到 Apache-2.0 许可证副本；
- §4(b)：仅当修改了文件时，在修改文件加显著改动声明（本插件不修改上游文件，不触发）；
- §4(c)：保留源码中的版权/专利/商标/归属声明（针对源码分发；二进制分发也建议在 NOTICE 中列 Tesseract `AUTHORS` 与项目名）。
- Leptonica 的 BSD 型许可第 2 条（见 §3.2）要求二进制分发时**在随附文档/材料中复制版权声明、条件清单与免责声明全文**。

### 3.2 Leptonica 许可证全文（二进制分发必须复制的文本）

来源：`DanBloomberg/leptonica@master` `leptonica-license.txt`（1,521 B）[实测·API]，逐字如下：

```text
/*====================================================================*
 -  Copyright (C) 2001-2020 Leptonica.  All rights reserved.
 -
 -  Redistribution and use in source and binary forms, with or without
 -  modification, are permitted provided that the following conditions
 -  are met:
 -  1. Redistributions of source code must retain the above copyright
 -     notice, this list of conditions and the following disclaimer.
 -  2. Redistributions in binary form must reproduce the above
 -     copyright notice, this list of conditions and the following
 -     disclaimer in the documentation and/or other materials
 -     provided with the distribution.
 -
 -  THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS
 -  ``AS IS'' AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT
 -  LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR
 -  A PARTICULAR PURPOSE ARE DISCLAIMED.  IN NO EVENT SHALL ANY
 -  CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL,
 -  EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO,
 -  PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE, DATA, OR
 -  PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY
 -  OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING
 -  NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE OF THIS
 -  SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
 *====================================================================*/
```

### 3.3 插件包内的随附方式（建议，契约字段属 #319/#323）

- **文本落盘**：插件目录内放 `LICENSES/Apache-2.0.txt`（Tesseract 的 `LICENSE` 原文 11,358 B，同时满足 tessdata_fast 的 Apache-2.0 文本，两者逐字节相同）、`LICENSES/leptonica-license.txt`（上面 1,521 B 全文），以及 `THIRD_PARTY_NOTICES.md`（列 Tesseract、tessdata_fast 模型文件、Leptonica 的名称/版权/来源 commit 或版本）。这是外部文本文件而非仅展示在 UI 中，满足「documentation and/or other materials provided with the distribution」。
- **vcpkg 产物可直接收集**：`vcpkg_install_copyright` 会把许可文件装到 `installed/x64-windows-static/share/<port>/copyright`（`scripts/cmake/vcpkg_install_copyright.cmake:21,41`）；tesseract port 用 `SOURCE_PATH/LICENSE`（`ports/tesseract/portfile.cmake:122`），leptonica port 用 `leptonica-license.txt`。若用默认 features，`share/` 下还会有 leptonica 依赖（libjpeg-turbo/libpng/tiff/giflib/openjpeg/libwebp/zlib）与 curl/libarchive 的 `copyright`，打包脚本应把实际链接进 exe 的 port 的 `share/*/copyright` 一并收进插件 `LICENSES/` [实测·API]。
- **manifest 字段**：#318 第 6 条 fallback 写「若 §4 NOTICE 无法满足 → 插件包只作外挂手工安装、不随 NSIS 分发」；本次核查表明 NOTICE 不存在、§4(d) 不触发，随附两份文本即可满足，无需降级为外挂手工安装 [纸面]。是否把 `licenses` 写进 manifest 由 #319/#323 的契约定，不在本票范围。

---

## 4. 跨平台前提

### 4.1 Linux：`poppler-utils`（`pdftoppm`）作为系统包

**可用性** [实测·本地包]（本机 Ubuntu 24.04.5，`apt-cache`）：
- `poppler-utils` 在 noble/main & noble-updates/main，候选版本 `24.02.0-1ubuntu9.11`；安装后大小 `718 KiB`，包体 `211,678 B`。
- 依赖：`libpoppler134 (= 版本)`、`libc6 (>= 2.38)`、`libcairo2 (>= 1.17.8)`、`libfreetype6`、`liblcms2-2`、`libstdc++6 (>= 13.1)`；`Conflicts: pdftohtml`。
- **本机默认未安装**：`which pdftoppm` 无结果。即 Ubuntu 上它不是默认预装依赖，插件必须在调用前探测并在缺失时自报错误（与 #318 的 `requires_system_pdf_renderer` / manifest 声明对齐）。
- 许可：上游 `poppler/COPYING` = GNU General Public License Version 2, June 1991 [实测·文档]；Ubuntu 包 `usr/share/doc/poppler-utils/copyright` 写 `License: GPL-2 or GPL-3`，并注明「The license of the poppler core library is GPL v2 or GPL v3. All the Poppler contributions are licensed as GPL v2+」[实测·本地包]。因本项目**不随包分发 poppler-utils**、只调用系统已安装的可执行文件，发行物不产生 GPL 源码提供/链接义务 [纸面·法律常识层面，非法律意见]；若未来把 poppler 二进制放进插件包则需重新评估。

**调用约定**（来源：deb 包内 `usr/share/man/man1/pdftoppm.1.gz`，[实测·本地包]）：
- 语法：`pdftoppm [options] PDF-file PPM-root`；输入为 `-` 时从 stdin 读 PDF。
- 常用参数：`-f N` / `-l N` 起止页；`-r` DPI（默认 150，另有 `-rx`/`-ry`）；`-png` / `-jpeg`（默认 PPM；`-jpegopt` 可调质量）；`-scale-to` 或 `-scale-to-x/-y` 按像素限长；`-singlefile` 只写第一页且输出名不加页码；`-sep char` 页码分隔符（默认 `-`）；`-progress` 向 stderr 打「当前页 末页 文件路径」；`-cropbox`、`-hide-annotations`、`-gray`、`-mono`；退出码 0 成功、1 打开输出失败、2 PDF 权限、3 `/tmp` 失败、99 其他。
- 建议调用形态（逐页渲染 + 无页码歧义）：`pdftoppm -png -r 150 -f <page> -l <page> -singlefile <pdf> <tmp>/ocr-page` → 固定得到 `<tmp>/ocr-page.png`。非 `-singlefile` 时输出为 `<root>-<页码>.png`（页码位数随文档页数变化），不建议靠 glob 猜文件名 [纸面·手册]。渲染耗时/内存/DPI 对 OCR 质量的影响不在本票，留给 #322 [未实测]。

### 4.2 macOS：PDFKit / Quartz 最低版本

来源：Apple 开发者文档 JSON 元数据（`https://developer.apple.com/tutorials/data/documentation/...json`）[实测·文档]：

| 符号 | 支持平台与最低版本 |
|---|---|
| PDFKit 框架 | macOS **10.4**+（iOS 11+、Mac Catalyst 11+、visionOS 1.0+） |
| `PDFDocument` | macOS **10.4**+ |
| `PDFPage` | macOS **10.4**+ |
| `PDFPage.thumbnail(of:for:)`（ObjC `thumbnailOfSize:forBox:`） | macOS **10.13**+（iOS 11+） |
| CoreGraphics 框架（Quartz 2D） | macOS **10.8**+ |
| `CGPDFDocument` / `CGContext` | 平台列表含 macOS，**未给出 introducedAt**（无版本号字段） |

项目发布目标（ADR-0006 决策 5）为 **macOS 12+ universal**（后置阶段），高于 PDFKit 10.4 与 `thumbnail(of:for:)` 10.13，无版本冲突 [纸面]。#318 定案第 3 条写的「`PDFPage.thumbnail`，10.4+」应将「10.4+」归到 PDFKit 框架、成果方法本身是 10.13+；因发布目标 12+，结论不变。macOS 实际调用/渲染 [未实测]。

### 4.3 Windows：`Windows.Data.Pdf` 最低版本 vs ADR-0006

来源：Microsoft Learn（zh/en 同源）+ `MicrosoftDocs/winrt-api` 文档源（`windows.data.pdf/*.md`）[实测·文档]：

- 命名空间 `Windows.Data.Pdf` 含 `PdfDocument`、`PdfPage`、`PdfPageRenderOptions` 等；`PdfPage.RenderToStreamAsync(IRandomAccessStream)` 与 `RenderToStreamAsync(IRandomAccessStream, PdfPageRenderOptions)` 两个重载均有文档 [实测·API `winrt-api@docs`]。
- Learn 页面 `windows.data.pdf.pdfdocument`、`...pdfpage`、`...pdfpagerenderoptions` 的 Requirements 表均为：**Device family = Windows 10 (introduced in 10.0.10240.0)**，**API contract = Windows.Foundation.UniversalApiContract (introduced in v1.0)** [实测·文档]。即 `Windows.Data.Pdf` 自 **Windows 10 1507 (build 10240)** 起可用。
- ADR-0006 决策 5 发布目标为 **Windows 10 1809+ x64**（[仓库事实] `docs/adr/0006-windows-native-build-and-deferred-platform-capabilities.md:11`），1809 晚于 1507，**版本前提吻合，无冲突** [纸面]。
- 实现注意（[纸面]，未实测）：`Windows.Data.Pdf` 是 WinRT API，Win32 桌面 sidecar 需经 C++/WinRT 或 Rust `windows` crate 调用，并处理 `IStorageFile` / `IRandomAccessStream` 与 WIC（`BitmapEncoderId`）交互；`PdfPageRenderOptions` 提供 `DestinationWidth/Height`、`SourceRect`、`BackgroundColor`、`BitmapEncoderId`。本机无 Windows 环境，未做编译/运行验证 [未实测]。

---

## 5. 对 #317 §6 待验证清单的闭合情况

| #317 待验证项 | 本票结论 | 状态 |
|---|---|---|
| PP-OCR 官方模型权重独立许可/再分发 | 官方 tar 无 LICENSE；文档无许可声明；社区追问无答复；`models_*.zip` 未下载成功 | **未闭合**（Paddle 第二插件前置，不阻塞 Tesseract） |
| `paddle_inference/third_party/` DLL 许可 | 3.0.0 zip 内 MKL=ISSL(Apr 2018)、oneDNN=Apache-2.0、其余静态库许可已列；zip 无许可文本；onnxruntime=MIT/ThirdPartyNotices、paddle2onnx=Apache-2.0、OpenCV=Apache-2.0 不在 zip 内 | **已核对**（文本需打包时自补） |
| Apache-2.0 §4(d) NOTICE 存在性/随附 | 四仓库均无 NOTICE，§4(d) 不触发；§4(a)+Leptonica 文本随附方案已给 | **已闭合** |
| `vcpkg ... x64-windows-static` 是否依赖 `vcomp140.dll` / VC++ 运行库 | 默认配置不启用 OpenMP、静态 CRT → 不依赖；实际 PE 依赖待 Windows `dumpbin` 验证 | **纸面闭合，待实测复核** |
| `--tessdata-dir` / `TESSDATA_PREFIX` Windows 相对路径语义 | 源码：两者都指向 tessdata 目录本身、相对 CWD；#317 的「父目录」说法需更正 | **源码级闭合，待真机手测** |
| 官方 DLL 组合 fallback 可行性 | 目录自包含、OpenMP 关闭、不依赖注册表；需提取安装器 + 自备 traineddata + 收集更多 DLL 许可 | **纸面可行** |
| Linux `poppler-utils` 系统包前提 | Ubuntu 24.04 有包（不默认预装）、GPL-2/GPL-3、调用参数与退出码已列；不随包分发无 GPL 分发义务 | **已核对**（未安装实测调用） |
| macOS PDFKit / Quartz 最低版本（本票新增） | PDFKit 10.4、PDFDocument/PDFPage 10.4、thumbnail(of:for:) 10.13、CoreGraphics 框架 10.8、CGPDFDocument/CGContext 无 introducedAt | **已核对** |
| `Windows.Data.Pdf` 最低版本（本票新增） | 10.0.10240.0（Win10 1507），低于 ADR-0006 的 1809+ | **已核对** |

## 6. 可复核命令与一手来源清单

```sh
# Paddle 运行库归档（只下元数据/清单，不执行）
curl -sL -o paddle_inference.zip https://paddle-inference-lib.bj.bcebos.com/3.0.0/cxx_c/Windows/CPU/x86-64_avx-mkl-vs2019/paddle_inference.zip
unzip -l paddle_inference.zip | grep -iE 'license|notice|copying|\.dll$|third_party/install'
unzip -p paddle_inference.zip version.txt
unzip -p paddle_inference.zip third_party/install/mklml/include/mkl_version.h
curl -sL -o mklml.zip https://paddlepaddledeps.bj.bcebos.com/mklml_win_2019.0.5.20190502.zip
unzip -p mklml.zip '*/license.txt'; unzip -p mklml.zip '*/third-party-programs.txt'
curl -sL -o det_infer.tar https://paddle-model-ecology.bj.bcebos.com/paddlex/official_inference_model/paddle3.0.0/PP-OCRv5_mobile_det_infer.tar
tar -tvf det_infer.tar

# Paddle 仓库/issue 许可事实
gh api repos/PaddlePaddle/PaddleOCR --jq .license.spdx_id
gh api 'repos/PaddlePaddle/PaddleOCR/git/trees/main?recursive=1' --jq '.tree[].path'
gh issue view 5187 --repo PaddlePaddle/PaddleX --json state,comments
gh api repos/microsoft/onnxruntime/contents/ThirdPartyNotices.txt --jq .size
```

```sh
# Tesseract / vcpkg 源码与构建配置
gh api 'repos/tesseract-ocr/tesseract/contents/src/ccutil/ccutil.cpp?ref=5.5.5' --jq .content | base64 -d | sed -n '47,96p'
gh api 'repos/tesseract-ocr/tesseract/contents/src/ccmain/tessedit.cpp?ref=5.5.5' --jq .content | base64 -d | sed -n '82,95p'
gh api 'repos/tesseract-ocr/tesseract/contents/CMakeLists.txt?ref=5.5.5' --jq .content | base64 -d | grep -n 'OPENMP_BUILD\|OpenMP_CXX_FOUND\|WIN32_MT_BUILD'
gh api 'repos/microsoft/vcpkg/contents/triplets/x64-windows-static.cmake' --jq .content | base64 -d
gh api 'repos/microsoft/vcpkg/contents/ports/tesseract/portfile.cmake' --jq .content | base64 -d
gh api 'repos/microsoft/vcpkg/contents/ports/tesseract/vcpkg.json' --jq .content | base64 -d
gh api 'repos/UB-Mannheim/tesseract/contents/nsis/tesseract.nsi' --jq .content | base64 -d | sed -n '248,288p'
gh api 'repos/UB-Mannheim/tesseract/contents/nsis/build.sh' --jq .content | base64 -d | sed -n '185,227p'

# 许可文本与 NOTICE 检索
for r in tesseract-ocr/tesseract tesseract-ocr/tessdata_fast tesseract-ocr/tessdata_best DanBloomberg/leptonica; do
  gh api "repos/$r/git/trees/HEAD?recursive=1" --jq '.tree[].path' | grep -iE 'notice|copying|license'
done
gh api repos/DanBloomberg/leptonica/contents/leptonica-license.txt --jq .content | base64 -d
```

```sh
# 跨平台前提
apt-cache policy poppler-utils; apt-cache show poppler-utils
apt-get download poppler-utils && dpkg-deb -x poppler-utils_*.deb root
sed -n '260,270p' root/usr/share/doc/poppler-utils/copyright
zcat root/usr/share/man/man1/pdftoppm.1.gz
curl -sL https://developer.apple.com/tutorials/data/documentation/pdfkit.json | jq .metadata.platforms
curl -sL 'https://developer.apple.com/tutorials/data/documentation/pdfkit/pdfpage/thumbnail(of:for:).json' | jq .metadata.platforms
curl -sL https://developer.apple.com/tutorials/data/documentation/pdfkit/pdfdocument.json | jq .metadata.platforms
curl -sL https://developer.apple.com/tutorials/data/documentation/coregraphics.json | jq .metadata.platforms
curl -sL 'https://learn.microsoft.com/en-us/uwp/api/windows.data.pdf.pdfdocument' | grep -oE 'Windows 10 \(introduced in [0-9.]+\)'
curl -sL 'https://learn.microsoft.com/en-us/uwp/api/windows.data.pdf.pdfpage' | grep -oE 'Windows 10 \(introduced in [0-9.]+\)'
```

## 7. 本票未实测 / 未核实清单

- [ ] [未实测] Windows 原生：`vcpkg install tesseract:x64-windows-static` 后用 `dumpbin /dependents tesseract.exe` 实查是否只依赖系统 DLL、无 `vcomp140.dll` / VC++ 运行库（补 2.1，进 #323 验收）。
- [ ] [未实测] Windows 原生：`tesseract.exe --tessdata-dir <相对/绝对> ...` 与 `TESSDATA_PREFIX` 的环境变量/相对路径真机行为（补 2.2）。
- [ ] [未实测] Windows 原生：官方 DLL 组合从安装器提取后在独立目录运行（补 2.3）。
- [ ] [未实测] macOS 12+ 构建调用 PDFKit `PDFPage.thumbnail(of:for:)` 与 Quartz 渲染（部署后置阶段）。
- [ ] [未实测] Windows 10 1809+ 上以 WinRT 调用 `Windows.Data.Pdf` 的编译与运行。
- [ ] [未实测] Linux 上安装 `poppler-utils` 后实际运行 `pdftoppm` 渲染（当前本机未装）。
- [ ] [未核实] Paddle 官方对 PP-OCR 权重许可/再分发的书面确认（PaddleX #5187/#5102 未回复）；PaddleOCR-json `models_v1.4.1.zip` 内容（下载中断）。
- [ ] [未核实] Paddle 3.x 实际运行所需 DLL 组合与 onnxruntime/paddle2onnx 版本钉死（待 Paddle 第二插件执行票）。

## 8. 证据边界

- 本票没有执行 Tesseract / PaddleOCR / pdftoppm / WinRT / PDFKit，没有修改代码、`vendor/`、Cargo 依赖或前端；没有跑任何质量或性能测试（属 #322）。
- 本票不裁定引擎选择；Tesseract 是否终裁、Paddle 是否作为第二插件以及许可风险的接受，由 #318 / 用户决定。
