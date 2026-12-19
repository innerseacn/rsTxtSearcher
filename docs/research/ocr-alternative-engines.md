# 同类 OCR 引擎一手核查（票 #325，前置 #322 `escalate`）

> **状态：事实核查完成（2026-12-20）；只汇总事实与许可，不裁定引擎——裁定由决策票 #326 负责。**
>
> 本票由 #322 的 `escalate` 判决触发：Tesseract v5.5.3 的 `fast`/`best` 两档在中文截图准确率
> （0.8375 / 0.9029）、竖排阅读顺序（0.3333 / 0.0833）、表格粘连词（19 / 19）三项未达标，
> 见 `docs/benchmarks/ocr-quality-spike.md` §5/§6/§10。按用户裁定，不在 #318 内触发「改评第二引擎」，
> 而是新开研究票本票 + 决策票 #326，系统核查同类引擎后再定方向。候选项 1/2/5/8 由用户勾选。

## 证据分级与边界

- 证据标签：**[实测]** = 在一手来源（官方 benchmark 表 / license 原文 / 源码常量 / 第三方实跑记录）看到的可复算数字；**[纸面]** = 官方文字声明但无独立验证；**[未实测]** = 存在但本票没跑；**[未核实]** = 找不到一手来源，明确写「未核实」。
- **本票没有运行任何 OCR 引擎、没有做质量对拍**（那是另一张 spike 票）；下文所有 [实测] 均指「一手来源里的数字」，不是本项目实测。
- 每个数字都标注了来源性质：**官方自报**（含 in-house benchmark）与**第三方独立评测**分开写；只有一家来源时如实说明，不冒充「多方一致」。
- 对照阈值（来自 #322 纸面起点，**未在真实材料上校准**）：中文整句 ≥95%、竖排 ≥80%、表格召回 ≥90% 且粘连词=0、低对比度 ≥80%、1080p 单图 P50 ≤2000ms。
- 集成口径：#315 = 外部进程 sidecar + 声明式 manifest + 单次调用 + 纯插件自报、不引入进程内 Rust trait；#316 = 宿主只给 path、页面渲染由插件自担、派生文本为 `FileShard`、错误归入 `FailReason` 四档。

出处缩写（正文用缩写引用）：

| 缩写 | URL |
| --- | --- |
| PP6 | `https://www.paddleocr.ai/main/en/version3.x/algorithm/PP-OCRv6/PP-OCRv6.html` |
| PPS | `https://www.paddleocr.ai/latest/en/version3.x/pipeline_usage/PP-StructureV3.html` |
| POCR | `https://github.com/PaddlePaddle/PaddleOCR/blob/main/docs/version3.x/pipeline_usage/OCR.md` |
| PP-HF | `https://huggingface.co/PaddlePaddle/PP-OCRv6_small_rec`（commit aee0b09b） |
| PP-BLOG | `https://huggingface.co/blog/PaddlePaddle/pp-ocrv6` |
| PP-LIC | `https://github.com/PaddlePaddle/PaddleOCR/blob/main/LICENSE` |
| PP-WIN | `https://www.paddlepaddle.org.cn/documentation/docs/zh/3.0-beta/install/pip/windows-pip.html` |
| RA-TRT | `https://rapidai.github.io/RapidOCRDocs/main/blog/2026/07/05/support-pp-ocrv6-tensorrt-engine` |
| RA-#706 | `https://github.com/RapidAI/RapidOCR/issues/706` |
| RA-LITE | `https://github.com/RapidAI/RapidOCRLite/blob/main/README.md` |
| RA-LAYOUT | `https://github.com/RapidAI/RapidLayout` |
| RA-TABLE | `https://github.com/RapidAI/RapidTable` |
| RA-INST | `https://rapidai.github.io/RapidOCRDocs/main/install_usage/rapidocr/install/` |
| RA-QS | `https://rapidai.github.io/RapidOCRDocs/main/quickstart/` |
| RA-USE | `https://rapidai.github.io/RapidOCRDocs/main/install_usage/rapidocr/usage/` |
| RA-YAML | `https://raw.githubusercontent.com/RapidAI/RapidOCR/main/python/rapidocr/default_models.yaml` |
| RA-LIC | `https://raw.githubusercontent.com/RapidAI/RapidOCR/main/LICENSE` |
| RA-MLIC | `https://raw.githubusercontent.com/RapidAI/RapidOCR/main/python/MODEL_LICENSES.md` |
| RA-API | `https://raw.githubusercontent.com/RapidAI/RapidOCRAPI/main/README.md` |
| OL-QL | `https://github.com/Likang1988/QuickLook.Plugin.ImageViewer-with-LiveText`（「识别质量」表 / README） |
| OL-INET | `https://inetto.org/en/news/rozpiznavannia-skaniv-ukrainskoiu/` |
| OL-B1TG | `https://b1tg.github.io/post/win11-oneocr/` |
| OL-DW | `https://deepwiki.com/b1tg/win11-oneocr/3.2-oneocr.dll-integration` |
| OL-CLI | `https://github.com/deltqz/oneocr-cli` |
| OL-JIETU | `https://github.com/RoryLi98/jietuba/blob/main/cpp/THIRD-PARTY-NOTICES.md` |
| OL-STORE | `https://www.microsoft.com/en-SB/store/standard-application-license-terms` |
| OL-REDIST | `https://learn.microsoft.com/zh-cn/legal/windows-sdk/redist` |
| OL-MEDIAOCR | `https://learn.microsoft.com/en-us/uwp/api/windows.media.ocr?view=winrt-22000` |
| OL-NPU | `https://learn.microsoft.com/en-us/windows/ai/apis/text-recognition` |
| IN-R | `https://github.com/datalab-to/indra`（README，含 Limitations / Languages / Vertical text） |
| IN-LIC | `https://raw.githubusercontent.com/datalab-to/indra/main/MODEL_LICENSE` |
| IN-HF | `https://huggingface.co/datalab-to/indra-ocr` |
| IN-B | `https://github.com/datalab-to/indra/blob/main/docs/benchmarks.md` |
| IN-BLOG | `https://datalab.to/blog/indra-ocr-1-1` |
| IN-C | `https://aitoolradar.tw/articles/github-tools/indra-ocr-cpu-ocr-model-guide`（繁中社区实测） |

