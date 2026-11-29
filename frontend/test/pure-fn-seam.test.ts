/** Suite #237 — pure-function seam slice.
 *
 * Two pure families, no DOM and no rendering:
 *   1. filter-vectors — re-enter scripts/run-filter-vectors.mjs (the wrapper
 *      already used by filter-vectors.test.ts) three times under each fixture
 *      timezone and require byte-identical output plus the golden table.
 *   2. previewHits — project plain arrays through preview-tools.ts and pin the
 *      exact hit records (the pure counterpart of the DOM `mark.pv-hit` walk).
 *
 * Each family prints one SUITE_PURE_EVIDENCE<TAB><json> line so the wrapper
 * scripts/suite/pure_functions.py can translate it into run.py's
 * SUITE_ARTIFACT contract: families, timezones and an output summary.
 */
import { test } from "node:test";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

import { previewHits } from "../src/preview-tools.ts";
import { previewLines } from "../src/preview-session.ts";

const root = join(dirname(fileURLToPath(import.meta.url)), "../..");
const runner = join(root, "scripts/run-filter-vectors.mjs");
const table = JSON.parse(readFileSync(join(root, "fixtures/filter/vectors.json"), "utf8")) as {
  groups: Array<{
    tz: string;
    utcOffsetSeconds: number;
    now: number;
    cases: Array<{
      id: string;
      expect: {
        time: [number, number | null] | null;
        size: [number, number | null] | null;
      };
      rows: Array<{ keep: boolean }>;
    }>;
  }>;
};

interface ZoneEvidence {
  tz: string;
  offsetSeconds: number;
  reentries: number;
  cases: number;
  digest: string;
}

/** One process = one timezone: TZ must exist before Node starts (Date caches
 *  it). This is the same spawnSync wrapper as filter-vectors.test.ts — no
 *  shell prefix, so POSIX and Windows take the same code path. */
function reenter(tz: string): string {
  const probe = spawnSync(process.execPath, [runner, tz], {
    cwd: root,
    env: { ...process.env, TZ: tz },
    encoding: "utf8",
  });
  assert.equal(probe.status, 0, tz + ": wrapper exited " + probe.status + ": " + probe.stderr);
  return probe.stdout;
}

test("filter-vectors: multi-timezone re-entry is deterministic and golden", () => {
  const zones: ZoneEvidence[] = [];
  for (const group of table.groups) {
    const first = reenter(group.tz);
    const second = reenter(group.tz);
    const third = reenter(group.tz);
    // Byte-identical re-entry under the same pinned zone: no clock, locale or
    // random state may leak into the pure filter output.
    assert.equal(second, first, group.tz + ": 2nd re-entry differs");
    assert.equal(third, first, group.tz + ": 3rd re-entry differs");

    const actual = JSON.parse(first) as {
      tz: string;
      offsetSeconds: number;
      cases: Array<{ id: string; time: unknown; size: unknown; keep: boolean[] }>;
    };
    // Prove the child really saw the zone (a UTC-only environment prints 0).
    assert.equal(actual.offsetSeconds, group.utcOffsetSeconds, group.tz + ": TZ was not honoured");
    assert.equal(actual.tz, group.tz, group.tz + ": wrapper echoed the wrong zone");
    assert.equal(actual.cases.length, group.cases.length, group.tz + ": case count");
    for (let i = 0; i < group.cases.length; i++) {
      const want = group.cases[i];
      const got = actual.cases[i];
      const label = group.tz + "/" + want.id;
      assert.equal(got.id, want.id, label + ": case order");
      assert.deepEqual(got.time, want.expect.time, label + ": time window");
      assert.deepEqual(got.size, want.expect.size, label + ": size window");
      assert.deepEqual(got.keep, want.rows.map((r) => r.keep), label + ": kept rows");
    }
    zones.push({
      tz: group.tz,
      offsetSeconds: actual.offsetSeconds,
      reentries: 3,
      cases: group.cases.length,
      digest: createHash("sha256").update(first).digest("hex").slice(0, 16),
    });
  }
  assert.ok(zones.length >= 2, "expected at least two timezone groups, got " + zones.length);
  console.log(
    "SUITE_PURE_EVIDENCE\t" +
      JSON.stringify({
        family: "filter-vectors",
        zones: zones.map((z) => z.tz),
        zoneDetails: zones,
        reentries: zones.reduce((n, z) => n + z.reentries, 0),
        cases: zones.reduce((n, z) => n + z.cases, 0),
      }),
  );
});

test("previewHits: pure projection output is pinned without DOM or rendering", () => {
  // The raw CRLF body goes through the real previewLines — the same seam
  // main.ts uses for text-mode units — and previewHits consumes plain arrays.
  const lines = previewLines("报告 A\r\nB 报告 报告\r\nend");
  const hits = previewHits(
    lines.map((text, i) => ({ line: i + 1, text })),
    ["报告"],
    "",
    lines.length,
  );
  assert.deepEqual(hits, [
    { index: 0, line: 1, ratio: 0.16666666666666666, snippet: "报告 A" },
    { index: 1, line: 2, ratio: 0.5, snippet: "B 报告 报告" },
    { index: 2, line: 2, ratio: 0.5, snippet: "B 报告 报告" },
  ]);
  // No document, no innerHTML: the result is plain data with plain prototypes.
  for (const hit of hits) {
    assert.equal(Object.getPrototypeOf(hit), Object.prototype);
  }
  console.log(
    "SUITE_PURE_EVIDENCE\t" +
      JSON.stringify({
        family: "previewHits",
        lines: lines.length,
        hits: hits.length,
        outputDigest: createHash("sha256").update(JSON.stringify(hits)).digest("hex").slice(0, 16),
      }),
  );
});
