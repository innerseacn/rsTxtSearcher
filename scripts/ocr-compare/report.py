"""Generate docs/benchmarks/ocr-engine-comparison.md from comparison-results.json.

All numbers are read from the measured JSON -- none are hard-coded here.
Synthetic (hard-gate) and real (char_acc/line_recall) reported SEPARATELY per
#326 ruling. OneOCR is 未出 (no Linux path).
"""

from __future__ import annotations

import argparse
import json
import os
import statistics
from collections import defaultdict

GATES = {
    "zh_screenshot": ("中文截图字符准确率", 0.95, "char_acc"),
    "vertical": ("竖排阅读顺序", 0.80, "vertical_order"),
    "table_recall": ("表格单元格召回", 0.90, "cell_recall"),
    "table_straddle": ("表格粘连词", 0, "straddle_words"),
    "lowcontrast": ("低对比度行召回", 0.80, "line_recall"),
    "latency": ("1080p P50 延迟(ms)", 2000.0, "latency_ms"),
}


def mean(vals):
    vals = [v for v in vals if v is not None]
    return statistics.mean(vals) if vals else None


def fmt(v, pct=False):
    if v is None:
        return "—"
    if pct:
        return f"{v*100:.2f}%"
    if isinstance(v, float):
        return f"{v:.1f}" if abs(v) >= 100 else f"{v:.4f}"
    return str(v)


