// Golden filter vectors — narrow entry (票 #156 / 决策 #145 分支 A).
//
// One process = one timezone: the zone has to be fixed before Node starts
// (TZ in the environment), because Date caches it. The test wrapper re-enters
// this file with TZ set via spawnSync(process.execPath, ...) — no shell prefix,
// so POSIX and Windows behave the same. This script makes no assertions: it
// prints one JSON line and the test does the comparing.
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { compile, emptyFilters, keep, sizeRangeOf, timeRangeOf } from "../frontend/src/filters.ts";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const tz = process.argv[2];
if (!tz) {
  console.error("usage: run-filter-vectors.mjs <tz>");
  process.exit(2);
}

const table = JSON.parse(readFileSync(join(root, "fixtures/filter/vectors.json"), "utf8"));
const group = table.groups.find((g) => g.tz === tz);
if (!group) {
  console.error("unknown tz group: " + tz);
  process.exit(2);
}

const now = new Date(group.now * 1000);

/** JSON cannot spell Infinity, so an open end is null on both sides. */
function windowOf(w) {
  if (w === null) return null;
  return [w[0], w[1] >= Number.MAX_SAFE_INTEGER ? null : w[1]];
}

/** Vector filter input to UI FilterState. Sizes are bytes in the table (the
 *  agent's unit); the UI's custom box is KB, so divide back for that field. */
function stateOf(input) {
  const f = emptyFilters();
  f.name = input.name ?? "";
  f.nameCase = input.nameCase ?? false;
  f.nameGlob = input.nameGlob ?? false;
  f.path = input.path ?? "";
  f.groups = [...(input.groups ?? [])];
  f.exts = [...(input.exts ?? [])];
  f.timePreset = input.time ?? "";
  f.timeFrom = input.after ?? "";
  f.timeTo = input.before ?? "";
  f.sizePreset = input.sizePreset ?? "";
  f.sizeMin = input.minSize === undefined ? "" : String(input.minSize / 1024);
  f.sizeMax = input.maxSize === undefined ? "" : String(input.maxSize / 1024);
  for (const dim of input.exclude ?? []) {
    f[dim + "Exclude"] = true;
  }
  return f;
}

const cases = group.cases.map((c) => {
  const state = stateOf(c.filter);
  const hits = c.rows.map((row) => ({
    path: row.path,
    name: row.name,
    ext: row.ext,
    category: "",
    ext_group: row.extGroup,
    mtime: row.mtime,
    size: row.size,
  }));
  // compile + keep, not applyFilters: the latter short-circuits on filtersAreEmpty(f),
  // which reads the real clock (the no-op fast path) and would skip the injected `now`.
  const compiled = compile(state, now);
  const kept = new Set(hits.filter((h) => keep(h, compiled)).map((h) => h.path));
  return {
    id: c.id,
    time: windowOf(timeRangeOf(state, now)),
    size: windowOf(sizeRangeOf(state)),
    keep: c.rows.map((row) => kept.has(row.path)),
  };
});

process.stdout.write(JSON.stringify({ tz, offsetSeconds: -now.getTimezoneOffset() * 60, cases }));
