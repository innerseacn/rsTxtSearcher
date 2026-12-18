# OCR 质量对拍 spike（票 #322，前置 #318 定案 5 / 执行票 #323）

> **状态：harness 已自检，测量未出，验收口径未定档，阻塞 #323。**
>
> 本文件是 #322 的证据归档位。测量必须由 Windows 原生实机用
> `scripts/run-ocr-quality-spike.ps1` 跑出；截至 2026-12-17 的执行会话里既没有
> Tesseract 可执行文件，也没有任何 tessdata 模型（见 §1），且本票禁止下载模型、
> 禁止在 WSL 冒充实机证据。因此 §5/§6 的所有实测栏写「未出」，**没有任何数字是
> 估算或补写的**。判决按预声明规则只能在 Windows 跑完后落：「验收口径定为
> `tessdata_fast` / `tessdata_best` 档」或「回 #318 改评第二引擎」。

## 0. 结论速览

| 项 | 内容 |
| --- | --- |
| 验收口径 | **未定档**（等待 Windows 实测；当前阻塞 #323） |
| 本票已交付 | 自包含 harness（生成样本 + 调用引擎 + 打分 + 判档）、样本清单与 ground truth、指标口径、纸面阈值起点、预声明判决、Windows checklist |
| 本票未做（按边界） | 不改 `vendor/` / UI / 插件，不下载模型，不提交样本图片，不改基线文件 |
| 环境实测 | WSL 与 Windows 两侧均无 `tesseract`；仓库无随包 `tessdata/`（#323 才交付） |

## 1. 环境事实（本会话检查结果）

| 检查 | 命令 / 方法 | 结果 |
| --- | --- | --- |
| WSL 引擎 | `command -v tesseract; tesseract --version` | 未安装（`tesseract: command not found`，exit 127） |
| Windows 引擎 | `powershell.exe -NoProfile -Command "Get-Command tesseract"` | 无结果（PS 5.1.22000.2538） |
| Windows 安装目录 | `C:\Program Files\Tesseract-OCR`、`C:\Program Files (x86)\Tesseract-OCR`、`%LOCALAPPDATA%\Programs\Tesseract-OCR`；及 `C:\` 深度 3 搜索 `tesseract.exe` | 均不存在 |
| 仓库模型 | `grep -rl tessdata`（排除 `vendor/`）、`find -iname '*tessdata*'` | 只命中 `docs/ocr-engine-selection.md`；无 `tessdata/`、无模型文件 |
| Windows 互操作 | `/mnt/c` + `powershell.exe` | 可用（harness 的自检与样本生成经此实际执行，见 §2） |

结论：没有引擎与模型可跑；按 #322 约束不联网下载模型。测量交接给用户在 Windows 实机执行（§7）。

## 2. Harness 与自检

脚本：`scripts/run-ocr-quality-spike.ps1`
（UTF-8 with BOM，Windows PowerShell 5.1 原生；只依赖 `System.Drawing` 渲染样本，零外部 Python/Node 依赖，零网络访问。）

| 模式 | 命令 | 行为 |
| --- | --- | --- |
| 自检 | `-SelfTest` | 用合成 TSV 验证「TSV 解析 → 逐指标打分 → 判档」全链路；**不需要 Tesseract** |
| 只生成样本 | `-GenerateOnly` | 渲染 13 张 PNG + `manifest.json`（含 ground truth 与表格几何），不测任何东西 |
| 正式对拍 | `-TesseractExe ... -TessdataFast ... -TessdataBest ...`（可选 `-ExtraDir`） | 两档逐样本调用 Tesseract，写 `spike-results.json` + `summary.md` |

本会话实际执行结果（Windows 原生 PowerShell，经 `/mnt/c` 互操作）：

- `-SelfTest`：**63 / 63 项 `SELFTEST ok`，`SELFTEST RESULT: PASS`，退出码 0**
  （覆盖：13 张样本与 5 类数量；理想引擎下每样本 `char_acc = 1.0`、竖排顺序 1.0、表格召回 1.0 且粘连词 0、低对比度行召回 1.0；退化引擎下 `char_acc` 精确等于 `1 − 1/len`、竖排顺序降到 0.75、表格召回降到 0.8889、出现 1 个粘连词；判档函数真值表——含**延迟 2500 ms 时质量全达标仍 `pass=false`**；**运行有效性**（非零 exit / 空 TSV → 未出，绝不当成 `char_acc=0` 的质量失败）；预声明判决分支真值表（fast 达标→fast、fast 与 best 都达标→fast、fast 未跑→未出、fast 未达标而 best 未跑→未出、fast 运行错误→未出、仅 best 达标→best、两档均有效且质量均未达标→escalate、都未跑→未出、质量达标仅延迟未过→`pending_latency` 不自动换引擎、fast 延迟未过而 best 达标→best）；`-ExtraDir` 的数组合并不丢记录，且合并后的 `manifest.json` 为纯文本 JSON（无 `PSPath` 等 provider 元数据））。
- `-GenerateOnly`：13 张 PNG + `manifest.json`，退出码 0（样本大小见 §3）；带 `-ExtraDir` 时 14 条、`manifest.json` 18,469 B（[实测]）。
- 缺 `-TesseractExe` 的正式调用：退出码 1，报错「TesseractExe is required ... Nothing was measured.」，不写任何结果数字。
- 人工目检渲染样本（`zh_screenshot_01`、`zh_screenshot_03`、`vertical_01`、`vertical_03`、`table_01`、`lowcontrast_01`、`a4_scan_01`）：无豆腐块、无裁切；竖排四列按右→左排布、列内自上而下；表格网格线与文字不重叠；低对比度 `#777777` on `#8A8A8A` 肉眼可辨但偏暗（符合设计）。