## 1. 四候选速览（只列事实）

| | PaddleOCR 3.x | RapidOCR 3.x | Windows OneOCR | Indra OCR |
| --- | --- | --- | --- | --- |
| 代码 / 模型许可 | Apache-2.0 / **apache-2.0（3.x 已闭合）** | Apache-2.0 / Apache-2.0（**字典/字体未覆盖**） | 闭源 / 闭源（**无再分发授权**） | Apache-2.0 / **修改版 OpenRAIL-M（默认权重）** |
| 闭源桌面再分发 | 可（附 LICENSE/NOTICE） | 模型可，字典/字体需另处理 | **不可私有打包** | 默认权重受商用门槛+竞争禁止+条款传导+输出 Share-a-Like 约束 |
| Win x64 CPU 离线 | 需打包 Python+PaddlePaddle(MKL)；默认联网下载模型 | 模型随 whl、装后零联网；需自包 ONNX Runtime | 三件套从本机截图工具复制；未公开 ABI | 官方未测 Windows；社区 Win11+Py3.13 跑通；无 exe |
| 中文整句（公开数字） | Printed CN 94.1%（medium，官方自报）[实测] | ExactMatch 0.86（medium，官方自报）[实测] | 12/12 行（第三方实跑，非公开 benchmark）[实测] | OPB 中文 64.0；简中 SED 0.237（官方自报）[实测] |
| 竖排 | 仅声明支持、无数字 [未核实] | **issue #706 复现略倾斜竖排崩溃**、无阅读顺序恢复 [实测] | 返回视觉行非阅读顺序、双栏交错 [纸面]；≥80% [未核实] | 官方承认"vertical scans read less well"；社区直排整页读坏 [实测·社区] |
| 表格 | cell mAP 82.7 / structure mAP 69.65；召回/粘连词 [未核实] | rapid_table 两段式、示例 HTML 有粘连；召回/粘连词 [未核实] | 有 TSV 工具但无公开召回数字 [未核实] | OPB tables 75.9；官方承认复杂表串行串列 [实测+纸面] |
| 1080p P50 | [未核实] | [未核实]（上游 Xeon 0.61s/图非 Windows） | 0.17–0.38s（第三方）[实测] | 4vCPU 212ms/页（非 1080p 专项）[实测] |
| sidecar 契合 | CLI 契合，但非单文件二进制 | 官方 HTTP 封装**不支持 3.x**，需自包 | `ocr.exe` 包装契合；直调 DLL 触进程内边界 | Python CLI 可包；无官方 HTTP server |
| 页面渲染适配层 | 自带 Python PDF 渲染，非 WinRT/PDFKit/poppler [未核实] | 未见 [未核实] | 无（仅 Win11 x64） | 无原生层，pypdfium2 在插件内完成 |
| 错误码/限额守卫 | 无本地四档映射、无墙钟/内存守卫 [未核实] | 无错误码体系、无守卫 [未核实] | 行数/分辨率/置信度可自报，四档映射 [未核实] | `--max-pages`/`--cores`/`--dpi`；无墙钟/内存 [未核实] |

