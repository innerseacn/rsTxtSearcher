# OCR 引擎真实对比测试（票 #327，#326 裁定后）

> **状态：4 引擎已实测；OneOCR 记「未出」（Linux 无路径）。合成与真实两套分开报，不混算。**
>
> 本票由 #326 grilling 裁定触发：先补对比测试再定引擎方向，Tesseract 维持不动、
> #323 保持阻塞。本文件只取事实，不裁定引擎；方向由 #326 在新数字回来后重裁。

## 0. 环境与口径（必读）

- **运行环境**：WSL2 / Ubuntu 24.04 / x86_64 / CPU（无 GPU）。
- **引擎版本**：Tesseract 5.3.4（apt 包解包到用户目录）、RapidOCR 3.10.1、
  Indra OCR 1.3.1、PaddleOCR 3.8.0 + PaddlePaddle 3.2.0（CPU）。
- **OneOCR：未出**。oneocr.dll 是 Windows 11 系统组件，无 Linux 路径；按票面规格
  记为未出/运行错误，不算质量失败、不硬凑。
- **打分口径**：与 #322 完全一致——`norm` 只去空白、Levenshtein 字符准确率、
  行召回（每行最佳相似度≥0.8 计命中）、表格召回（bbox 中心落单元格）、粘连词
  （词 x-range 跨内部竖网格线±3px）、竖排阅读顺序（列右→左字符序）。
  `scripts/ocr-compare/golden_test.py` 用 #322 的 spike-results.json + 原始 TSV
  验证打分库逐项一致（26 样本，tol=1e-9）——这是同口径的硬证据。
- **与 #322 数字不可直接对比**：#322 用 Windows 原生 Tesseract 5.5.3，本次用
  WSL 的 5.3.4，引擎版本与平台不同，Tesseract 基线绝对数字有出入。但**五家在
  同一 WSL 环境下横向可比**，这才是本票的目的。
- **硬闸**（五项全部保留，不放宽）：中文截图 ≥95% / 竖排 ≥80% / 表格召回 ≥90%
  且粘连词 0 / 低对比 ≥80% / 1080p P50 ≤2000ms。

## 1. 合成样本（13 张，硬闸口径）

样本沿用 #322 的 13 张 PNG + manifest（中文截图 3 / 竖排 3 / 表格 3 / 低对比 3 / A4 扫描 1）。

| 引擎 | 中文截图 acc | 竖排顺序 | 表格召回 | 粘连词 | 低对比行召回 | 1080p P50(ms) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| tesseract | 87.62% | 16.67% | 96.11% | 0 | 100.00% | 479.0 |
| rapidocr | 99.01% | 25.00% | 98.33% | 0 | 22.22% | 1046.7 |
| indra | 96.30% | 0.00% | 0.00% | 0 | 0.00% | 108.2 |
| paddleocr | 99.65% | 25.00% | 100.00% | 0 | 100.00% | 2470.5 |

**判定**（对照硬闸，✓=达标 / ✗=未达标 / —=无数据）：

| 引擎 | 中文≥95% | 竖排≥80% | 表格召回≥90% | 粘连词=0 | 低对比≥80% | P50≤2000ms |
| --- | :---: | :---: | :---: | :---: | :---: | :---: |
| tesseract | ✗ | ✗ | ✓ | ✓ | ✓ | ✓ |
| rapidocr | ✓ | ✗ | ✓ | ✓ | ✗ | ✓ |
| indra | ✓ | ✗ | ✗ | ✓ | ✗ | ✓ |
| paddleocr | ✓ | ✗ | ✓ | ✓ | ✓ | ✗ |

## 2. 真实样本（11 张 CJK OCR Benchmark 公版扫描，非硬闸）

样本：CJK OCR Benchmark 的 11 页真实公版扫描（繁体中文为主，含横排/竖排/表格/日文），
许可 CC0。GT 为 Wikisource 校对转写，按视觉行排列。
按 #326 裁定，真实样本**只报字符准确率 + 行召回**，竖排/表格结构指标仍以合成硬闸为准。
注意：这些多为竖排繁体古籍，现代简体引擎（Tesseract chi_sim / PP-OCRv6）识别天然吃亏，
且引擎输出顺序与 GT 竖排列序可能不同——低分既含识别误差也含阅读顺序差异，需分开看。

