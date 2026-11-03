/** Golden filter vectors for the result-filter semantics (票 #156 / 决策 #145).
 *
 *  fixtures/filter/vectors.json is the single spec both languages replay. This
 *  suite refeeds it to frontend/src/filters.ts inside a child process pinned to
 *  each group's timezone: TZ has to exist before Node starts (Date caches it),
 *  so the wrapper re-enters scripts/run-filter-vectors.mjs with spawnSync —
 *  no shell prefix, so POSIX and Windows take the same code path.
 *  crates/agent/src/ops.rs runs the same file against the agent's parameter
 *  surface; a case committed here that only one side honours is a regression.
 */
import { test } from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

interface VectorRow {
  mtime: number;
  size: number;
  name: string;
  path: string;
  ext: string;
  extGroup: string;
  keep: boolean;
}

interface VectorCase {
  id: string;
  note?: string;
  unsupported_by?: string[];
  filter: Record<string, unknown>;
  expect: { time: [number, number | null] | null; size: [number, number | null] | null };
  rows: VectorRow[];
}

interface VectorGroup {
  tz: string;
  utcOffsetSeconds: number;
  now: number;
  cases: VectorCase[];
}

const root = join(dirname(fileURLToPath(import.meta.url)), "../..");
const table = JSON.parse(readFileSync(join(root, "fixtures/filter/vectors.json"), "utf8")) as {
  groups: VectorGroup[];
};
const runner = join(root, "scripts/run-filter-vectors.mjs");

test("vector table covers the required timezones and registers TS-only cases", () => {
  const zones = table.groups.map((g) => g.tz);
  assert.ok(zones.includes("Asia/Shanghai"), "missing Asia/Shanghai: " + zones.join(", "));
  assert.ok(zones.includes("America/New_York"), "a DST zone is required: " + zones.join(", "));
  for (const group of table.groups) {
    assert.ok(group.cases.length > 0, group.tz + ": no cases");
    const ids = new Set<string>();
    for (const c of group.cases) {
      assert.ok(!ids.has(c.id), group.tz + ": duplicate case " + c.id);
      ids.add(c.id);
      assert.ok(c.rows.length > 0, group.tz + "/" + c.id + ": no rows");
      for (const engine of c.unsupported_by ?? []) {
        assert.equal(engine, "agent", group.tz + "/" + c.id + ": unknown engine " + engine);
      }
    }
  }
});

for (const group of table.groups) {
  test("filter vectors replay under TZ=" + group.tz, () => {
    const probe = spawnSync(process.execPath, [runner, group.tz], {
      cwd: root,
      env: { ...process.env, TZ: group.tz },
      encoding: "utf8",
    });
    assert.equal(probe.status, 0, group.tz + ": runner failed: " + probe.stderr);
    const actual = JSON.parse(probe.stdout) as {
      offsetSeconds: number;
      cases: { id: string; time: unknown; size: unknown; keep: boolean[] }[];
    };
    // Proves the child really saw the zone (a UTC-only environment would print 0).
    assert.equal(actual.offsetSeconds, group.utcOffsetSeconds, group.tz + ": TZ was not honoured");
    assert.equal(actual.cases.length, group.cases.length, group.tz + ": case count");
    for (let i = 0; i < group.cases.length; i++) {
      const expected = group.cases[i];
      const got = actual.cases[i];
      const label = group.tz + "/" + expected.id;
      assert.equal(got.id, expected.id, label + ": case order");
      assert.deepEqual(got.time, expected.expect.time, label + ": time window");
      assert.deepEqual(got.size, expected.expect.size, label + ": size window");
      assert.deepEqual(got.keep, expected.rows.map((row) => row.keep), label + ": kept rows");
    }
  });
}