> 注意：上表的「公开数字」几乎全是**官方自报**（in-house benchmark），没有第三方同口径独立评测；
> OneOCR 与 Indra 的个别数字来自第三方实跑但样本极小。任何一项都不能当作已通过 #322 的纸面阈值。

---

## 2. PaddleOCR 3.x（PP-OCRv6 + PP-StructureV3）

### 2.1 识别质量
- 中文：官方 HF 模型卡细分表，PP-OCRv6_medium Printed CN **94.1** / small 93.3、W-Avg 83.2 / 81.3、Handwritten CN 62.1 / 57.6 **[实测·官方自报]**（PP-HF）。对照 ≥95%：最高 94.1% 仍不达标，且**无「整句连续准确率」口径**。
- 竖排：PP-OCRv5 描述称支持 "vertical text"、PP-StructureV3 称 "multi-column reading order recovery"，均无数字 **[未核实]**（PPS）。对照 ≥80%：无数据可判。
- 表格：cell detection mAP 82.7（RT-DETR-L_wired）、table structure mAP 69.65（SLANeXt_wired）、table cls 94.2 **[实测·官方 mAP]**（PPS）；**无 cell recall、无相邻列粘连词数字 [未核实]**。对照「召回≥90% 且粘连词=0」：口径不匹配。
- 低对比度：无公开数字 **[未核实]**。
- CPU 速度：官方称 tiny 比 PP-OCRv5_mobile 在 Intel Xeon 快 3.9×、端到端 5.2× **[纸面]**（PP-BLOG）；无可复算 1080p P50 表，对照 ≤2000ms 无法判定。

### 2.2 离线与打包
- 模型下载：`*_model_dir` 不设置则下载官方模型到 `~/.paddlex/official_models`，可设 `PADDLE_PDX_MODEL_SOURCE=BOS` 改源 **[实测]**（POCR）→ **默认联网，离线需预下载并显式指定本地路径**。
- 运行库：默认 paddle_static 引擎须先装 PaddlePaddle 3.x；Windows pip 文档「默认安装包需要计算机支持 MKL」**[实测]**（PP-WIN）。**无 Windows x64 单文件离线二进制**，需打包 Python + PaddlePaddle + 模型。
- 体积：模型 tiny 438k~1.5M / small 5.2~7.7M / medium 19~34.5M 参数；PP-StructureV3 默认组合含 126MB layout、470MB RT-DETR-H **[实测]**（PPS）。PaddlePaddle wheel 体积 **[未核实]**。

### 2.3 许可与再分发
- 代码 Apache-2.0，LICENSE 原文 "Copyright (c) 2016 PaddlePaddle Authors. All Rights Reserved."，可闭源商用再分发 **[实测]**（PP-LIC）。
- 权重：PP-OCRv6 各模型卡 frontmatter `license: apache-2.0` 并链 `./LICENSE` **[实测]**（PP-HF commit aee0b09b）。
- 随包义务：Apache-2.0 §4——附 LICENSE 副本、保留版权/专利/商标声明、改文件标注、有 NOTICE 则附带 **[实测]**（PP-LIC §4）。
- **对 #321 的修正**：#321 记「官方 PP-OCR 模型权重未找到独立许可声明 → 权重再分发仍未闭合」。**该结论在 PP-OCRv6 的 3.x 模型卡上已不成立**——frontmatter 明确 `license: apache-2.0` **[实测]**（PP-HF）。其余权重（PP-StructureV3 全套）未逐条核实 **[未核实]**。
- 运行库逐条许可（MKL/oneDNN/OpenCV/onnxruntime）本票未一手复核，沿用 #321 结论（MKL=ISSL 可随附、oneDNN/OpenCV/paddle2onnx=Apache-2.0、onnxruntime=MIT、paddle_inference.zip 缺许可须自补）**[未核实·本票]**。

### 2.4 集成形态
- CLI `paddleocr ocr/pp_structurev3 -i <path>`，声明式参数、单次调用、输出 JSON/Markdown，符合 #315 外部进程 sidecar + 声明式 manifest + 纯自报 **[实测]**（POCR）；但为 Python CLI，非单文件二进制。
- `predict()` 接受本地图片/PDF 路径、输出 rec_texts/Markdown，PDF 渲染内部完成，符合 #316「宿主只给 path」；onnxruntime 后端部分模型需显式禁用 **[实测]**（POCR）。
- 跨平台 OS 层（WinRT/PDFKit/poppler 系统包）：PaddleOCR 用自带 Python PDF 渲染，非这三者；现成适配层 **[未核实]**。

