import { test } from "node:test";
import assert from "node:assert/strict";
import {
  RESULT_CELL_TOOLTIP_DELAY_MS,
  placeTooltip,
  resultCellTooltip,
  resultDirText,
} from "../src/cell-tooltip.ts";

test("resultDirText 只返回父目录，不包含文件名", () => {
  assert.equal(resultDirText("/data/docs/a.txt"), "/data/docs");
  assert.equal(resultDirText("D:\\资料\\2026\\a.xlsx"), "D:\\资料\\2026");
  assert.equal(resultDirText("C:/资料/a.txt"), "C:/资料");
  assert.equal(resultDirText("\\\\server\\share\\dir\\a.txt"), "\\\\server\\share\\dir");
  assert.equal(resultDirText("/a.txt"), "/");
  assert.equal(resultDirText("C:\\a.txt"), "C:\\");
  assert.equal(resultDirText("docs\\a.txt"), "docs");
  assert.equal(resultDirText("a.txt"), "");
});

test("resultCellTooltip 按列区分：名称列只给文件名，目录列只给目录", () => {
  const hit = { name: "a.xlsx", path: "D:\\资料\\2026\\a.xlsx" };
  assert.equal(resultCellTooltip(hit, "name"), "a.xlsx");
  assert.equal(resultCellTooltip(hit, "dir"), "D:\\资料\\2026");
  assert.ok(!resultCellTooltip(hit, "dir").includes("a.xlsx"));
  assert.equal(resultCellTooltip({ name: "a.txt", path: "/a.txt" }, "dir"), "/");
});

test("结果表悬停提示延迟明显短于系统原生 title", () => {
  assert.ok(RESULT_CELL_TOOLTIP_DELAY_MS >= 150);
  assert.ok(RESULT_CELL_TOOLTIP_DELAY_MS <= 300);
});

test("placeTooltip 默认在指针右下方，越界翻边并钳制视口", () => {
  assert.deepEqual(placeTooltip(100, 100, 200, 40, 800, 600), { left: 112, top: 116 });
  // 右边界翻转：600 + 12 + 200 > 800 - 8
  assert.deepEqual(placeTooltip(600, 100, 200, 40, 800, 600), { left: 388, top: 116 });
  // 下边界翻转：580 + 16 + 40 > 600 - 8
  assert.deepEqual(placeTooltip(100, 580, 100, 40, 800, 600), { left: 112, top: 524 });
  // 放不下时钳制到安全边距
  assert.deepEqual(placeTooltip(10, 10, 500, 40, 300, 200), { left: 8, top: 26 });
});
