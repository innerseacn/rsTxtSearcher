/** #290: 前端分阶段埋点的输出格式与默认开关回归。 */
import { test } from "node:test";
import assert from "node:assert/strict";
import { floorProbeFirst, formatProfileLine, profileLog, resetProfileGateForTest, runFloorProbe, searchProfileOn } from "../src/search-profile.ts";

test("formatProfileLine 带阶段名、微秒数与可选明细", () => {
  assert.equal(formatProfileLine("submit_to_ipc", 1234), "[search-profile] submit_to_ipc=1234us");
  assert.equal(
    formatProfileLine("render_all", 7, " rows=20"),
    "[search-profile] render_all=7us rows=20",
  );
});

test("#295 新阶段名沿用既有行格式", () => {
  for (const stage of ["dispatch", "ipc_roundtrip", "ipc_floor"]) {
    assert.equal(formatProfileLine(stage, 7), "[search-profile] " + stage + "=7us");
  }
});

test("#295 运输地板探针前后交替采样", () => {
  assert.equal(floorProbeFirst(1), true);
  assert.equal(floorProbeFirst(2), false);
  assert.equal(floorProbeFirst(3), true);
  assert.equal(floorProbeFirst(4), false);
});

test("#295 ping reject 被探针吞掉，绝不进入结果态路径", async () => {
  let reached = 0;
  await runFloorProbe(
    () => Promise.reject(new Error("ipc down")),
    () => { reached++; },
  );
  assert.equal(reached, 0, "rejected ping must not reach the success/log path");
  await runFloorProbe(() => Promise.resolve("pong"), () => { reached++; });
  assert.equal(reached, 1, "a successful ping still logs exactly once");
});

test("无 flag 时默认关闭（node 环境无 window/localStorage）", () => {
  resetProfileGateForTest();
  assert.equal(searchProfileOn(), false);
});

test("?profile=1 打开 gate 后 profileLog 真的输出 console 行", () => {
  const g = globalThis as Record<string, unknown>;
  g.window = { location: { search: "?profile=1" } };
  resetProfileGateForTest();
  assert.equal(searchProfileOn(), true);
  const lines: string[] = [];
  const original = console.info;
  console.info = (line: string) => { lines.push(line); };
  try {
    const t = performance.now();
    profileLog("submit_to_ipc", t, " hits=20 total=30");
    profileLog("project_and_patch", t);
    profileLog("render_all", t);
  } finally {
    console.info = original;
    delete g.window;
  }
  assert.equal(lines.length, 3);
  assert.match(lines[0], /^\[search-profile\] submit_to_ipc=\d+us hits=20 total=30$/);
  assert.match(lines[1], /^\[search-profile\] project_and_patch=\d+us$/);
  assert.match(lines[2], /^\[search-profile\] render_all=\d+us$/);
});
