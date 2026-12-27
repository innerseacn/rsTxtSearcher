/**
 * #347 review-fix contract: the persisted pending-reextract flag drives the
 * banner / button on every settings open, but the *navigation focus* jump to
 * the Plugins section belongs to the save action only.
 *
 * SettingsPanel.vue is a Vue SFC (Node --test cannot import it directly), so
 * this pins the two function bodies structurally instead of duplicating their
 * logic in an oracle.
 */
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const src = readFileSync(
  join(dirname(fileURLToPath(import.meta.url)), "../src/components/SettingsPanel.vue"),
  "utf8",
);

function fnBody(header: string): string {
  const start = src.indexOf(header);
  assert.ok(start >= 0, "missing function: " + header);
  const paren = src.indexOf(")", start + header.length);
  assert.ok(paren >= 0, "missing parameter list: " + header);
  const open = src.indexOf("{", paren + 1);
  assert.ok(open >= 0, "missing body: " + header);
  let depth = 0;
  for (let i = open; i < src.length; i++) {
    const ch = src[i];
    if (ch === "{") depth++;
    else if (ch === "}") {
      depth--;
      if (depth === 0) return src.slice(open + 1, i);
    }
  }
  assert.fail("unbalanced braces: " + header);
}

test("pending banner is driven by the persisted backend flag, not a transient save id", () => {
  assert.match(src, /v-if="p\.enabled && p\.pendingReextract"/);
  assert.match(fnBody("async function load("), /pendingReextract: p\.pending_reextract/);
  assert.match(fnBody("async function onReindexClick("), /p\.pendingReextract = found\.pending_reextract/);
});

test("only a save focuses the Plugins section; reopening settings keeps the default section", () => {
  const load = fnBody("async function load(");
  const save = fnBody("async function onSaveClick");
  assert.match(load, /activeToc\.value = "sec-roots"/);
  assert.match(
    load,
    /if \(opts\?\.focusPlugins && pluginForms\.value\.some\([\s\S]{0,160}pendingReextract[\s\S]{0,40}\)\)[\s\S]{0,80}openSections\["sec-plugins"\] = true/,
    "load() must gate the plugins focus jump on the save trigger",
  );
  assert.match(save, /await load\(\{ saved: true, plan, focusPlugins: true \}\)/);
});
