# Excel 三闸门上限压测与定值（决策 #271 → 执行 #300）

> 状态：**实现已落地；压测判决未出。** 三道闸的生产默认值保持 50 MiB / 20M chars / 120s，没有因本票改动。Windows 原生 release 的 100/200 MiB 真实工作簿压测由用户按第 5 节 runner 交接运行，agent 只读结果文件并按第 2 节预声明规则定值。在拿到 \`D:\tmp\rstxt-excel-stress-*\summary.txt\` 之前，任何档位数字都不填写、不推算、不编造；WSL 静态闸门不能代替 Windows 实测。

## 1. 动机与范围

\`SHEET_MAX_FILE_BYTES = 50 MiB\` 是三道闸里最紧的一道，但另外两道按内容与时间计（20M 抽取字符 / 120s 墙钟）。只放宽字节闸，高压缩比工作簿会先撞字符闸，形成「假放宽」。#271 定案 A′：

1. 三闸门联动；file bytes 为主闸，chars/timeout 仅在压测撞到时按规则上调，否则不动。
2. 本轮不拍数字：按预声明规则产出压测数据后定值，不再回票裁定。
3. 可配方式 = env 覆盖先行；config.toml + 设置页另开票。
4. 验收 = 仅自动闸门，**不加手测 checkbox**（用户有意覆盖 AGENTS.md 的非 UI hands-on 触发词）。

B（只调常量）、C（流式分块）、D（按扩展名差异化）不采用；不改 calamine 解析路径、CJK 映射、\`config.rs\` / \`settings.ts\` / \`main.ts\` / \`state.ts\` / \`vendor/\`。

## 2. 预声明定值规则（先于数据固定）

记 50 MiB 档为基线；每组 ≥3 轮，丢弃首轮冷启动，记录耗时、峰值内存、抽取字符数、实际撞到的闸。

1. **file bytes**：100 MiB 样本若「不撞 20M chars、不撞 120s、峰值内存 ≤ 基线 2×」→ 取 100 MiB；否则维持 50 MiB 并按负结果结案。仅当 100 MiB 达标且 200 MiB 同样满足且峰值内存 ≤ 基线 3× → 取 200 MiB。
2. **chars**：实测字符数 > 20M → 取实测最大值 ×1.5（封顶 60M）；否则 20M 不动。
3. **timeout**：实测耗时 > 120s → 取实测最大值 ×1.5（封顶 300s）；否则 120s 不动。
4. env 覆盖只用于压测与高级用户，生产默认值仍是硬常量；超限仍 \`TooLarge\` / \`Timeout\`，不静默跳过、不截断。

## 3. 本次实现（已落地）

| 位置 | 内容 |
|---|---|
| \`crates/parsers/src/sheet.rs\` | 新增 \`SheetLimits { max_file_bytes, max_extracted_chars, timeout }\` + \`resolve()\`（纯函数，默认常量 + 显式覆盖）+ \`from_env()\`（读 env）。\`extract_sheet_file_with_password\` / \`extract_sheet_bytes_with_password\` / 两个 \`#[cfg(test)]\` 单格式入口共用同一解析结果。 |
| env | \`RSTXT_SHEET_MAX_FILE_BYTES\` / \`RSTXT_SHEET_MAX_EXTRACTED_CHARS\` / \`RSTXT_SHEET_TIMEOUT_SECS\`。仿 \`pdf.rs:effective_pdf_timeout\`：缺失、非数字、≤0 一律回落硬常量，闸门不可被 env 关掉。 |
| 测试 | \`sheet_max_file_bytes_is_50_mib\` 仍钉死 50 MiB / 20M / 120s 默认值；新增 \`sheet_limits_env_overrides_and_invalid_values\`；稀疏边界测试用 \`SheetLimits::from_env().max_file_bytes\` 动态取限（恰好通过 / +1 拒绝），.xlsx/.xls/.et 三扩展名共用，保留 CJK 断言的既有测试不动。 |
| 压测钩子 | 两个 \`#[ignore]\` 测试继续用 \`RSTXT_STRESS_XLSX\` / \`RSTXT_STRESS_XLS\`，额外打印一行 \`[sheet-stress] kind=… bytes=… chars=… elapsed_ms=… gate=…\`；撞闸是测量值不是测试失败（Parse/Unsupported 仍失败）。 |

零填充稀疏文件只能证明闸门数值，不能证明真实 100/200 MiB 工作簿可被索引；这一风险由第 5 节的真实工作簿压测承担（见第 7 节）。

## 4. 样本生成

\`scripts/generate-excel-stress.py\`（标准库，复用 \`generate-office-fixtures.py\` 的 OOXML/BIFF8 helper）：

\`\`\`powershell
python3 scripts/generate-excel-stress.py --all --dir D:\tmp\rstxt-excel-stress-<ts>\samples
\`\`\`

- 生成 50 / 100 / 200 MiB × xlsx / xls 共 6 个真实工作簿：每个单元格是确定性的、不重复的 ASCII+CJK 文本，不是稀疏零文件。
- xlsx 流式写 \`inlineStr\` 单元格 + ZIP_DEFLATED，按压缩后文件大小逼近目标；xls 用 65536 行 × 多列 LABEL（UTF-16LE）并补了一个 **DIFAT 感知的 CFB 写器**——fixture 写器的单 FAT 容器上限约 7 MiB，撑不到 100/200 MiB。
- 输出 JSON 摘要（path/bytes/rows/cells/chars_est）；文件落在 \`D:\tmp\`，不进 \`fixtures/\`、不入 git。
- 生成器可用性已在 WSL 用小规模样本验证：xlsx/xls 都能被 \`sheet.rs\` 解析（\`gate=none\`）；该验证不是压测数据，不写进下表。

## 5. 压测 runner（用户在 Windows 原生 release 运行）

\`\`\`powershell
powershell -ExecutionPolicy Bypass -File scripts\run-excel-stress.ps1
# 可选：-Repo D:\dev\rsTxtSearcher -OutDir D:\tmp\rstxt-excel-stress-xxx -Rounds 4
\`\`\`

runner 自包含：生成样本 → \`cargo test --release -p rstxt-parsers --lib --no-run\` 取测试可执行文件路径 → 每个样本 × \`Rounds\` 轮直接跑对应 ignored 测试（\`round\` 为组内轮次，各组从 1 重新计数；\`$roundNo\` 只作日志文件名唯一序号），轮询测试进程的 \`PeakWorkingSet64\`，解析 \`[sheet-stress]\` 行 → 写：

| 文件 | 内容 |
|---|---|
| \`<OutDir>\results.tsv\` | 逐轮：round（组内轮次，各组从 1 起）/ kind / size_mib / bytes / elapsed_ms / peak_mib / chars / gate |
| \`<OutDir>\summary.txt\` | 汇总 + **PROPOSED** 判决（按第 2 节实测数值规则机械计算；gate_hit 仅为观测列，待 agent 确认） |
| \`<OutDir>\logs\` | 每轮 stdout/stderr |
| \`<OutDir>\harness.log\` | 运行轨迹 |

测量时三道闸被预放开（\`RSTXT_SHEET_MAX_FILE_BYTES=262144000\`、\`_MAX_EXTRACTED_CHARS=2000000000\`、\`_TIMEOUT_SECS=1800\`），以便观察原始耗时/内存/字符数；生产默认值不变。平台必须是 Windows 11 原生 MSVC release 的测试二进制（非 WSLg、非 devUrl）。

runner 的达标判定只按实测数值，**不用 gate_hit**：gate 预放开只是让压测跑完并产出指标的测量手段，\`gate=none\` 不能冒充「未撞 20M chars / 120s」。file 档位要求 100 MiB 两个扩展名样本均满足 \`chars ≤ 20,000,000\`、\`elapsed ≤ 120,000ms\`、\`peak ≤ 50 MiB 基线×2\`；200 MiB 另需 \`peak ≤ 基线×3\`。汇总丢弃各组组内第 1 轮（冷启动）后，**六个组（xlsx/xls × 50/100/200 MiB，含 50 MiB 基线组）每组都要求保留轮数 ≥ 3**；任一组不足标「未出（轮数不足：kind/size MiB 保留 N 轮）」，不据此给出正/负结果——轮数不足的基线组不得用来算 2×/3× 阈值。缺 50 MiB 基线（\`basePeak=0\`）标「未出（缺基线）」，缺 100/200 MiB 档位标「未出（缺档位数据）」。轮数不足 / 缺基线 / 缺档位时，chars 与 timeout 的 PROPOSED 也一并标「未出（缺数据 / 轮数不足）」，只在六组数据齐备时才按第 2 节公式输出数值。

results.tsv 与 summary.txt 均以显式 UTF-8（无 BOM）写出，避免 PowerShell 5.1 默认 ANSI 把中文判决写成乱码。

样本档位由字节数按「最近档位 + 5 MiB / 5% 容差」派生，不要求四舍五入后恰好等于 50/100/200 MiB：xls 写器固定 65536 行，200 MiB 目标实际可能落到约 201 MiB，仍归 200 MiB 组；超出容差的样本会明确报 ERROR 并跳过。

## 6. 数据（待填 — 未拿到 Windows 实测前保持空白）

### 6.1 逐轮原始数据（模板 — 待填）

| round | kind | size_mib | bytes | elapsed_ms | peak_mib | chars | gate |
|---|---|---:|---:|---:|---:|---:|---|

### 6.2 汇总（丢弃各组首轮冷启动，模板 — 待填）

| kind | size | n | elapsed_max_ms | peak_max_mib | chars_max | gate_hit | note |
|---|---|---:|---:|---:|---:|---:|---|

## 7. 判决（未出）

| 闸门 | 当前生产默认 | 判决 | 依据 |
|---|---|---|---|
| file bytes | 50 MiB | **未出** | 待 100/200 MiB 样本耗时/内存/撞闸数据 |
| chars | 20,000,000 | **未出** | 待实测字符数是否 > 20M |
| timeout | 120 s | **未出** | 待实测耗时是否 > 120s |

拿到 \`summary.txt\` 后按第 2 节规则填入上表并据此更新测试断言；若 100 MiB 档未达标，按负结果结案并维持 50 MiB，不擅自定值。\`summary.txt\` 的 PROPOSED 只是机械计算，agent 必须核对 \`results.tsv\` 后确认。

## 8. 代价 / 遗留

- 本票有意不加手测 checkbox：稀疏边界测试只能证明闸门数值；真实工作簿在 Windows 原生 release 下可被索引由第 5 节压测数据承担。若真机发现问题另开决策票。
- config.toml + 设置页暴露三道闸是独立后续票；本轮只有 env 覆盖。
- 基线文件 \`scripts/test-count-baseline*.txt\` 由协调会话统一重算提交，本分支不改。

## 9. 复现步骤

1. Windows 原生检出更新到含 #300 的 main。
2. 按第 4 节生成样本（或 runner 自动做）。
3. 按第 5 节跑 runner，读 \`<OutDir>\summary.txt\` 与 \`results.tsv\`。
4. agent 按第 2 节定值，更新本节与 \`sheet.rs\` 断言；拿不到数据则保持「未出」并在最终报告写明。
