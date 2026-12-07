/** Config-save consequence vectors (decision #255, exec #261).
 *
 * `fixtures/config/transition-vectors.json` is the single spec shared with the
 * Rust test `transition_vectors_cover_every_effect_and_replay_here`. This
 * suite replays it against `frontend/src/config-transition.ts`, which supplies
 * the settings page's notice text; the backend table executes the same rows.
 */
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

import {
  classify,
  EFFECT_SOURCE,
  sameRoot,
  type ConfigEffect,
  type SaveCommand,
  type TransitionConfig,
} from "../src/config-transition.ts";

interface RootCase {
  a: string;
  b: string;
  unix: boolean;
  windows: boolean;
  note?: string;
}

/** An override may name a field's committed default instead of spelling it out. */
type Overrides = Partial<{
  [K in keyof TransitionConfig]: TransitionConfig[K] | "$default";
}>;

interface TransitionCase {
  id: string;
  command: string;
  old: Overrides;
  new: Overrides;
  expect: ConfigEffect[];
  expect_windows?: ConfigEffect[];
  note?: string;
}

interface VectorTable {
  defaults: TransitionConfig;
  root_identity: RootCase[];
  transitions: TransitionCase[];
}

const root = join(dirname(fileURLToPath(import.meta.url)), "../..");
const table = JSON.parse(
  readFileSync(join(root, "fixtures/config/transition-vectors.json"), "utf8"),
) as VectorTable;

/** The fields the table reads. Single source: the fixture's `defaults` mirror
 *  of Rust `Config::default()` — the Rust test `vector_defaults_match_config_default`
 *  asserts the mirror stays byte-equal, so this side can no longer drift to
 *  `[]` silently. */
const DEFAULTS: TransitionConfig = {
  include_roots: table.defaults.include_roots,
  local_index_roots: table.defaults.local_index_roots,
  exclude_dirs: table.defaults.exclude_dirs,
  exclude_patterns: table.defaults.exclude_patterns,
  skip_hidden: table.defaults.skip_hidden,
  scan_interval: table.defaults.scan_interval,
  watch_enabled: table.defaults.watch_enabled,
  language: table.defaults.language,
  context_menu: table.defaults.context_menu,
  hotkey: table.defaults.hotkey,
};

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

function withOverrides(o: Overrides): TransitionConfig {
  const resolved: Record<string, unknown> = {};
  for (const [field, value] of Object.entries(o)) {
    resolved[field] =
      value === "$default"
        ? (table.defaults as unknown as Record<string, unknown>)[field]
        : value;
  }
  return { ...DEFAULTS, ...resolved } as TransitionConfig;
}

test("root identity vectors replay for both OS semantics", () => {
  assert.ok(table.root_identity.length > 0, "parity corpus must not be empty");
  for (const c of table.root_identity) {
    const label = JSON.stringify([c.a, c.b]) + (c.note ? ": " + c.note : "");
    assert.equal(sameRoot(c.a, c.b, "windows"), c.windows, "windows " + label);
    assert.equal(sameRoot(c.a, c.b, "linux"), c.unix, "posix " + label);
    // `same` is symmetric on both sides of the table.
    assert.equal(sameRoot(c.a, c.b, "windows"), sameRoot(c.b, c.a, "windows"), label);
    assert.equal(sameRoot(c.a, c.b, "linux"), sameRoot(c.b, c.a, "linux"), label);
  }
});

test("transition vectors replay and cover every effect", () => {
  const seen = new Set<ConfigEffect>();
  for (const c of table.transitions) {
    const command = c.command as SaveCommand;
    const oldCfg = withOverrides(c.old);
    const nextCfg = withOverrides(c.new);
    const wantFor = (os: string): ConfigEffect[] =>
      os === "windows" && c.expect_windows ? c.expect_windows : c.expect;
    for (const os of ["linux", "windows"]) {
      assert.deepEqual(
        classify(oldCfg, nextCfg, command, os),
        wantFor(os),
        c.id + " (" + os + ")" + (c.note ? ": " + c.note : ""),
      );
    }
    for (const effect of wantFor("linux")) seen.add(effect);
    for (const effect of wantFor("windows")) seen.add(effect);
  }
  for (const effect of ALL_EFFECTS) {
    assert.ok(seen.has(effect), "vector table has no row producing " + effect);
  }
});

test("ADR rows are pinned by name on the front-end side too", () => {
  assert.equal(EFFECT_SOURCE.app_restart, "ADR-0002");
  assert.equal(EFFECT_SOURCE.hotkey_rebind, "ADR-0005 §6");
  assert.equal(
    classify(DEFAULTS, { ...DEFAULTS, hotkey: "CommandOrControl+K" }, "config_set", "linux")[0],
    "hotkey_rebind",
    "the immediate hotkey row is not a plain diff inference",
  );
  assert.deepEqual(
    classify(DEFAULTS, DEFAULTS, "relocate_storage", "linux"),
    ["app_restart"],
    "command-keyed: ADR-0002 is invisible to a Config diff",
  );
});

test("drawer baseline is what the notice describes, and respellings never misfire", () => {
  // The settings page classifies against the config it loaded when the drawer
  // opened; the backend classifies against the file on disk. When another
  // writer changed the file meanwhile the plans differ — by design.
  const drawer = { ...DEFAULTS };
  const disk = { ...DEFAULTS, language: "en" as const };
  const next = { ...DEFAULTS, language: "zh" as const };
  assert.ok(
    !classify(drawer, next, "config_set", "linux").includes("tray_relabel"),
    "no language change relative to the form the user saw",
  );
  assert.ok(
    classify(disk, next, "config_set", "linux").includes("tray_relabel"),
    "the backend still has to retitle the tray it actually shows",
  );

  // Trailing separator / `.` / (Windows) case are the same root: the restart
  // notice must not appear, or every save would show a false prompt.
  for (const [os, respelled] of [
    ["linux", "/data/docs/./"],
    ["windows", "D:\\DOCS\\"],
  ] as const) {
    const oldCfg = withOverrides({
      include_roots: os === "windows" ? ["D:\\Docs"] : ["/data/docs"],
      local_index_roots: os === "windows" ? ["D:\\Docs"] : ["/data/docs"],
    });
    const nextCfg = withOverrides({
      include_roots: oldCfg.include_roots,
      local_index_roots: [respelled],
    });
    assert.ok(
      !classify(oldCfg, nextCfg, "config_set", os).includes("local_index_restart_prompt"),
      os + ": respelling must not raise the library restart notice",
    );
  }
});