### 2.5 失败与限额
- 错误码四档 FailReason：本地 CLI/Python 无明确分类，仅服务 `errorCode`=HTTP 码 / `errorMsg` **[实测·服务]** / **[未核实·本地四档映射]**（POCR）。
- 墙钟/内存/字符守卫：本地文档无强制守卫，仅警告「卡死/内存耗尽/极慢」并建议换小模型；无字符数限制 **[未核实]**（POCR、PPS）。
- 现成限额：服务默认 PDF/TIFF>10 页只处理前 10 页（`max_num_input_imgs:null` 解除）；有 `text_rec_score_thresh`/`box_thresh` 等置信度阈值（**非**墙钟/内存守卫）**[实测]**（POCR）。

---

## 3. RapidOCR 3.x（PP-OCR 模型的 ONNX Runtime 移植，含 rapid_table + rapid_layout）

### 3.1 识别质量
- 中文：上游 PaddleOCR 官方 15 类场景加权平均 v6 medium 83.2 / small 81.3 / tiny 73.5、Printed CN 91.5 / 90.5 / 86.7 **[实测·上游自报]**（PP6）。RapidOCR 官方转换对照（自述「仅作转换前后精度差异比较」）：ExactMatch small 0.8419 / medium 0.8613 / tiny 0.6968、CharMatch 0.9515 / 0.9491 / 0.8897 **[实测·官方自报，非本项目场景]**（RA-TRT）。**整句连续口径（近似 ExactMatch）最高 0.86 < 0.95**；无本项目截图场景数字 **[未核实]**。
- 竖排：issue #706（rapidocr 3.9.0）一手复现——略倾斜竖排框因 `order_points_clockwise` 按 x 排序假设错误，40 字预期识别成「国花租」**[实测]**（RA-#706，修复状态 **[未核实]**）。cls 模型仅做 0°/180° 分类，无 90°/270° 与阅读顺序恢复 **[实测]**（RA-LITE）。rapid_layout 只定位版面元素「类别与位置」，自述「暂无单一模型覆盖所有场景」，未承诺恢复竖排阅读顺序 **[纸面]**（RA-LAYOUT）。
- 表格：rapid_table 输出 HTML `<table><tr><td>`，需先跑 OCR 再传 `ocr_results`（两段式）；onnx 模型 6.8–7.4M、单图 0.15s，unitable 500M/torch/CPU 6s **[实测]**（RA-TABLE）。其示例 HTML 出现相邻列粘连/损坏（如 `86d>`、`<td.0`）**[实测]**（RA-TABLE）。无单元格召回/粘连词一手 benchmark **[未核实]**。
- 低对比度：上游检测基准有 Blur 类 Hmean 99.6/99.7/99.8，但非低对比度专项、非 RapidOCR 实测 **[实测·上游]**（PP6）；低对比度 ≥80% **[未核实]**。
- 速度：上游 Intel Xeon 8350C + ONNX Runtime 端到端 medium 3.31s / small 0.61s / tiny 0.22s per image（200 张）**[实测·上游，非 Windows]**（PP6）；Windows x64 1080p P50 ≤2000ms **[未核实]**。

### 3.2 离线与打包
- 官方：whl 约 27.2M，含 det/cls/rec 三模型，「small 版模型较小，相关模型都已打到 whl 包，可直接 pip 安装」**[实测]**（RA-INST）。
- `rapidocr check` 日志显示模型在 `site-packages/rapidocr/models/` 且 "File exists and is valid" → 默认路径完全离线 **[实测]**（RA-INST）。
- onnxruntime 自 2.0.6 起非依赖，须单独 `pip install rapidocr onnxruntime`；3.10.0 起 opencv 改 headless。其余依赖 pyclipper/numpy/Shapely/PyYAML/Pillow/tqdm/omegaconf/requests/colorlog **[实测]**（RA-INST）。
- 非默认模型与字体仍联网：`default_models.yaml` 中 PP-OCRv6 模型/字体为 ModelScope 远程 URL；`vis()` 首次运行下载字体，离线需省略或配 `font_path` **[实测]**（RA-YAML、RA-QS）。
- 第三方独立评测：模型随 wheel（31MB）、无首次下载、CPU ONNX Runtime **[纸面]**（`https://github.com/NatLee/street-scene-ocr/blob/main/docs/engines.md`）。
- Windows VC++ 运行库 / OpenMP / MKL 前置：文档未提及 **[未核实]**。