**自检不替代实测**：它只证明打分公式、TSV 解析与判档逻辑正确；Tesseract 两档的真实质量仍为「未出」。

## 3. 样本清单（§4 边界样本，临时目录，不入库）

脚本在 `<OutDir>`（默认 `D:\tmp\rstxt-ocr-samples`）生成；**图片与 `manifest.json` 不提交进仓库**，重跑即可复现。生成文本即 ground truth（脚本内单一来源，`manifest.json` 同步落盘）。下表尺寸/字节为 `-GenerateOnly` 的 [实测] 输出：

| id | 类 | 尺寸 | PNG 字节 | GT 字数 | 构造 |
| --- | --- | --- | ---: | ---: | --- |
| `zh_screenshot_01` | 中文截图 | 1920×1080 | 26,884 | 101 | 22px 微软雅黑，含全/半角标点、盘符路径、中英混排 |
| `zh_screenshot_02` | 中文截图 | 1920×1080 | 28,506 | 98 | 22px，通知卡片文案，千分位数字、箭头符号 `→`、书名号式引号「」 |
| `zh_screenshot_03` | 中文截图 | 1920×1080 | 14,391 | 119 | **15px 小字**代码/注释混排（已知难例，见 §8 局限） |
| `vertical_01` | 竖排 | 900×1200 | 20,519 | 20 | 4 列 × 5 字，44px，逐字直立排布，列右→左 |
| `vertical_02` | 竖排 | 900×1200 | 25,390 | 28 | 4 列 × 7 字 |
| `vertical_03` | 竖排 | 900×1200 | 19,537 | 24 | 4 列 × 6 字，**含全角标点**（，。） |
| `table_01` | 表格 | 1920×1080 | 29,072 | 70 | 3 列 × 6 行（表头 姓名/部门/金额），2px 网格，22px，千分位与小数 |
| `table_02` | 表格 | 1920×1080 | 25,804 | 63 | 4 列 × 5 行（序号/产品/单价/库存） |
| `table_03` | 表格 | 1920×1080 | 24,259 | 74 | 3 列 × 5 行（城市/人口/占比），含百分号 |
| `lowcontrast_01` | 低对比度 | 1920×1080 | 19,477 | 67 | `#777777` 字 on `#8A8A8A` 底，16px，3 行 |
| `lowcontrast_02` | 低对比度 | 1920×1080 | 20,969 | 71 | 同上，4 行 |
| `lowcontrast_03` | 低对比度 | 1920×1080 | 16,939 | 54 | 同上，3 行，含 `Ctrl+Shift+F` 等英文键名 |
| `a4_scan_01` | A4 扫描件 | 1654×2339 | 114,836 | 368 | A4 @200dpi，26px，标题 + 四段正文 + 落款，含「未出」等全角标点 |

