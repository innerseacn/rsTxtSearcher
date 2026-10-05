#!/usr/bin/env python3
"""Generate dispatch briefs for the 8 automation-test tickets (#60-#67).

Never use sed/awk for prompt generation (retro #4: `/` in titles breaks sed and
yields empty string -> `--prompt ""` creates a silent cold-start session).
Generated with python only, then validated by scripts/check-prompt.py.
"""
import pathlib

TEMPLATE = """你是 {repo} 仓库的执行会话，负责 GitHub 票 #{num}「{title}」（repo {owner}/{repo}，Part of #25，地图 = issue #25）。分支已由派单创建好（`{branch}`），**不要新建别的分支，也不要切分支**。

第一步（本会话第一个写操作）：认领 —— `gh issue edit {num} --add-assignee @me`。

背景：这是「把手测项转成自动化测试」系列票之一（共 8 张，#60–#67）。目标是把 docs/manual-test-checklist.md 里原本只靠手测验证的行为，落成 cargo 集成测试，让对应手测项可以从清单里划掉或收窄到纯 UI 部分。

流程：
1. 读仓库根 AGENTS.md（环境/离线规则/闸门/仓库约定）、docs/manual-test-checklist.md、本票全文（`gh issue view {num}`）。
2. 按票面 Done when 实现测试。{special}
3. 验收（三闸，必须记退出码）：`cargo test --offline`、`cargo clippy --offline --all-targets -- -D warnings`、`npm run build` 全绿；{extra}
4. 关票：`gh issue comment {num}` 贴执行记录（新增测试路径 + 闸门输出摘要 + 逐条 Done when 核对）→ `gh issue close {num}`。
   **关票前必须自检落盘**：`git status --short` 为空（含未跟踪新文件）且 `git log main..HEAD --oneline` 能看到你的提交。
5. map #25 正文追加一行：用 `python3 scripts/wayfinder-map.py append --issue 25 --line "…"`（单轮 read→merge→validate→write，校验不过自动停写；先用 `--dry-run` 预览）。这行要说明「哪些手测项现在由哪条自动化测试覆盖」。
6. 更新 docs/manual-test-checklist.md：把你这张票覆盖的手测条目改写成「已由 cargo 测试覆盖：<测试名>」，纯 UI 部分保留待手测。commit 这份改动。
7. 向用户汇报：哪些手测项现在不再需要手测、还剩什么没自动化。

约束：
- 不 push；cargo 一律 `--offline`（crates 已 vendor 到 `vendor/`，`.cargo/config.toml` 已替换 crates-io）。
- 本票只加测试，**不改现有实现逻辑**。如果发现现有实现真的与手测期望不符，不要顺手改实现——停下，在 issue 评论里报告该分歧，另开 bug 票。
- 测试禁止碰真实 `~/.rstxt/`，一律用临时目录（`RSTXT_HOME` 环境变量或 `tempfile`）。
- 生成器/脚本只放 `scripts/`，**不要**放进 `fixtures/corpus/`（会被索引污染自己的搜索结果）。
- 不要合并进 main（协调会话做合并）。

报告口径：完成信号 = worktree id + agent handle + 回执 accepted:true；不等待对方干完。
"""

TICKETS = [
    dict(num=60, branch="innerseacn/t60-sort-pushdown", title="自动化测试：排序下推全结果集（#36）",
         special="本票专项：`crates/core` 搜索/排序层。构造 >2000 命中文档验证排序作用于全结果集（不是当前页）；默认序 = score 主 + mtime 次。",
         extra="`cargo test --offline -p rstxt-core sort` 能单独跑出这些测试。"),
    dict(num=61, branch="innerseacn/t61-data-dir-relocation", title="自动化测试：数据目录改址指针链（#37）",
         special="本票专项：`crates/service` 的数据目录解析。**禁止**碰真实 `~/.rstxt/`（必须用 `RSTXT_HOME` 指向临时目录）。验证 current/previous 指针槽位、坏指针回退 + `logs/data-dir.log` 记录、旧目录不被自动删除、重启重建可搜。",
         extra="`cargo test --offline -p rstxt-service` 全绿。"),
    dict(num=62, branch="innerseacn/t62-pdf-no-trunc-failure-visible", title="自动化测试：PDF 去截断 + 失败可见（#51）",
         special="本票专项：大 PDF 用 `python3 scripts/generate-pdf-fixtures.py --stress <临时目录> --pages 1000` 生成（生成器留在 `scripts/`，**不要**挪进语料目录）。断言大文件**末尾**标记可搜（不被截断）、坏 PDF 走失败上报（`files_failed` 计数 / `logs/scan-failures.log` / meta.db `status=failed`）而非静默丢弃。改 CJK 抽取必须对拍 poppler `pdftotext`。",
         extra="`cargo test --offline` 全绿。"),
    dict(num=63, branch="innerseacn/t63-csv-tsv-indexing", title="自动化测试：csv/tsv 进索引 + GBK 解码（#53）",
         special="本票专项：`rstxt-parsers` + `rstxt-core`。覆盖 UTF-8 csv、**GBK** csv（无乱码、可搜）、tsv、xlsx、无扩展名文件不进索引（`other` → 无抽取路径）。用临时扫描根。",
         extra="`cargo test --offline` 全绿。"),
    dict(num=64, branch="innerseacn/t64-preview-highlight-semantics", title="自动化测试：预览高亮语义（#38）",
         special="本票专项：**只测后端 highlight terms 集合**，不测前端 `<mark>` DOM 渲染（那是 UI 层，留在手测清单）。覆盖精准/模糊/语法三模式差异：语法模式操作符不高亮、引号短语整体、模糊 n-gram。",
         extra="`cargo test --offline -p rstxt-core` 全绿。"),
    dict(num=65, branch="innerseacn/t65-preview-misc-fixes", title="自动化测试：预览杂项修复（#39）",
         special="本票专项：**只测后端返回的截断标志与文案**，不测前端渲染。覆盖 >50KB 文件 `previewTruncated=true`、不可读/空文件返回「无法读取文件内容」而非「无结果」。",
         extra="`cargo test --offline -p rstxt-core` 全绿。"),
    dict(num=66, branch="innerseacn/t66-syntax-mode-finalization", title="自动化测试：语法模式定型（#48）",
         special="本票专项：**只测查询解析器**，不测前端反馈行渲染 / 正则按钮 disabled（留手测）。覆盖全角 `&&`/`||`/`！` 等价半角、未闭合引号返回 `parse:unterminated_quote` 等可映射的错误 code、正则模式占位护栏。",
         extra="`cargo test --offline -p rstxt-core` 全绿。"),
    dict(num=67, branch="innerseacn/t67-filter-settings", title="自动化测试：过滤与设置（#34）",
         special="本票专项：**只测后端过滤逻辑**。「跟随系统」主题 CSS 实时跟随是 UI 层，不测（留手测）。覆盖 4 档时间过滤按**本地时区**切日界、skip_hidden 关闭后 `.dotfile` 从结果消失且重扫一致。",
         extra="`cargo test --offline` 全绿。"),
]

out = pathlib.Path("/tmp/rstxt-briefs")
out.mkdir(exist_ok=True)
for t in TICKETS:
    text = TEMPLATE.format(repo="rsTxtSearcher", owner="innerseacn", **t)
    p = out / f"brief{t['num']}.txt"
    p.write_text(text, encoding="utf-8")
    print(f"{p}  {len(text)} chars")