### 3.3 许可与再分发
- 代码 Apache-2.0，LICENSE 原文 "Copyright (c) 2021 RapidOCR Authors" **[实测]**（RA-LIC）。
- MODEL_LICENSES.md：「All models registered in `rapidocr/default_models.yaml` are licensed under the Apache License, Version 2.0, without exception」；上游权重版权归 Baidu/PaddleOCR，声称 Paddle 官方模型卡将 PP-OCRv6 权重/ONNX 标为 Apache-2.0；逐条 SHA-256 表（v6 det_small `090f04ab…`、rec_small `6f327246…`、cls `e47acedf…`）**[实测·文件原文]**（RA-MLIC）。
- **对 #321 缺口**：RapidOCR 提供逐条来源+哈希+上游许可声明，**表面上闭合**「权重无独立许可声明」；再分发须附 Apache-2.0 全文、保留上游署名、注明转换 **[实测·文件原文]**（RA-MLIC）。
- **两处未闭合**：① `dict_url` 识别字典与 `fonts` 字体被明确排除——"not model artifacts and are not covered by the Apache-2.0 declaration... remain subject to their own applicable terms"，而**字典是识别必需**；② 推理运行时等第三方资产不在声明内 **[实测]**（RA-MLIC）。
- "Upstream references" 的 Paddle 官方/LICENSE/模型卡链接在抓取结果中为空，需人工打开原文确认可达 **[未核实]**（RA-MLIC）。

### 3.4 集成形态
- 核心单次调用 `engine(path) → txts/scores/boxes/elapse`；CLI `rapidocr -img` **[实测]**（RA-QS）。
- 官方 sidecar：rapidocr_api（FastAPI+uvicorn，POST /ocr）、rapidocr_web（Flask，POST /ocr，9003）；但 rapidocr_api README 明确 v0.2.x 仅支持 `rapidocr>1.0.0,<3.0.0`，**不支持 3.x** **[实测]**（RA-API）。
- 表格/版面需额外两路（rapid_table、rapid_layout），派生文本编排需宿主自做 **[实测]**（RA-TABLE、RA-LAYOUT）。
- Windows WinRT / macOS PDFKit / Linux poppler 页面渲染适配层：文档未见，RapidOCR 只吃图像 **[未核实]**。
- 非 Python 原生调用（C++/Java/C#）已迁独立仓库，另有 RapidOCRLite 提供 C/C++/Java API，非 3.x 主线 **[纸面]**（RA-LITE）。

### 3.5 失败与限额
- 可自报 `elapse`（整体）、`elapse_list`（各阶段秒）、`scores`（每行置信度）**[实测]**（RA-USE）。
- 墙钟超时/内存上限/字符数上限/错误码体系：文档未列出，未发现内置守卫；归入 FailReason 四档需宿主实现 **[未核实]**。

---

## 4. Windows OneOCR（oneocr.dll + onemodel，系统内置）

> 说明：本候选的「识别质量」数字均来自第三方实作者一手可复算记录，**不是本项目实测**；引擎来自 Windows 系统组件，无公开 API/文档。

### 4.1 识别质量
- 中文整句：同机同图 12 行真值样张，1920×1080 中文 12/12、五项合计 57/60、单图 0.17–0.38s **[实测·第三方插件 README]**（OL-QL）。另有第三方称中英截图「通常 95% 以上」但手写/艺术字下降，且走截图工具 GUI 而非直调 DLL **[纸面]**（OL-INET）。
- 竖排：返回视觉行、非阅读顺序，双栏会交错，需自做 X-Y 切分重连 **[纸面]**（Java 绑定 README）；**竖排 ≥80% 无任何公开 benchmark → [未核实]**。
- 表格：有 `ocr-table`/`table-fmt` TSV 端到端工具但**无公开召回数字 → [未核实]**；粘连词=0 同 **[未核实]**（OL-QL）。
- 低对比度：9px 小字 9/12（弱于 PaddleOCR 11/12）**[实测·第三方]**（OL-QL）；低对比靠对比度拉伸/二值化/反色多路补救，**低对比 ≥80% 无可查数字 → [未核实]**。1080p P50 ≤2000ms：0.17–0.38s 达阈 **[实测·第三方]**（OL-QL）。

