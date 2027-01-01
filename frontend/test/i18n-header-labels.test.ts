import { test } from "node:test";
import assert from "node:assert/strict";
import { COL_LABEL_SELECTORS, updateColLabels } from "../src/i18n.ts";

/** 极简 DOM 桩：给 header cell 设置 textContent 会像真实 DOM 一样清空子节点。 */
class FakeEl {
  textContent = "";
  children: FakeEl[] = [];
  cls: string;
  constructor(cls: string) {
    this.cls = cls;
  }
}

function fakeHeader() {
  const cells = new Map<string, FakeEl>();
  const labels = new Map<string, FakeEl>();
  const lookup = new Map<string, FakeEl>();
  for (const { selector } of COL_LABEL_SELECTORS) {
    const key = selector.match(/\.col-(\w+)/)?.[1] ?? "";
    const cell = new FakeEl("col-" + key);
    const label = new FakeEl("col-label");
    const resizer = new FakeEl("col-resizer");
    cell.children.push(label, resizer);
    Object.defineProperty(cell, "textContent", {
      get: () => cell.children.map((c) => c.textContent).join(""),
      set: (v: string) => {
        cell.children.length = 0;
        label.textContent = v;
      },
    });
    cells.set(selector, cell);
    labels.set(selector, label);
    lookup.set(selector, label);
    lookup.set(`#table-head .col-${key}`, cell);
  }
  return {
    cells,
    labels,
    querySelector(sel: string): FakeEl | null {
      return lookup.get(sel) ?? null;
    },
  };
}

test("applyStaticText 的表头选择器只更新 .col-label，不抹掉 .col-resizer", () => {
  assert.equal(COL_LABEL_SELECTORS.length, 5);
  for (const { selector } of COL_LABEL_SELECTORS) {
    assert.match(selector, /\.col-label$/);
    assert.doesNotMatch(selector, /\s\.col-(name|dir|type|mtime|size)$/);
  }
  const root = fakeHeader();
  const labels: Record<string, string> = {
    colName: "名称",
    colDir: "目录",
    colType: "类型",
    colMtime: "修改时间",
    colSize: "大小",
  };
  updateColLabels(root as unknown as Document, (k) => labels[k]);
  for (const { selector } of COL_LABEL_SELECTORS) {
    const cell = root.cells.get(selector)!;
    const label = root.labels.get(selector)!;
    assert.ok(cell.children.includes(label), `${selector} 的 .col-label 仍在`);
    assert.ok(
      cell.children.some((c) => c.cls === "col-resizer"),
      `${selector} 所在表头单元格的 .col-resizer 未被抹掉`,
    );
  }
  assert.equal(root.labels.get(COL_LABEL_SELECTORS[0].selector)!.textContent, "名称");
});