| 引擎 | 平均字符准确率 | 平均行召回 | 有效样本 | 说明 |
| --- | ---: | ---: | ---: | --- |
| tesseract | 4.88% | 1.30% | 11 | — |
| rapidocr | 18.45% | 55.47% | 11 | — |
| indra | 17.05% | 5.45% | 11 | — |
| paddleocr | 18.57% | 58.50% | 11 | — |

## 3. 逐图明细

### 3.1 合成样本

| 引擎 | 样本 | 类别 | 字符准确率 | 行召回 | 竖排顺序 | 表格召回 | 粘连词 | 延迟(ms) | 状态 |
| --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| tesseract | zh_screenshot_01 | zh_screenshot | 89.36% | 100.00% | — | — | — | 606.1 | ok |
| tesseract | zh_screenshot_02 | zh_screenshot | 95.29% | 100.00% | — | — | — | 555.9 | ok |
| tesseract | zh_screenshot_03 | zh_screenshot | 78.22% | 40.00% | — | — | — | 521.9 | ok |
| tesseract | vertical_01 | vertical | 65.00% | 75.00% | 50.00% | — | — | 429.3 | ok |
| tesseract | vertical_02 | vertical | 17.86% | 0.00% | 0.00% | — | — | 471.3 | ok |
| tesseract | vertical_03 | vertical | 62.50% | 75.00% | 0.00% | — | — | 449.3 | ok |
| tesseract | table_01 | table | 100.00% | — | — | 100.00% | 0 | 469.1 | ok |
| tesseract | table_02 | table | 98.41% | — | — | 95.00% | 0 | 475.9 | ok |
| tesseract | table_03 | table | 97.30% | — | — | 93.33% | 0 | 461.4 | ok |
| tesseract | lowcontrast_01 | lowcontrast | 100.00% | 100.00% | — | — | — | 479.0 | ok |
| tesseract | lowcontrast_02 | lowcontrast | 100.00% | 100.00% | — | — | — | 515.3 | ok |
| tesseract | lowcontrast_03 | lowcontrast | 92.00% | 100.00% | — | — | — | 466.8 | ok |
| tesseract | a4_scan_01 | a4_scan | 95.17% | 92.86% | — | — | — | 1414.6 | ok |
| rapidocr | zh_screenshot_01 | zh_screenshot | 100.00% | 100.00% | — | — | — | 1158.1 | ok |
| rapidocr | zh_screenshot_02 | zh_screenshot | 100.00% | 100.00% | — | — | — | 1046.7 | ok |
| rapidocr | zh_screenshot_03 | zh_screenshot | 97.03% | 100.00% | — | — | — | 962.3 | ok |
| rapidocr | vertical_01 | vertical | 0.00% | 100.00% | 25.00% | — | — | 652.9 | ok |
| rapidocr | vertical_02 | vertical | 0.00% | 100.00% | 25.00% | — | — | 732.5 | ok |
| rapidocr | vertical_03 | vertical | 12.50% | 100.00% | 25.00% | — | — | 737.3 | ok |
| rapidocr | table_01 | table | 100.00% | — | — | 100.00% | 0 | 1163.2 | ok |
| rapidocr | table_02 | table | 92.06% | — | — | 95.00% | 0 | 1232.5 | ok |
| rapidocr | table_03 | table | 100.00% | — | — | 100.00% | 0 | 1228.9 | ok |
| rapidocr | lowcontrast_01 | lowcontrast | 14.06% | 0.00% | — | — | — | 980.8 | ok |
| rapidocr | lowcontrast_02 | lowcontrast | 0.00% | 0.00% | — | — | — | 852.4 | ok |
| rapidocr | lowcontrast_03 | lowcontrast | 68.00% | 66.67% | — | — | — | 1037.2 | ok |
| rapidocr | a4_scan_01 | a4_scan | 100.00% | 100.00% | — | — | — | 2096.4 | ok |
| indra | zh_screenshot_01 | zh_screenshot | 96.81% | 100.00% | — | — | — | 108.2 | ok |
| indra | zh_screenshot_02 | zh_screenshot | 100.00% | 100.00% | — | — | — | 107.3 | ok |
| indra | zh_screenshot_03 | zh_screenshot | 92.08% | 0.00% | — | — | — | 118.8 | ok |
| indra | vertical_01 | vertical | 10.00% | 0.00% | 0.00% | — | — | 175.4 | ok |
| indra | vertical_02 | vertical | 7.14% | 0.00% | 0.00% | — | — | 186.5 | ok |
| indra | vertical_03 | vertical | 4.17% | 0.00% | 0.00% | — | — | 177.6 | ok |
| indra | table_01 | table | 94.29% | — | — | 0.00% | 0 | 158.0 | ok |
| indra | table_02 | table | 100.00% | — | — | 0.00% | 0 | 175.5 | ok |
| indra | table_03 | table | 100.00% | — | — | 0.00% | 0 | 163.0 | ok |
| indra | lowcontrast_01 | lowcontrast | 0.00% | 0.00% | — | — | — | 72.0000 | ok |
| indra | lowcontrast_02 | lowcontrast | 0.00% | 0.00% | — | — | — | 67.3000 | ok |
| indra | lowcontrast_03 | lowcontrast | 0.00% | 0.00% | — | — | — | 63.2000 | ok |
| indra | a4_scan_01 | a4_scan | 99.72% | 42.86% | — | — | — | 250.5 | ok |
| paddleocr | zh_screenshot_01 | zh_screenshot | 98.94% | 100.00% | — | — | — | 2769.8 | ok |
| paddleocr | zh_screenshot_02 | zh_screenshot | 100.00% | 100.00% | — | — | — | 2559.2 | ok |
| paddleocr | zh_screenshot_03 | zh_screenshot | 100.00% | 100.00% | — | — | — | 2473.7 | ok |
| paddleocr | vertical_01 | vertical | 0.00% | 100.00% | 25.00% | — | — | 1114.2 | ok |
| paddleocr | vertical_02 | vertical | 0.00% | 100.00% | 25.00% | — | — | 1094.0 | ok |
| paddleocr | vertical_03 | vertical | 16.67% | 100.00% | 25.00% | — | — | 1089.4 | ok |
| paddleocr | table_01 | table | 100.00% | — | — | 100.00% | 0 | 2385.7 | ok |
| paddleocr | table_02 | table | 100.00% | — | — | 100.00% | 0 | 2701.1 | ok |
| paddleocr | table_03 | table | 100.00% | — | — | 100.00% | 0 | 2470.5 | ok |
| paddleocr | lowcontrast_01 | lowcontrast | 100.00% | 100.00% | — | — | — | 2104.7 | ok |
| paddleocr | lowcontrast_02 | lowcontrast | 100.00% | 100.00% | — | — | — | 2111.5 | ok |
| paddleocr | lowcontrast_03 | lowcontrast | 100.00% | 100.00% | — | — | — | 1962.1 | ok |
| paddleocr | a4_scan_01 | a4_scan | 100.00% | 100.00% | — | — | — | 6514.0 | ok |