合计：中文截图 3、竖排 3、表格 3（53 个单元格）、低对比度 3、A4 扫描件 1。

各类 ground truth（与脚本一致；完整文本见运行后 `<OutDir>\manifest.json`）：

<details>
<summary>中文截图</summary>

- `zh_screenshot_01`：`搜索设置` / `索引根目录：D:\work\材料` / `模糊搜索：全文检索 · 精准匹配` / `包含英文词 rsTxtSearcher 与日期 2026-12-17。` / `全角标点：“测试”，《说明》；半角标点: test, ok.`
- `zh_screenshot_02`：`系统通知` / `扫描完成，共处理 1,234 个文件，失败 5 个。` / `请检查「设置 → 索引」中的排除规则。` / `上次扫描时间：2026 年 12 月 17 日 09:30` / `点击此处查看失败明细，或导出为 CSV。`
- `zh_screenshot_03`：`// 计算文件哈希` / `let digest = sha256(bytes); // 32 字节` / `if (digest == expected) { return true; }` / `// 中文注释：哈希用于去重与增量扫描` / `const 索引版本 = 3;`

</details>

<details>
<summary>竖排（按阅读顺序：最右列为第 1 列）</summary>

- `vertical_01`：春眠不觉晓 / 处处闻啼鸟 / 夜来风雨声 / 花落知多少
- `vertical_02`：风急天高猿啸哀 / 渚清沙白鸟飞回 / 无边落木萧萧下 / 不尽长江滚滚来
- `vertical_03`：床前明月光， / 疑是地上霜。 / 举头望明月， / 低头思故乡。

</details>

<details>
<summary>表格（逐行，单元格以 | 分隔）</summary>

- `table_01`：姓名|部门|金额 / 张三|技术部|12,345.00 / 李四|市场部|9,876.50 / 王五|财务部|1,234,567.89 / 赵六|人事部|45.00 / 孙七|研发部|87.50
- `table_02`：序号|产品|单价|库存 / 1|笔记本|6,999.00|128 / 2|显示器|1,899.00|56 / 3|键盘|329.00|430 / 4|鼠标|159.00|1,205
- `table_03`：城市|人口|占比 / 北京|21,893,000|1.55% / 上海|24,870,000|1.76% / 广州|18,676,000|1.32% / 深圳|17,560,000|1.24%

</details>

<details>
<summary>低对比度</summary>

- `lowcontrast_01`：`系统设置中的索引根目录必须为绝对路径。` / `排除目录支持通配符，例如 build 与 node_modules。` / `保存后需要重新扫描才能生效。`
- `lowcontrast_02`：`通知中心会显示最近一次的扫描摘要。` / `失败文件按扩展名聚合，可下钻查看单个文件。` / `点击导出按钮生成 CSV 台账。` / `台账包含路径、失败原因与失败时间。`
- `lowcontrast_03`：`快捷键 Ctrl+Shift+F 打开全局搜索。` / `结果列表支持键盘上下选择。` / `按 Enter 打开文件所在位置。`

</details>

<details>
<summary>A4 扫描件</summary>

标题 `索引与检索系统验收说明`，四节（总则 / 验收范围 / 质量要求 / 记录与归档，正文见脚本 `Get-SampleSpecs` 的 `a4_scan_01`），落款 `编制：质量组    日期：2026 年 12 月 17 日`。

</details>

## 4. 指标口径（脚本实现，逐条可复算）

统一归一化 `norm(s)`：只去掉所有空白（空格、制表、换行、NBSP、全角空格）；**不折叠全角/半角标点、不折叠大小写**——「全半角标点正确」是 §4 的检查点之一。

