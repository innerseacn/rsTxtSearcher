# OCR 低对比度前置验证（票 #328，#326 重裁前置）

> **状态：PASS —— RapidOCR 3.10.1 small 档 + 灰度 min-max 归一化通过 #326 修正后全部门槛；#323 可解锁。**
>
> 全自动执行，WSL2 / Ubuntu 24.04 / x86_64 / CPU（无 GPU），不手测。

## 0. 结论速览

| 项 | 结果 | 门槛 | 判定 |
| --- | ---: | ---: | :---: |
| 中文截图字符准确率 | 99.01%（3 图均值） | ≥90% | ✓ |
| 表格单元格召回 | 98.33% | ≥90% | ✓ |
| 表格粘连词 | 0（修正口径后） | =0 | ✓ |
| 低对比度行召回 | 100.00%（3 图全过） | ≥80% | ✓ |
| 1080p 单图 P50 延迟 | 703.7 ms（27 次调用） | ≤2000 ms | ✓ |
| A4 扫描件延迟 | 2144.7 ms | <5000 ms | ✓ |
| 竖排 | acc 0/0/12.5%，vord 25%，行召回 100% | 不阻塞（已知限制） | 记录 |
| 峰值内存（整进程 RSS） | 712.7 MiB | 记录项 | 记录 |

修正口径后全部门槛通过，方案为 **small 档 + 灰度 min-max 归一化**；medium 档未执行（A 已通过，按最低代价原则停止）。

## 1. 环境与方案

- 引擎：RapidOCR 3.10.1 + onnxruntime 1.32.0（CPU），模型：
  `PP-OCRv6_det_small.onnx` 9,929,594 B + `PP-OCRv6_rec_small.onnx` 21,234,383 B +
  `ch_ppocr_mobile_v2.0_cls_mobile.onnx` 585,532 B（合计 31,749,509 B ≈ 30.3 MiB）。
  字典已嵌 `PP-OCRv6_rec_small.onnx` 的 ONNX `character` 元数据，运行不下载外部 dict/字体。
- 预处理：`cv2.imread` → `cv2.cvtColor(BGR2GRAY)` → `cv2.normalize(NORM_MINMAX, 0, 255)`，
  不缩放、不做形态学操作；对全部 13 张合成样本统一启用（不仅低对比）。
- 样本：#322 的 13 张合成 PNG + manifest（`/mnt/d/tmp/rstxt-ocr-samples`，只读）。
- 计时：预处理 + `RapidOCR(...)` 调用；每张 3 轮共 27 次 1080p 调用，P50 取排序中位数。
  [实测] 不含 Python/模型加载时间；整进程峰值 RSS [实测] 712.7 MiB。

## 1.1 低对比度预处理候选（3 张图，均 [实测]）

| 方案 | 低对比度行召回 | 选择 |
| --- | ---: | --- |
| raw（无预处理，基线） | 22.22%（#327 原值） | 否 |
| `gray_norm`（灰度 + min-max 归一化） | 100.00% | **选** |
| CLAHE（灰度 + clipLimit=2） | 100.00% | 否（多一步且稍慢） |
| `gray_norm` + 2×/3× 放大 | 100.00% | 否（无收益且更慢） |
| medium 档（方案 B）/ 组合（方案 C） | 未实测 | A 已通过且模型更小、速度更快 |

## 2. 逐图结果（gray_norm + small，[实测]）

| 样本 | 类 | 字符准确率 | 行召回 | 竖排顺序 | 单元格召回 | 粘连词 | 延迟(ms) |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| zh_screenshot_01 | zh_screenshot | 100.00% | 100.00% | — | — | — | 1139.1 |
| zh_screenshot_02 | zh_screenshot | 100.00% | 100.00% | — | — | — | 671.4 |
| zh_screenshot_03 | zh_screenshot | 97.03% | 100.00% | — | — | — | 639.8 |
| vertical_01 | vertical | 0.00% | 100.00% | 25.00% | — | — | 344.3 |
| vertical_02 | vertical | 0.00% | 100.00% | 25.00% | — | — | 394.7 |
| vertical_03 | vertical | 12.50% | 100.00% | 25.00% | — | — | 407.9 |
| table_01 | table | 100.00% | — | — | 100.00% | 0 | 709.1 |
| table_02 | table | 92.06% | — | — | 95.00% | 0 | 797.7 |
| table_03 | table | 100.00% | — | — | 100.00% | 0 | 721.6 |
| lowcontrast_01 | lowcontrast | 100.00% | 100.00% | — | — | — | 636.5 |
| lowcontrast_02 | lowcontrast | 100.00% | 100.00% | — | — | — | 849.5 |
| lowcontrast_03 | lowcontrast | 100.00% | 100.00% | — | — | — | 801.7 |
| a4_scan_01 | a4_scan | 100.00% | 100.00% | — | — | — | 2144.7 |

- 1080p P50 = 703.7 ms（27 次：min 583.2 / max 1139.1 ms）。
- 竖排为已知限制（RapidOCR 列序左→右；重排后 ~98.6% 字符准确率），不阻塞 #323。

## 3. 口径勘误与复现

- `scripts/ocr-compare/compare.py` 的 `table_straddle` 已忽略纯空白词；`recompute_straddle.py`
  重算 #327 原始 JSON：Tesseract 7/6/6 → 0/0/0，RapidOCR/Indra/PaddleOCR 均 0。
- `docs/benchmarks/ocr-engine-comparison.md` 已重生成（Tesseract 判定 4/6，§4 第 6 条勘误）；
  `docs/benchmarks/ocr-quality-spike.md` 已追加 §11 勘误注记（#322 escalate 仍由中文/竖排成立）。

```sh
.venv-ocr/bin/python scripts/ocr-compare/lowcontrast_spike.py
python3 scripts/ocr-compare/recompute_straddle.py
python3 scripts/ocr-compare/report.py
python3 scripts/ocr-compare/golden_test.py
```

## 4. 闸门结果（[实测] 2026-12-20）

- `npm run build` ✓（tsc + vite）
- `cargo test --offline --workspace` ✓（全绿）
- `cargo clippy --offline --all-targets -- -D warnings` ✓（0 warning）
- `comm -23 <(find vendor -type f|sort) <(git ls-files vendor|sort)` 为空 ✓（`vendor/` 零变化）
- `python3 scripts/ocr-compare/golden_test.py` ✓（26 样本，tol=1e-9）
- 本票为自动 spike，无运行期代码落地，未改 `docs/manual-test-checklist.md`。