### 4.2 离线与打包
- 三件套 `oneocr.dll` + `oneocr.onemodel` + `onnxruntime.dll`，从本机 Snipping Tool 目录复制到 exe 同目录，离线不联网 **[实测]**（OL-B1TG）；缓存约 110MB、模型约 128MB 内存 / 0.6s 初始化 **[实测]**（OL-INET、OL-QL）。
- 调用路径 = 未公开 ABI：`LoadLibrary("oneocr.dll")` + `GetProcAddress` 直调，**不是** Windows.Media.Ocr、不是 Windows.Data.Pdf **[实测]**（OL-DW）。直调只需普通 Win11 x64 CPU，**无 NPU/GPU 要求**（与项目「CPU 离线」匹配）——与官方 TextRecognizer 的 NPU 限定是两回事。
- 最低系统：Win11（Snipping Tool 随 Win11；Win10/LTSC 通常无），仅 x64 **[实测]**（`https://crates.io/crates/oneocr-rs` 注明 "Windows 11 (not tested on Windows 10)"）。VC++ 运行库由工具链另供 **[纸面]**（OL-JIETU）。

### 4.3 许可与再分发（本候选最关键）
- **无公开 API/文档/单独再分发许可，一切来自逆向**："There are no distribution terms either... We found no permission to distribute oneocr.dll and the model separately from Windows" **[纸面]**（OL-INET）。
- 封装项目一律不随包附带、让用户自取：`oneocr-cli` 原文 "I can't include the required files in the release because of potential licensing issues, since it's privative software" **[实测]**（OL-CLI）；jietuba "engine files belong to Microsoft; copied from the user's own Snipping Tool installation at run time and are not redistributed" **[实测]**（OL-JIETU）。
- Snipping Tool 受 Microsoft Store 标准应用条款约束："You may not ... d. Publish or otherwise make the application available for others to copy"，且禁止 reverse engineer **[实测]**（OL-STORE §SCOPE OF LICENSE）。Windows SDK `REDIST.TXT` 清单未列任何 oneocr 文件 **[实测]**（OL-REDIST）。
- **结论：不可私有打包再分发**（依据上述条款 + 无分发授权）。「用户本机已装→本机复制使用」仍是灰色。合法官方路径需区分：① `Windows.Media.Ocr`——按 Windows/SDK 许可使用，但 "only supported for desktop apps with package identity"（须 MSIX）**[实测]**（OL-MEDIAOCR Remarks）；② `Microsoft.Windows.AI.Imaging.TextRecognizer`——"run exclusively on devices with a neural processing unit (NPU)" **[实测]**（OL-NPU）。

### 4.4 集成形态
- 可走 sidecar：hawkhai 提供 `ocr.exe` + `oneocr_wrapper.dll`，`ocrImage(image_path)` 接受本地 path、输出 JSON/纯文本 **[实测]**（`https://deepshplugins.com/en/plugins/win11-oneocr`）。满足 #315 外部进程 sidecar + manifest + 单次调用与 #316「宿主只给 path、派生文本自担」；DLL 直调则属进程内，若严格禁进程内 trait 须走外部进程 **[实测]**。
- 跨平台无现成适配层：oneocr 仅 Win11 x64；b1tg 明言 Linux 移植失败（onnxruntime 大量预处理、模型多次解密加载）**[实测]**（OL-B1TG）。ADR-0006 下 Windows 可用、macOS 保留分支不可复用、Linux 不发布 **[事实]**。
- 未公开 ABI，截图工具升级可能破坏兼容（QuickLook 列为已知限制）**[纸面]**（OL-QL）。

### 4.5 失败与限额
- 可自报限额/错误：行数 1–1000（`OcrProcessOptionsSetMaxRecognitionLineCount`）、resize 分辨率、最小填充 56px、长边上限 2600；非 0 返回 → `OneOcrError::OcrApiError`；`LoadLibrary` 失败可取 `GetLastError` **[实测]**（OL-DW、`https://huggingface.co/spaces/sayed555/manga1/blob/main/modules/ocr/ocr_oneocr.py`、oneocr-rs）。具备归入 FailReason 四档的素材，但四档具体映射是项目内部定义，**未核实是否已有现成映射 → [未核实]**。
- 置信度每词 0–1、行按词均值、阈值 0.45；官方示例按 <0.33/<0.67 分档 **[实测]**（OL-QL、OL-NPU 文档）。
- 墙钟/内存/字符数引擎级守卫：oneocr-rs 无 timeout 参数、oneocr.dll 无内置守卫证据 → **[未核实]**，须宿主自行加。

---

## 5. Indra OCR（datalab-to/indra，CPU-first ONNX pipeline）