| 指标 | 定义 | 汇总 |
| --- | --- | --- |
| 字符准确率 | `1 − Levenshtein(norm(ref), norm(hyp)) / len(norm(ref))`；`hyp` = Tesseract TSV 按 (block,par,line) 拼接的文本 | 类内 3 图均值 |
| 竖排阅读顺序正确率 | 列为阅读顺序（最右＝第 1 列）。第 i 列计「正确」当且仅当：① 该列字符在 `norm(hyp)` 中按序可找到（逐字 `IndexOf` 单调前进）；② i>0 时该列首字位置严格大于第 i−1 列首字位置 | `列正确数 / 4`，类内 3 图均值 |
| 表格单元格文本召回 | 单元格矩形 = 生成器的网格线坐标。取 bbox 中心落在该矩形内的全部 TSV 词，以空格拼接后 `norm`，与 `norm(期望单元格)` **完全相等**才计命中 | `命中数 / 53`（类内 3 图合计） |
| 表格相邻列粘连 | 任意 TSV 词的 x-range 同时越过某条**内部竖网格线** ≥3px（`left < gx−3` 且 `right > gx+3`）计 1 个粘连词 | 类内 3 图粘连词总数；判据要求 **= 0** |
| 低对比度召回 | 对每条期望行，取输出各行的最大字符相似度（`1 − Levenshtein/len`），≥ 0.8 记为召回 | 召回行数 / 期望行数，类内 3 图均值 |
| 1080p 单图 P50 延迟 | 仅 **1920×1080** 的 9 张图（中文截图 3 + 表格 3 + 低对比度 3）× `-Runs`（默认 3）= 27 次进程调用的墙钟（含进程启动）；线性插值 P50 | 每档一个 P50；与质量项一起构成 `pass` |
| 竖排（900×1200）/ A4（1654×2339）延迟 | 同上口径，单独桶报告，不混入 1080p P50 | 每档各一个 P50 |
| 峰值内存 | 进程存活期间每 10ms `Refresh()` 轮询 `PeakWorkingSet64` 取最大 | 每档全部运行的 MiB 最大值（逐图值也落在 JSON） |
| `confidence` 分布 | TSV `level=5` 且 `conf ≥ 0` 的词级置信度：逐图 mean / P10 / P50 / P90 / `<60` 占比 | 逐图写入 `spike-results.json`；`summary.md` 列 P50 |
| bbox 阅读顺序是否可直接使用 | 按 Tesseract 自身输出顺序，相邻两词的 `(top, left)` 非递减（`top` 增，或 `top` 相等且 `left` 不减）的邻对占比；1.0 = 无需重排即可直接用 | 逐图值 + 类均值 |

## 5. 阈值与判据（起点＝纸面目标，本票未取得实测校准）

起点逐字取自 `docs/ocr-engine-selection.md` §5，**均为纸面目标，本票未实测因此未校准**。
§5 原文的延迟句是「1080p 图片单张 P50 ≤2s（Apple Silicon）」——限定 Apple Silicon；本 spike 在 Windows 主机上沿用同一 2000 ms 数值仅作**纸面起点**，Windows 实测值不能反推 macOS。四项质量阈值 + 延迟阈值共同构成某档的 `pass`（`Get-TierVerdict`）；质量全达标但 P50 > 2000 ms 的档**不得**被选为达标档。

| 检查 | 起点阈值（纸面） | `fast` 实测 | `best` 实测 |
| --- | --- | --- | --- |
| 中文截图字符准确率 | ≥ 95% | 未出 | 未出 |
| 竖排阅读顺序正确率 | ≥ 80% | 未出 | 未出 |
| 表格单元格文本召回 | ≥ 90% **且** 粘连词数 = 0 | 未出 | 未出 |
| 低对比度召回 | ≥ 80% | 未出 | 未出 |
| 1080p 单图 P50 延迟 | ≤ 2000 ms（§5 原文限定 Apple Silicon；此处为 Windows 纸面起点；与四项质量阈值共同构成 `pass`） | 未出 | 未出 |
| 峰值内存 / confidence / bbox 顺序 | 记录项，无阈值 | 未出 | 未出 |
| A4 扫描件字符准确率 | 记录项（长文本回归观测） | 未出 | 未出 |