### 3.2 真实样本

| 引擎 | 样本 | 字符准确率 | 行召回 | 状态 |
| --- | --- | ---: | ---: | --- |
| tesseract | real_cjk_hd_tw_vc_00 | 4.00% | 0.00% | ok |
| tesseract | real_cjk_hd_tw_vc_01 | 1.09% | 0.00% | ok |
| tesseract | real_cjk_hd_tw_vm_00 | 0.37% | 0.00% | ok |
| tesseract | real_cjk_hd_tw_vm_01 | 10.26% | 14.29% | ok |
| tesseract | real_cjk_rs_jp_v_00 | 0.34% | 0.00% | ok |
| tesseract | real_cjk_rs_jp_v_01 | 12.71% | 0.00% | ok |
| tesseract | real_cjk_rs_tw_h_00 | 41.49% | 0.00% | ok |
| tesseract | real_cjk_rs_tw_vc_00 | 1.30% | 0.00% | ok |
| tesseract | real_cjk_rs_tw_vc_01 | 0.00% | 0.00% | ok |
| tesseract | real_cjk_rs_tw_vh_00 | 0.61% | 0.00% | ok |
| tesseract | real_cjk_rs_tw_vh_01 | -18.47% | 0.00% | ok |
| rapidocr | real_cjk_hd_tw_vc_00 | 12.00% | 0.00% | ok |
| rapidocr | real_cjk_hd_tw_vc_01 | 8.70% | 55.56% | ok |
| rapidocr | real_cjk_hd_tw_vm_00 | 4.40% | 0.00% | ok |
| rapidocr | real_cjk_hd_tw_vm_01 | 18.77% | 57.14% | ok |
| rapidocr | real_cjk_rs_jp_v_00 | 14.19% | 0.00% | ok |
| rapidocr | real_cjk_rs_jp_v_01 | 11.60% | 0.00% | ok |
| rapidocr | real_cjk_rs_tw_h_00 | 97.07% | 97.50% | ok |
| rapidocr | real_cjk_rs_tw_vc_00 | 11.69% | 100.00% | ok |
| rapidocr | real_cjk_rs_tw_vc_01 | 9.52% | 100.00% | ok |
| rapidocr | real_cjk_rs_tw_vh_00 | 8.79% | 100.00% | ok |
| rapidocr | real_cjk_rs_tw_vh_01 | 6.27% | 100.00% | ok |
| indra | real_cjk_hd_tw_vc_00 | 4.50% | 0.00% | ok |
| indra | real_cjk_hd_tw_vc_01 | 0.00% | 0.00% | ok |
| indra | real_cjk_hd_tw_vm_00 | 2.56% | 0.00% | ok |
| indra | real_cjk_hd_tw_vm_01 | 75.95% | 0.00% | ok |
| indra | real_cjk_rs_jp_v_00 | 3.72% | 0.00% | ok |
| indra | real_cjk_rs_jp_v_01 | 1.38% | 0.00% | ok |
| indra | real_cjk_rs_tw_h_00 | 99.47% | 60.00% | ok |
| indra | real_cjk_rs_tw_vc_00 | 0.00% | 0.00% | ok |
| indra | real_cjk_rs_tw_vc_01 | 0.00% | 0.00% | ok |
| indra | real_cjk_rs_tw_vh_00 | 0.00% | 0.00% | ok |
| indra | real_cjk_rs_tw_vh_01 | 0.00% | 0.00% | ok |
| paddleocr | real_cjk_hd_tw_vc_00 | 8.00% | 0.00% | ok |
| paddleocr | real_cjk_hd_tw_vc_01 | 9.78% | 55.56% | ok |
| paddleocr | real_cjk_hd_tw_vm_00 | 4.76% | 33.33% | ok |
| paddleocr | real_cjk_hd_tw_vm_01 | 19.06% | 57.14% | ok |
| paddleocr | real_cjk_rs_jp_v_00 | 14.19% | 0.00% | ok |
| paddleocr | real_cjk_rs_jp_v_01 | 11.60% | 0.00% | ok |
| paddleocr | real_cjk_rs_tw_h_00 | 98.14% | 97.50% | ok |
| paddleocr | real_cjk_rs_tw_vc_00 | 12.55% | 100.00% | ok |
| paddleocr | real_cjk_rs_tw_vc_01 | 10.82% | 100.00% | ok |
| paddleocr | real_cjk_rs_tw_vh_00 | 8.79% | 100.00% | ok |
| paddleocr | real_cjk_rs_tw_vh_01 | 6.62% | 100.00% | ok |

