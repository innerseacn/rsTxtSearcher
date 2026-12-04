/**
 * Config-save consequence table — the TypeScript twin of
 * `rstxt_service::config::ConfigTransition` (decision #255, exec #261).
 *
 * Two pure pieces, replayed against the committed
 * `fixtures/config/transition-vectors.json` by
 * `frontend/test/config-transition.test.ts` and by the Rust test of the same
 * name:
 *
 *   1. `sameRoot` — root identity with the semantics of
 *      `rstxt_core::rootset::same`: separators and `.` are normalised, only
 *      Windows folds case (per component, never the whole string).
 *   2. `classify` — the ordered effects of one save. The settings page uses it
 *      only to choose the notice text; the backend is the one that executes.
 *
 * Keep the effects and their order in lockstep with the Rust table: the vector
 * file is the contract, this module is one of its two consumers.
 */

/** Wire names shared with `Effect::as_str` in `crates/service/src/config.rs`. */
export type ConfigEffect =
  | "save"
  | "hotkey_rebind"
  | "context_menu"
  | "tray_relabel"
  | "service_restart"
  | "watcher_flip"
  | "local_index_restart_prompt"
  | "app_restart";

export type SaveCommand = "config_set" | "relocate_storage";

/** The fields the table inspects. The full `Config` is structurally assignable. */
export interface TransitionConfig {
  include_roots: string[];
  local_index_roots: string[];
  exclude_dirs: string[];
  exclude_patterns: string[];
  skip_hidden: boolean;
  scan_interval: string;
  watch_enabled: boolean;
  language: string;
  context_menu: boolean;
  hotkey: string;
}

/** Where each row's mandate comes from — asserted by name on both sides. */
export const EFFECT_SOURCE: Record<ConfigEffect, string> = {
  save: "config diff",
  hotkey_rebind: "ADR-0005 §6",
  context_menu: "config diff",
  tray_relabel: "config diff",
  service_restart: "config diff",
  watcher_flip: "config diff",
  local_index_restart_prompt: "config diff",
  app_restart: "ADR-0002",
};

interface RootParts {
  absolute: boolean;
  parts: string[];
}

/** Split a root the way `std::path::Path::components()` does, folding case
 *  per component on Windows only. A leading `.` survives on a relative path
 *  (Rust keeps it too); every other `.` and empty segment is dropped. */
function rootParts(path: string, os: string): RootParts {
  const win = os === "windows";
  const absolute = win
    ? /^[A-Za-z]:[\\/]/.test(path) || path.startsWith("\\\\")
    : path.startsWith("/");
  const pieces = path.split(win ? /[\\/]+/ : /\/+/).filter((s) => s !== "");
  const parts: string[] = [];
  pieces.forEach((piece, i) => {
    if (piece === ".") {
      if (!absolute && i === 0) parts.push(".");
      return;
    }
    parts.push(win ? piece.toLowerCase() : piece);
  });
  return { absolute, parts };
}

/** Same directory? Mirrors `rootset::same`: component-wise identity (case-folded
 *  on Windows), trailing separators and `.` normalised away, no I/O. */
export function sameRoot(a: string, b: string, os: string): boolean {
  const pa = rootParts(a, os);
  const pb = rootParts(b, os);
  return (
    pa.absolute === pb.absolute &&
    pa.parts.length === pb.parts.length &&
    pa.parts.every((part, i) => part === pb.parts[i])
  );
}

/** Order-sensitive list identity with [`sameRoot`] per entry. */
export function sameRootList(a: string[], b: string[], os: string): boolean {
  return a.length === b.length && a.every((root, i) => sameRoot(root, b[i], os));
}

/** The five scan fields — mirrors `Config::scan_relevant_eq`. */
function scanRelevantEq(old: TransitionConfig, next: TransitionConfig): boolean {
  return (
    JSON.stringify(old.include_roots) === JSON.stringify(next.include_roots) &&
    JSON.stringify(old.exclude_dirs) === JSON.stringify(next.exclude_dirs) &&
    JSON.stringify(old.exclude_patterns) === JSON.stringify(next.exclude_patterns) &&
    old.skip_hidden === next.skip_hidden &&
    old.scan_interval === next.scan_interval
  );
}

/** Ordered effects of `config_set`, exactly as `ConfigTransition::config_set`
 *  builds them and `ipc::config_set` walks them. */
export function classifyConfigSet(
  old: TransitionConfig,
  next: TransitionConfig,
  os: string,
): ConfigEffect[] {
  const steps: ConfigEffect[] = [];
  // ADR-0005 §6: apply-then-save.
  if (old.hotkey !== next.hotkey) steps.push("hotkey_rebind");
  // #123: registry keys first, file second; a language switch rides along.
  if (old.context_menu !== next.context_menu || old.language !== next.language)
    steps.push("context_menu");
  steps.push("save");
  // #159: tray retitle after the durable write.
  if (old.language !== next.language) steps.push("tray_relabel");
  // The executor's else-if: a restart already carries the watcher flag.
  if (!scanRelevantEq(old, next)) steps.push("service_restart");
  else if (old.watch_enabled !== next.watch_enabled) steps.push("watcher_flip");
  // #250: an in-place library switch is an app-restart notice, not a service swap.
  if (!sameRootList(old.local_index_roots, next.local_index_roots, os))
    steps.push("local_index_restart_prompt");
  return steps;
}

/** Command-keyed entry point, mirroring `ConfigTransition::classify`. */
export function classify(
  old: TransitionConfig,
  next: TransitionConfig,
  command: SaveCommand,
  os: string,
): ConfigEffect[] {
  // ADR-0002: relocate_storage restarts the app; no Config diff can see it.
  if (command === "relocate_storage") return ["app_restart"];
  return classifyConfigSet(old, next, os);
}