## 6. 预声明判决（供执行票自验）

规则在跑之前写死（`Get-TierVerdict` 判「档是否达标」，`Get-Decision` 判「验收口径」，均有自检真值表），判完不改。档位只有「已跑且每次调用 exit=0 且有词级 TSV 输出」才算**可判**；运行错误按未出处理，绝不当成质量未达标：

1. `fast` 可判且四项质量阈值（中文截图 / 竖排 / 表格含不粘连 / 低对比度）**且** 1080p P50 ≤ 2000 ms 全达标 → 验收口径定 **`tessdata_fast`** 档（fast 达标即定档，不要求 best 也跑过）；
2. `fast` 未达标 / 未出，**`tessdata_best`** 可判且质量阈值 + 延迟全达标 → 验收口径定 **`tessdata_best`** 档，并记模型体积代价（纸面：`chi_sim` best 13,077,423 B vs fast 2,469,156 B；三件套合计实测字节由脚本记录到 `spike-results.json`；fast 未出时记「fast 未出无基线」）；
3. **两档均可判且质量阈值均未达标** → 回 #318 定案改评第二引擎（Paddle，须先闭合许可）；
4. 未跑或运行错误（exit ≠ 0 / 空 TSV）的档位按 **未出 / 运行错误**，不参与判档；没有「已跑且达标」的档 → 判 **未出**，不定档、**不输出 escalate**（未出档位不得被当作「不达标」）；
5. 质量项全达标但延迟未过的档不算达标 → 判 **`pending_latency`（未定档）**，文本记「质量项达标但 1080p P50 未过 2000 ms」；spec 无「仅延迟未过」的换引擎分支，**不自动回 #318 改评**；另一档未出时同样 `pending_latency`，待补齐后重跑。

**当前判决：未出（未定档，阻塞 #323）。** `summary.md` / `spike-results.json` 生成后，把 §5 两张「实测」列与这里的判决填上，再把判决写进 #323 的验收节。

## 7. 运行与 Windows 交接 checklist

脚本放在本分支 `scripts/run-ocr-quality-spike.ps1`（合入后在 `main`）。需要用户在本机 Windows 执行：

### 7.1 准备（一次性，手工，脚本不会联网）

- [ ] 1. 更新到含本脚本的 checkout（`git log -1 -- scripts/run-ocr-quality-spike.ps1` 能看到本票提交）。
- [ ] 2. 准备官方 Windows 版 `tesseract.exe`（含它自带的 DLL），记下版本号；任选解压目录，例如 `C:\tesseract\tesseract.exe`。确认 `C:\tesseract\tesseract.exe --version` 有输出。
- [ ] 3. 准备两档模型目录（每档都要 `chi_sim.traineddata`、`chi_sim_vert.traineddata`、`eng.traineddata`）：
      `C:\tessdata\fast\`（来自 `tessdata_fast`）与 `C:\tessdata\best\`（来自 `tessdata_best`）。
      **模型由用户手工放置**；插件随包只带 fast（#318 定案 1），best 只为对拍。

### 7.2 执行（PowerShell，仓库根目录）

```powershell
# A. 先只看样本：生成 13 张 PNG + manifest，人工目检（豆腐块 / 裁切 / 竖排列序 / 表格文字压线）
powershell -ExecutionPolicy Bypass -File scripts\run-ocr-quality-spike.ps1 -GenerateOnly
# 打开 D:\tmp\rstxt-ocr-samples\{zh_screenshot,vertical,table,lowcontrast,a4_scan}\*.png 看一遍

# B. 自检（不需 tesseract，期望最后一行 SELFTEST RESULT: PASS）
powershell -ExecutionPolicy Bypass -File scripts\run-ocr-quality-spike.ps1 -SelfTest