### 5.1 识别质量
- 中文：OPB 中文 64.0（136 测试），低于 PaddleOCR 65.4/68.4；OmniDocBench v1.5 简体 SED 0.237 vs 英文 0.114、表格 TEDS 0.47 **[实测·官方]**（IN-B、IN-R）。繁中社区自排干净横排页 317 字中 313 字（98.74%）但全角句号常被吃、逗号偶变日文中点 **[实测·社区]**（IN-C）。
- 竖排：官方称 "vertical scans read less well than horizontal"、跨栏报纸文章顺序会错；繁中社区实测合成直排页 `vertical=False`、整页碎行读坏（仅 1 样本，自陈字距可能失真）**[纸面]**（IN-R limitations）/ **[实测·社区]**（IN-C）。
- 表格：OPB tables 75.9（1.2.0）；官方承认合并/跨行/换行/无框线表 "cells in the wrong rows or columns" **[实测·官方 + 纸面]**（IN-R、IN-B）。
- 手写 25.2%（1.0 为 8.3%）、degraded scan 29.5%、olmOCR old_scans 20.0 **[实测·官方]**（IN-BLOG、IN-R、IN-B）。
- 时延：4 vCPU x86 中位 212ms/页（auto）、357ms（math），远低于 2000ms；**1080p 专项未测** **[实测·官方]**（IN-B）。
- 评测独立性：OmniParseBench 由 datalab-to（与 Indra 同厂）自建自跑，未找到第三方同口径评测 **[未核实]**（`https://github.com/datalab-to/omni_parse_bench`）。

### 5.2 离线与打包
- 官方 tested 仅 Linux x86_64/aarch64 + macOS Apple silicon，**Windows 未列** **[纸面]**（IN-R）。
- Windows 11 + Python 3.13.15 + pip 1.1.2 直装成功、HF 下载免登录 72.7MB；官方 1.2.0 默认约 114MB **[实测·社区]**（IN-C）/ **[纸面]**（IN-R）。
- 依赖 ONNX Runtime、OpenCV、pypdfium2、huggingface-hub、numpy；**无 PyTorch/GPU**。wheel 为 py3-none-any 纯 Python；GitHub Releases 7 个版本全部 `assets=[]`，**无 exe/安装包** **[实测]**（IN-R、`https://api.github.com/repos/datalab-to/indra/releases`）。
- 离线：`--model-dir` / `INDRA_OCR_MODEL_DIR` / `HF_HUB_OFFLINE=1` **[纸面]**（IN-R）。VC++ 运行库前置 **[未核实]**。

### 5.3 许可与再分发（本候选最关键）
- 代码 Apache-2.0，默认权重 **Modified AI Pubs OpenRAIL-M**；**GitHub 徽章只显示 Apache** **[实测]**（IN-LIC、IN-R）。
- Attachment A 2(a)/(b)：上年营收 >$5,000,000 或融资 >$5,000,000（个人/研究除外）；2(c) 提供与 Datalab 竞争的产品/服务即禁（无例外）**[实测]**（IN-LIC）。
- §4(a) 使用限制必须写入你的法律协议并告知下游；§4(b/d) 附许可证、保留声明；§7 署名；§9 保留远程限制权 **[实测]**（IN-LIC）。
- §8 Share-a-Like **明文覆盖 Output**（"and to the Output and any derivatives…"）；§6 又称不主张 Output 权利，二者有张力 **[实测]**（IN-LIC）。
- 口径冲突：社区文写 $20M，**以 LICENSE 原文 $5M 为准** **[实测]**（IN-C vs IN-LIC）。
- `tiny` 权重 Apache-2.0、975KB、**仅拉丁印刷体无中文** **[实测]**（IN-R、IN-HF）。
- 影响：闭源桌面产品再分发默认权重受商用门槛 + 竞争禁止 + 条款传导 + 输出 Share-a-Like 四重约束，需商业许可 **[事实，不裁定]**。

### 5.4 集成形态
- 仅 Python 库 + CLI + 本地 viewer（localhost:8765），**无官方 HTTP server** **[实测]**（IN-R）。
- #315：CLI 输入 path → md/text/json（含框/置信度），可包一层做 manifest 单次调用；须自带 Python 运行时与模型缓存 **[未核实·工程]**。
- #316：输入 path 满足；PDF 渲染由 pypdfium2 在插件内完成、输出派生文本；无 WinRT/PDFKit/poppler 原生适配层 **[纸面]**（IN-R）。
- 非 Python 路径均第三方：rusto-rs（纯 Rust+MNN，称 99.3% parity）、fusor-rs/indra-ocr-wasm（Rust→WASM，v0.1 实验，155MB bundle）、rsclip-indra-ocr（Rust+ort，仅图片无 PDF/表/数学）、`@ryancasas/indra-ocr-wasm`（WASM/WebGPU npm）。质量 **[未实测]**，权重许可仍随上游 **[实测·存在]**。

