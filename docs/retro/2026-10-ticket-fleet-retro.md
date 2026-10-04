# 2026-10 rsTxtSearcher wayfinder ticket-fleet retrospective

Session: 2026-10, wayfinder map #25, repo `innerseacn/rsTxtSearcher`.

## 1. 空 prompt worktree 静默成功（Automated checks · 高）

- **现象**：`orca worktree create ... --prompt ""` 成功创建 worktree + pi 会话，但输入框是空的，会话安静冷启动、永远不跑。Agent 花了 20+ 条消息才注意到。
- **根因**：没有 guardrail 在 prompt 发送前或发送后校验「任务书非空」。
- **建议**：给 `orca worktree create` / `terminal send` 加非空校验（prompt < 10 字符视为可疑），或在自动化里加「终端反馈回读」步骤（context % 在 10 秒内必须增长，否则告警）。

## 2. 地图状态是未结构化的 issue body（Automated checks · 高）

- **现象**：wayfinder map（#25）的「Decisions so far」段落是裸 markdown，通过 `gh issue edit --body-file` 反复覆写。格式漂移至少发生一次（相邻 hunk 合并冲突、手工修、再写回）。
- **根因**：没有 schema / lint / dry-run。
- **建议**：给 map body 加一个极小的 validator（正则检查 `## Decisions so far` 段落存在、每行 `- <date> ... #<n>` 格式），在 `gh issue edit` 前跑一遍，fail 就停。

## 3. 全局 AGENTS.md 与 repo AGENTS.md 范围溢出（Global AGENTS.md · 高）

- **现象**：本 session 在 `/Users/innersea/.pi/agent/AGENTS.md` 新增了「Orca 终端会话派单注意事项」— 内容是 rsTxtSearcher 项目里踩的坑，但写进了**全局**文件。Repo 的 `AGENTS.md` 里有「全局 Agent 说明」字样，反过来污染了 repo 级文件。
- **根因**：scope 边界不清晰。
- **建议**：
  - 项目特定教训 → 写进 repo 的 `AGENTS.md`（project-specific，跟随 repo）。
  - 跨项目教训（如 `acp_delegate` 那三条来自 castBurn）→ 写进全局。
  - 全局文件加一句 scope 声明：「以下规则适用于所有项目；项目特定的写在各自 repo 的 AGENTS.md。」

## 4. `sed` 做 prompt 模板是未编码的 banned pattern（Coding standards · 中）

- **现象**：`sed 's/{TITLE}/.../'` 遇标题里的 `/` 输出空串，触发 silent failure（空 prompt 创建成功）。
- **根因**：规则只存在于对话历史，没有落成 repo 级机械约束。
- **建议**：在 repo `AGENTS.md` 或 `CODING_STANDARDS.md` 加一条机械规则：「**所有 agent prompt 必须用 python 生成；sed/shell 模板禁止用于 prompt。**」这是一个固定句法模式，可以直接用 deterministic check（e.g., 一个 pre-commit hook 扫描 `sed ... --prompt` / `sed ... send --text` 组合）。

## 5. 测试计数漂移无人察觉（Automated checks · 中）

- **现象**：cargo test 从 123 → 163 增量跑了三批合入，期间没有任何自动检查提醒「测试数量变了」。
- **根因**：闸门是 ad-hoc 复验，不是 CI/merge hook。
- **建议**：在 CI 或本地 pre-push hook 里加一个「tests count 稳定」检查（存 baseline，diff > 0 时告警但不阻断——允许真实增量，但要求显式更新 baseline）。

## 6. map 更新循环重复读+写（Tool economy · 中）

- **现象**：单轮里 `gh issue view 25 --json body` + `gh issue edit 25 --body-file` 跑了 4 次。
- **根因**：每次只追加一行决策就重写整个 body。
- **建议**：攒一轮所有决策，最后统一读一次 → 写一次。或者加一个 wrapper 脚本 `map-append.sh <decision-line>` 在内部做 read-merge-write 原子操作。

## 7. `gh issue edit --json` 误用（Coding standards · 低）

- **现象**：`gh issue edit --json ...` 失败（edit 不支持 `--json`，只有 `view` 支持）。
- **建议**：在 repo AGENTS.md 的 gh 片段里加一行：「`gh issue edit` 只接受 `--body-file` / `--title` / `--add-assignee` 等操作标志，不接受 `--json`。」

## 8. 手动测试清单路径隐藏（Navigation · 低）

- **现象**：`docs/manual-test-checklist.md` 被 AGENTS.md 点名，但 session 里读它要绕两次（AGENTS.md → 相对路径 → read）。
- **建议**：在 ticket-fleet skill 的 brief template 里直接内联 checklist 路径，或者在 AGENTS.md 的 pointer 里加触发词：「任何需要 hands-on testing 的变更 → `docs/manual-test-checklist.md` 加 checkbox」。

## 9. 会话状态探测依赖 ad-hoc terminal read（Information access · 低）

- **现象**：判断一个 pi 会话是否卡住 = `orca terminal list` + 读状态栏文本 + 看上下文百分比。没有结构化状态 API。
- **建议**：如果 Orca CLI 支持，优先用状态化命令（如 `orca terminal status <id>`）而不是读 UI 文本；如果暂时没有，把这个探测模式写进全局 AGENTS.md 的「Orca 终端会话派单注意事项」里，作为标准诊断流程。

## 10. Claim 规则 buried（Navigation · 低）

- **现象**：用户问「认领 = 评论 issue 吗？」— 说明 wayfinder skill 里 claim 规则不够前置。
- **建议**：在 ticket-fleet skill 的 **第一段**（description）里加一句：「Claim = assignee（`gh issue edit N --add-assignee @me`），不是 comment。Comment = resolution 答案。」符合 writing-for-agents 的「front-load the leading word」原则。

Retro applied: e143e632 2026-10-04 #1,#3,#4 (高优先级：空 prompt 校验 scripts/check-prompt.py + 发送后回读 / AGENTS.md 范围分层（Orca 派单教训 全局→repo，全局加 scope 声明）/ sed prompt 模板机械禁令)；#2,#5-#10 中/低优先级只记录不改。

Retro applied: c45c8ac2 2026-10-04 #2,#5,#6,#7,#8,#9,#10 (map validator + append 工具 scripts/wayfinder-map.py / 测试数 baseline 208 warn-only + CI 步骤 / gh issue edit 无 --json 注记 / 手测清单触发词内联 / orca 结构化状态探测流程 / ticket-fleet description 前置认领规则——skill 两文件为本机改动)。此行取代上一行的「#2,#5-#10 只记录不改」。