# C. 正式对拍（默认 OutDir = D:\tmp\rstxt-ocr-samples）
powershell -ExecutionPolicy Bypass -File scripts\run-ocr-quality-spike.ps1 `
  -OutDir       "D:\tmp\rstxt-ocr-samples" `
  -TesseractExe "C:\tesseract\tesseract.exe" `
  -TessdataFast "C:\tessdata\fast" `
  -TessdataBest "C:\tessdata\best"
```

- [ ] 4. 跑完 A/B/C 三步，记下 C 的退出码（0 才算跑完）。
- [ ] 5. 回传产物（缺一不可）：`D:\tmp\rstxt-ocr-samples\summary.md`、`spike-results.json`、`spike.log`（可选 `manifest.json`）。把 `summary.md` 贴回 #322 即可落盘 §5/§6。
- [ ] 6. 可选补测真实材料：把真实截图/扫描件放进 `D:\tmp\rstxt-ocr-extra\`，每张 `<name>.png` 配一份同名 `<name>.txt`（UTF-8，一行对应一条视觉行的人工 ground truth），重跑 C 时加 `-ExtraDir "D:\tmp\rstxt-ocr-extra"`。它们作为 `extra` 类单独报告（字符准确率 + 行召回），**不进四项闸**（竖排/表格结构指标需要生成器几何）。
- [ ] 7. 若 C 的 `summary.md` 判决行是 `escalate`（两档均已实跑且均未达标）：保留 `summary.md` 并在 #318 开评论触发「改评第二引擎」分支，不要在本票内换引擎。若判决是 `未出`：按文本提示的缺档补齐后重跑，不要当已定档。

## 8. 局限与边界备注

- **合成渲染，非实拍**：样本是白底干净渲染，无 JPEG 压缩、无抗锯齿噪声、无扫描倾斜/阴影/折痕、无缩放失真。绝对准确率是**乐观上界**；`fast` vs `best` 的相对比较仍有效（同引擎、同样本、同命令）。纸面阈值的最终校准应在 #323 手测阶段用真实中文截图 + 扫描 PDF 复核，并把结果补回本文件。
- 竖排为逐字直立排布（等价 `writing-mode: vertical-rl; text-orientation: upright`），单一 CJK 字体（`Microsoft YaHei`，缺失时回退 `SimSun`/`SimHei`）；不覆盖竖排标点旋转形态的全部变体。
- 表格为 2px 纯黑网格 + 22px 文字，不含斑马纹/彩色表头/合并单元格。
- 延迟按 Tesseract **CLI 进程**墙钟测量（含进程启动）。若 #323 的插件改为直接链接 `libtesseract`，需从 P50 中扣除进程启动开销再对比 2000ms 阈值。
- `confidence` 是 Tesseract TSV 词级置信度（0–100 量纲），只用于观测分布，不跨引擎比较。
- 竖排阅读顺序与表格召回依赖固定的生成器几何；这正是它们不进 `-ExtraDir` 的原因。
- 本文件不含任何实测数字；§3 的尺寸/字节与 §2 的自检结果是唯一 [实测] 项。
- AGENTS.md 的非 UI 变更 trigger：本票没有运行期代码落地，未改 `docs/manual-test-checklist.md`；#323 落地时按其验收节补 checkbox（离线安装、零下载、`vcomp140.dll`/VC++ 运行库、`--tessdata-dir` 语义、失败台账可读）。

## 9. 复现与落盘命令（本票自检，2026-12-17）

```powershell
# 在 Windows PowerShell 5.1 下（经 /mnt/c 互操作执行）
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\run-ocr-quality-spike.ps1 -SelfTest
# -> 63 checks ok, SELFTEST RESULT: PASS, exit 0

powershell -NoProfile -ExecutionPolicy Bypass -File scripts\run-ocr-quality-spike.ps1 -GenerateOnly
# -> 13 PNG + manifest.json, exit 0
# -ExtraDir <dir> 时 -> 14 samples, manifest.json 18,469 B, exit 0

powershell -NoProfile -ExecutionPolicy Bypass -File scripts\run-ocr-quality-spike.ps1
# -> exit 1, "TesseractExe is required ... Nothing was measured."
```