### 5.5 失败与限额
- 逐页 `source=error` + `note`；Python `InputError`；CLI 跳过坏文件、任一失败退出码 1 **[实测]**（IN-R）。
- 守卫：`--max-pages`、`--cores`、`--dpi`(200)、>100MP 降 dpi；官方未找到墙钟/内存/字符数上限 **[未核实]**（IN-R）。
- 第三方 WASM 端口有 `inferenceTimeoutMs`(120s)、`responseBytes`(64MiB)、`maxPages` **[实测·第三方]**（`npm.im/package/@ryancasas/indra-ocr-wasm`）。

---

## 6. 与前置结论的关系

| 前置 | 本票核查后的变化 |
| --- | --- |
| #315 sidecar + manifest + 单次调用 + 纯自报、不引入进程内 trait | 四候选的 CLI/HTTP 形态都能包成外部进程 sidecar；OneOCR 直调 DLL 触进程内边界、须走 `ocr.exe` 包装；PaddleOCR/RapidOCR/Indra 均为 Python 栈，需自包运行时。 |
| #316 宿主只给 path、派生文本自担、FailReason 四档 | 四候选都能「path 进、文本出」；页面渲染：PaddleOCR 用自带 Python 渲染、Indra 用 pypdfium2（均在插件内），RapidOCR/OneOCR 只吃图像需宿主渲染；**FailReason 四档映射四候选均未现成**。 |
| #321 Paddle 权重「未闭合」 | **PP-OCRv6 3.x 已闭合**（官方 HF `license: apache-2.0`）；RapidOCR MODEL_LICENSES.md 逐条声明但字典/字体未覆盖；PaddleOCR 其余权重、运行库逐条许可仍未核实。 |
| #322 Tesseract 三项未达标 → escalate | #322 的阈值均无第三方同口径数字；本票四候选的公开数字几乎全是官方自报，且中文整句最高 94.1%/ExactMatch 0.86 仍未过 95%，竖排/表格粘连普遍无数字或有缺陷证据 → **纸面无法判定任何候选达标，必须实测对拍**（另开 spike 票）。 |

## 7. 关键风险与未核实项（汇总）

1. **许可**：OneOCR 不可私有打包再分发（无授权 + Store 条款 + REDIST 不含）；Indra 默认权重 OpenRAIL-M 四重约束、需商业许可（$5M 为准，tiny 仅拉丁）；RapidOCR 字典/字体不在 Apache 声明内；PaddleOCR 权重 3.x 已闭合但运行库逐条许可沿用 #321 未复核。
2. **质量**：四候选的竖排阅读顺序、表格召回/粘连词、低对比度三项几乎全无一手同口径数字；PaddleOCR/Indra 官方自报中文未过 95%，RapidOCR 竖排有 issue #706 一手崩溃复现，Indra 竖排/复杂表/手写/退化扫描官方与社区均承认弱。
3. **Windows 工程**：PaddleOCR 需打包 Python+PaddlePaddle(MKL)、默认联网下载模型；RapidOCR 官方 HTTP 封装不支持 3.x；Indra 官方不测 Windows、无 exe；OneOCR 未公开 ABI 且仅 Win11 x64。
4. **评测独立性**：所有 benchmark 均为官方自报或同厂自建（OmniParseBench 属 datalab-to），无第三方同口径独立评测。
5. **失败与限额**：四候选均无 FailReason 四档现成映射、无墙钟/内存/字符数守卫证据；须宿主自行实现。
6. **页面渲染适配层**：四候选均无现成 WinRT/PDFKit/poppler 适配层；RapidOCR/OneOCR 只吃图像，需宿主先渲染。

## 8. 适配判断（只列事实，不裁定）

- **形态**：四候选的 CLI/HTTP 都能包成 #315/#316 的外部进程 sidecar + path 进出；共同缺口是 Python 运行时打包、FailReason 四档映射、墙钟/内存守卫、页面渲染适配层。
- **许可**：按「可闭源随桌面产品再分发」看，PaddleOCR（Apache-2.0 权重已闭合）与 RapidOCR（模型 Apache-2.0，字典/字体需另处理）相对干净；Indra 默认权重与 OneOCR 均有实质再分发障碍。
- **离线**：RapidOCR 默认模型随 whl、装后零联网，最贴近 CPU 离线；PaddleOCR 需预置模型与 Python 栈；Indra 需预置模型缓存；OneOCR 需从用户本机截图工具复制。
- **质量**：纸面证据不足以判定任何候选通过 #322 三项失败维度；**任何方向裁定前都需另开 spike 票做同口径实测对拍**。
- **裁定权**：本文件不给引擎推荐；方向由决策票 #326 裁定，执行票 #323 保持阻塞至新决策落地。
