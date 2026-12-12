/** Plan-contract tests (decision #304, exec #310).
 *
 * `fixtures/config/transition-vectors.json` is now replayed by the Rust side
 * alone — that is the one implementation of the consequence rule. This suite
 * checks only the front-end consumer of the *executed* plan: the wire names it
 * reads, the fixture's coverage, and that the saved notice is picked from that
 * plan rather than re-derived from the form values.
 */
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

import {
  savedTipKey,
  type ConfigEffect,
  type ConsequencePlan,
} from "../src/config-transition.ts";

interface TransitionCase {
  id: string;
  command: string;
  expect: ConfigEffect[];
  expect_windows?: ConfigEffect[];
  note?: string;
}

interface VectorTable {
  transitions: TransitionCase[];
}

const root = join(dirname(fileURLToPath(import.meta.url)), "../..");
const table = JSON.parse(
  readFileSync(join(root, "fixtures/config/transition-vectors.json"), "utf8"),
) as VectorTable;

const ALL_EFFECTS: ConfigEffect[] = [
  "save",
  "hotkey_rebind",
  "context_menu",
  "tray_relabel",
  "service_restart",
  "watcher_flip",
  "local_index_restart_prompt",
  "app_restart",
];

/** A plan as the backend returns it: ordered wire names, each with its source. */
function planFrom(effects: ConfigEffect[]): ConsequencePlan {
  return { effects: effects.map((effect) => ({ effect, source: "config diff" })) };
}

function vector(id: string): TransitionCase {
  const found = table.transitions.find((c) => c.id === id);
  assert.ok(found, "fixture is missing vector " + id);
  return found;
}

test("vector wire names and coverage stay owned by the plan", () => {
  const seen = new Set<ConfigEffect>();
  assert.ok(table.transitions.length > 0, "vector table must not be empty");
  for (const c of table.transitions) {
    for (const effect of [...c.expect, ...(c.expect_windows ?? [])]) {
      assert.ok(
        ALL_EFFECTS.includes(effect),
        c.id + ": unknown effect wire name " + effect,
      );
      seen.add(effect);
    }
  }
  for (const effect of ALL_EFFECTS) {
    assert.ok(seen.has(effect), "vector table has no row producing " + effect);
  }
});

test("notice comes from the executed plan, with no local re-derivation", () => {
  // Highest-priority notice wins, then the service rebuild, else plain saved.
  assert.equal(
    savedTipKey(planFrom(["local_index_restart_prompt", "service_restart", "save"])),
    "localIndexSavedRestart",
  );
  assert.equal(savedTipKey(planFrom(["service_restart", "save"])), "savedServiceRestart");
  assert.equal(savedTipKey(planFrom(["save"])), "savedTip");
  // Effects that are not notice-bearing still execute; they leave the plain saved tip.
  assert.equal(
    savedTipKey(planFrom(["hotkey_rebind", "context_menu", "save", "tray_relabel"])),
    "savedTip",
  );
  // ADR sources ride in the plan; notice selection does not depend on them.
  assert.equal(
    savedTipKey({ effects: [{ effect: "app_restart", source: "ADR-0002" }] }),
    "savedTip",
  );
  assert.equal(savedTipKey(undefined), "savedTip");
});

test("each vector's notice is read from its own effects", () => {
  assert.equal(
    savedTipKey(planFrom(vector("config-set-noop").expect)),
    "savedTip",
  );
  assert.equal(
    savedTipKey(planFrom(vector("config-set-scan-root").expect)),
    "savedServiceRestart",
  );
  assert.equal(
    savedTipKey(planFrom(vector("config-set-local-index-on").expect)),
    "localIndexSavedRestart",
  );
  assert.equal(
    savedTipKey(planFrom(vector("config-set-everything").expect)),
    "localIndexSavedRestart",
  );
  // A respelled root produced no restart effect — the plan carries no notice.
  assert.equal(
    savedTipKey(planFrom(vector("config-set-local-index-respelling").expect)),
    "savedTip",
  );
});
