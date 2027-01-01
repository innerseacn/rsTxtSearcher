import { test } from "node:test";
import assert from "node:assert/strict";
import { COL_LABEL_SELECTORS, applyStaticText, setLang } from "../src/i18n.ts";

/** 极简 DOM 桩：给 header cell 设置 textContent 会像真实 DOM 一样清空子节点。 */
class FakeEl {
  textContent = "";
  children: FakeEl[] = [];
  cls: string;
  constructor(cls: string) {
    this.cls = cls;
  }
}

function fakeDocument() {
  const cells = new Map<string, FakeEl>();
  const labels = new Map<string, FakeEl>();
  const lookup = new Map<string, FakeEl>();
  for (const { selector } of COL_LABEL_SELECTORS) {
    const key = selector.match(/\.col-(\w+)/)?.[1] ?? "";
    const cell = new FakeEl("col-" + key);
    const label = new FakeEl("col-label");
    const resizer = new FakeEl("col-resizer");
    cell.children.push(label, resizer);
    let rawText = "";
    Object.defineProperty(cell, "textContent", {
      get: () => rawText || cell.children.map((c) => c.textContent).join(""),
      set: (v: string) => {
        cell.children.length = 0;
        rawText = v;
      },
    });
    cells.set(selector, cell);
    labels.set(selector, label);
    lookup.set(selector, label);
    // 旧 applyStaticText 用裸 .col-name 选择器：若回归，会命中 cell 并抹掉 resizer
    lookup.set(`#table-head .col-${key}`, cell);
    lookup.set(`.col-${key}`, cell);
  }
  return {
    documentElement: { lang: "" },
    cells,
    labels,
    getElementById(_id: string): FakeEl | null {
      return null;
    },
    querySelector(sel: string): FakeEl | null {
      return lookup.get(sel) ?? null;
    },
  };
}

test("applyStaticText 更新 5 列 .col-label 文案且不抹掉 .col-resizer", () => {
  const prevDoc = (globalThis as { document?: unknown }).document;
  (globalThis as { document?: unknown }).document = fakeDocument();
  try {
    setLang("zh");
    applyStaticText();
    const doc = (globalThis as { document: ReturnType<typeof fakeDocument> }).document;
    const expected: Record<string, string> = {
      colName: "名称",
      colDir: "目录",
      colType: "类型",
      colMtime: "修改时间",
      colSize: "大小",
    };
    for (const { selector, key } of COL_LABEL_SELECTORS) {
      const cell = doc.cells.get(selector)!;
      const label = doc.labels.get(selector)!;
      assert.equal(label.textContent, expected[key]);
      assert.ok(cell.children.includes(label), `${selector} 的 .col-label 仍在`);
      assert.ok(
        cell.children.some((c) => c.cls === "col-resizer"),
        `${selector} 所在表头单元格的 .col-resizer 未被抹掉`,
      );
    }
    setLang("en");
    applyStaticText();
    assert.equal(doc.labels.get(COL_LABEL_SELECTORS[0].selector)!.textContent, "Name");
    assert.ok(
      doc.cells.get(COL_LABEL_SELECTORS[0].selector)!.children.some((c) => c.cls === "col-resizer"),
      "切换语言后 .col-resizer 仍在",
    );
  } finally {
    setLang("zh");
    if (prevDoc === undefined) delete (globalThis as { document?: unknown }).document;
    else (globalThis as { document?: unknown }).document = prevDoc;
  }
});
