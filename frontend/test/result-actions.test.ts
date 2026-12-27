import { test } from "node:test";
import assert from "node:assert/strict";

import { setLang } from "../src/i18n.ts";
import {
  resultActionColumn,
  resultActionErrorText,
  resultActionFor,
  resultActionTitle,
} from "../src/result-actions.ts";

test("delegated action attribute maps only to the two known actions and their cells", () => {
  assert.equal(resultActionFor("openFile"), "openFile");
  assert.equal(resultActionFor("revealDir"), "revealDir");
  assert.equal(resultActionFor(undefined), null);
  assert.equal(resultActionFor(""), null);
  assert.equal(resultActionFor("delete"), null);
  assert.equal(resultActionColumn("openFile"), "col-name");
  assert.equal(resultActionColumn("revealDir"), "col-dir");
});

test("titles reuse existing i18n keys and errors include the raw failure", () => {
  const prevDoc = (globalThis as { document?: unknown }).document;
  (globalThis as { document?: unknown }).document = { documentElement: { lang: "" } };
  try {
    setLang("zh");
    assert.equal(resultActionTitle("openFile"), "打开文件");
    assert.equal(resultActionTitle("revealDir"), "打开所在目录");
    assert.equal(resultActionErrorText("openFile", "gone"), "打开失败：\"gone\"");
    assert.equal(resultActionErrorText("revealDir", { code: 2 }), "定位失败：{\"code\":2}");
    setLang("en");
    assert.equal(resultActionTitle("openFile"), "Open file");
    assert.equal(resultActionTitle("revealDir"), "Open containing folder");
    assert.equal(resultActionErrorText("openFile", "gone"), "Open failed: \"gone\"");
    assert.equal(resultActionErrorText("revealDir", "denied"), "Reveal failed: \"denied\"");
  } finally {
    setLang("zh");
    if (prevDoc === undefined) delete (globalThis as { document?: unknown }).document;
    else (globalThis as { document?: unknown }).document = prevDoc;
  }
});