## 4. 关键风险与未核实项

1. **环境差异**：本次 WSL/Linux 引擎版本与 #322 Windows 5.5.3 不同，Tesseract 基线
   绝对数字不可与 #322 直接对比；五家横向在同一环境下可比。
2. **真实样本偏繁体古籍**：现代简体引擎天然吃亏，且竖排列序影响字符准确率，
   低分不等于「引擎不可用」，需结合行召回与逐图明细判断。
3. **OneOCR 未出**：Linux 无官方路径，未参与任何打分。
4. **打分口径已验证**：golden_test.py 证明打分库与 #322 口径一致（26 样本，1e-9）；
   但本次未做第三方独立评测，所有数字为本票实测。
5. **不裁定引擎**：本文件只给事实，方向由 #326 在新数字回来后重裁，#323 保持阻塞。
6. **#328 口径勘误（2026-12-20）**：`table_straddle` 原先把 Tesseract 的网格线空白
   level=5 词计为粘连词（19 个全是空白词）；修正后 Tesseract 表格粘连词为 0
   （四引擎均为 0），Tesseract 判定更新为 4/6（中文/竖排✗，表格召回/粘连/低对比/延迟✓）。
   #322 `ocr-quality-spike.md` 的表格粘连词 19 是同一伪影，已加勘误注记；其 escalate
   结论仍由中文截图与竖排两项成立。