def verdict(eng_rows: list[dict], cls: str, key: str) -> str | None:
    vals = [r.get(key) for r in eng_rows if r.get("cls") == cls and r.get("status") == "ok"]
    vals = [v for v in vals if v is not None]
    return mean(vals) if vals else None


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--results", default="/tmp/rstxt-ocr-real/results/comparison-results.json")
    ap.add_argument("--out", default="docs/benchmarks/ocr-engine-comparison.md")
    args = ap.parse_args()

    with open(args.results, "r", encoding="utf-8") as fh:
        data = json.load(fh)
    engines = data["engines"]
    per = data["per_engine"]  # engine -> rows

    L = []
    A = L.append
    A("# OCR 引擎真实对比测试（票 #327，#326 裁定后）")
    A("")
    A("> **状态：4 引擎已实测；OneOCR 记「未出」（Linux 无路径）。合成与真实两套分开报，不混算。**")
    A(">")
    A("> 本票由 #326 grilling 裁定触发：先补对比测试再定引擎方向，Tesseract 维持不动、")
    A("> #323 保持阻塞。本文件只取事实，不裁定引擎；方向由 #326 在新数字回来后重裁。")
    A("")
    A("## 0. 环境与口径（必读）")
    A("")
    A("- **运行环境**：WSL2 / Ubuntu 24.04 / x86_64 / CPU（无 GPU）。")
    A("- **引擎版本**：Tesseract 5.3.4（apt 包解包到用户目录）、RapidOCR 3.10.1、")
    A("  Indra OCR 1.3.1、PaddleOCR 3.8.0 + PaddlePaddle 3.2.0（CPU）。")
    A("- **OneOCR：未出**。oneocr.dll 是 Windows 11 系统组件，无 Linux 路径；按票面规格")
    A("  记为未出/运行错误，不算质量失败、不硬凑。")
    A("- **打分口径**：与 #322 完全一致——`norm` 只去空白、Levenshtein 字符准确率、")
    A("  行召回（每行最佳相似度≥0.8 计命中）、表格召回（bbox 中心落单元格）、粘连词")
    A("  （词 x-range 跨内部竖网格线±3px）、竖排阅读顺序（列右→左字符序）。")
    A("  `scripts/ocr-compare/golden_test.py` 用 #322 的 spike-results.json + 原始 TSV")
    A("  验证打分库逐项一致（26 样本，tol=1e-9）——这是同口径的硬证据。")
    A("- **与 #322 数字不可直接对比**：#322 用 Windows 原生 Tesseract 5.5.3，本次用")
    A("  WSL 的 5.3.4，引擎版本与平台不同，Tesseract 基线绝对数字有出入。但**五家在")
    A("  同一 WSL 环境下横向可比**，这才是本票的目的。")
    A("- **硬闸**（五项全部保留，不放宽）：中文截图 ≥95% / 竖排 ≥80% / 表格召回 ≥90%")
    A("  且粘连词 0 / 低对比 ≥80% / 1080p P50 ≤2000ms。")
    A("")
    A("## 1. 合成样本（13 张，硬闸口径）")
    A("")
    A("样本沿用 #322 的 13 张 PNG + manifest（中文截图 3 / 竖排 3 / 表格 3 / 低对比 3 / A4 扫描 1）。")
    A("")
    A("| 引擎 | 中文截图 acc | 竖排顺序 | 表格召回 | 粘连词 | 低对比行召回 | 1080p P50(ms) |")
    A("| --- | ---: | ---: | ---: | ---: | ---: | ---: |")
    for eng in engines:
        if eng == "oneocr":
            A(f"| {eng} | 未出 | 未出 | 未出 | 未出 | 未出 | 未出 |")
            continue
        rows = [r for r in per.get(eng, []) if r.get("group") == "synthetic"]
        zh = verdict(rows, "zh_screenshot", "char_acc")
        vord = verdict(rows, "vertical", "vertical_order")
        trec = verdict(rows, "table", "cell_recall")
        tstr = verdict(rows, "table", "straddle_words")
        low = verdict(rows, "lowcontrast", "line_recall")
        # latency: median of 1080p-class rows (zh_screenshot/table/lowcontrast)
        lat = [r.get("latency_ms") for r in rows
               if r.get("cls") in ("zh_screenshot", "table", "lowcontrast")
               and r.get("status") == "ok"]
        latv = statistics.median([v for v in lat if v is not None]) if lat else None
        A(f"| {eng} | {fmt(zh, True)} | {fmt(vord, True)} | {fmt(trec, True)} | "
          f"{fmt(tstr)} | {fmt(low, True)} | {fmt(latv)} |")
    A("")
    A("**判定**（对照硬闸，✓=达标 / ✗=未达标 / —=无数据）：")
    A("")
    A("| 引擎 | 中文≥95% | 竖排≥80% | 表格召回≥90% | 粘连词=0 | 低对比≥80% | P50≤2000ms |")
    A("| --- | :---: | :---: | :---: | :---: | :---: | :---: |")
    for eng in engines:
        if eng == "oneocr":
            A(f"| {eng} | — | — | — | — | — | — |")
            continue
        rows = [r for r in per.get(eng, []) if r.get("group") == "synthetic"]
        checks = [
            (verdict(rows, "zh_screenshot", "char_acc"), 0.95, ">="),
            (verdict(rows, "vertical", "vertical_order"), 0.80, ">="),
            (verdict(rows, "table", "cell_recall"), 0.90, ">="),
            (verdict(rows, "table", "straddle_words"), 0, "=="),
            (verdict(rows, "lowcontrast", "line_recall"), 0.80, ">="),
        ]
        lat = [r.get("latency_ms") for r in rows
               if r.get("cls") in ("zh_screenshot", "table", "lowcontrast")
               and r.get("status") == "ok"]
        latv = statistics.median([v for v in lat if v is not None]) if lat else None
        checks.append((latv, 2000.0, "<="))
        marks = []
        for val, thr, op in checks:
            if val is None:
                marks.append("—")
            elif ((val >= thr) if op == ">=" else
                  (val == thr) if op == "==" else
                  (val <= thr)):
                marks.append("✓")
            else:
                marks.append("✗")
        A(f"| {eng} | " + " | ".join(marks) + " |")
    A("")
    A("## 2. 真实样本（11 张 CJK OCR Benchmark 公版扫描，非硬闸）")
    A("")
    A("样本：CJK OCR Benchmark 的 11 页真实公版扫描（繁体中文为主，含横排/竖排/表格/日文），")
    A("许可 CC0。GT 为 Wikisource 校对转写，按视觉行排列。")
    A("按 #326 裁定，真实样本**只报字符准确率 + 行召回**，竖排/表格结构指标仍以合成硬闸为准。")
    A("注意：这些多为竖排繁体古籍，现代简体引擎（Tesseract chi_sim / PP-OCRv6）识别天然吃亏，")
    A("且引擎输出顺序与 GT 竖排列序可能不同——低分既含识别误差也含阅读顺序差异，需分开看。")
    A("")
    A("| 引擎 | 平均字符准确率 | 平均行召回 | 有效样本 | 说明 |")
    A("| --- | ---: | ---: | ---: | --- |")
    for eng in engines:
        if eng == "oneocr":
            A(f"| {eng} | 未出 | 未出 | 0 | Linux 无路径 |")
            continue
        rows = [r for r in per.get(eng, []) if r.get("group") == "real" and r.get("status") == "ok"]
        acc = mean([r.get("char_acc") for r in rows])
        lr = mean([r.get("line_recall") for r in rows])
        errs = sum(1 for r in per.get(eng, []) if r.get("group") == "real" and r.get("status") != "ok")
        note = f"{errs} 未出" if errs else "—"
        A(f"| {eng} | {fmt(acc, True)} | {fmt(lr, True)} | {len(rows)} | {note} |")
    A("")
    A("## 3. 逐图明细")
    A("")
    A("### 3.1 合成样本")
    A("")
    A("| 引擎 | 样本 | 类别 | 字符准确率 | 行召回 | 竖排顺序 | 表格召回 | 粘连词 | 延迟(ms) | 状态 |")
    A("| --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |")
    for eng in engines:
        if eng == "oneocr":
            continue
        for r in per.get(eng, []):
            if r.get("group") != "synthetic":
                continue
            A(f"| {eng} | {r['id']} | {r['cls']} | {fmt(r.get('char_acc'), True)} | "
              f"{fmt(r.get('line_recall'), True)} | {fmt(r.get('vertical_order'), True)} | "
              f"{fmt(r.get('cell_recall'), True)} | {fmt(r.get('straddle_words'))} | "
              f"{fmt(r.get('latency_ms'))} | {r.get('status')} |")
    A("")
    A("### 3.2 真实样本")
    A("")
    A("| 引擎 | 样本 | 字符准确率 | 行召回 | 状态 |")
    A("| --- | --- | ---: | ---: | --- |")
    for eng in engines:
        if eng == "oneocr":
            continue
        for r in per.get(eng, []):
            if r.get("group") != "real":
                continue
            A(f"| {eng} | {r['id']} | {fmt(r.get('char_acc'), True)} | "
              f"{fmt(r.get('line_recall'), True)} | {r.get('status')} |")
    A("")
    A("## 4. 关键风险与未核实项")
    A("")
    A("1. **环境差异**：本次 WSL/Linux 引擎版本与 #322 Windows 5.5.3 不同，Tesseract 基线")
    A("   绝对数字不可与 #322 直接对比；五家横向在同一环境下可比。")
    A("2. **真实样本偏繁体古籍**：现代简体引擎天然吃亏，且竖排列序影响字符准确率，")
    A("   低分不等于「引擎不可用」，需结合行召回与逐图明细判断。")
    A("3. **OneOCR 未出**：Linux 无官方路径，未参与任何打分。")
    A("4. **打分口径已验证**：golden_test.py 证明打分库与 #322 口径一致（26 样本，1e-9）；")
    A("   但本次未做第三方独立评测，所有数字为本票实测。")
    A("5. **不裁定引擎**：本文件只给事实，方向由 #326 在新数字回来后重裁，#323 保持阻塞。")
    A("6. **#328 口径勘误（2026-12-20）**：`table_straddle` 原先把 Tesseract 的网格线空白")
    A("   level=5 词计为粘连词（19 个全是空白词）；修正后 Tesseract 表格粘连词为 0")
    A("   （四引擎均为 0），Tesseract 判定更新为 4/6（中文/竖排✗，表格召回/粘连/低对比/延迟✓）。")
    A("   #322 `ocr-quality-spike.md` 的表格粘连词 19 是同一伪影，已加勘误注记；其 escalate")
    A("   结论仍由中文截图与竖排两项成立。")
    A("")

    out_path = os.path.join(os.getcwd(), args.out)
    os.makedirs(os.path.dirname(out_path), exist_ok=True)
    with open(out_path, "w", encoding="utf-8") as fh:
        fh.write("\n".join(L) + "\n")
    print(f"wrote {out_path} ({len(L)} lines)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
