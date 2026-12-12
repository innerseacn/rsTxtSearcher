/**
 * Wire contract of the backend consequence plan (decision #304, exec #310).
 *
 * `rstxt_service::config::ConfigTransition::classify` is the only rule table:
 * it decides the ordered effects, their wire names and their effect sources.
 * `config_set` returns that executed plan and the settings page reads its
 * notice from it. There is no second classifier here, no second effect order,
 * and no root-identity twin — `fixtures/config/transition-vectors.json` is
 * replayed by the Rust side alone.
 */
import type { TKey } from "./i18n";

/** Wire names from `Effect::as_str`. A type-level mirror only: it consumes the
 *  plan, it does not decide which effects a change produces. */
export type ConfigEffect =
  | "save"
  | "hotkey_rebind"
  | "context_menu"
  | "tray_relabel"
  | "service_restart"
  | "watcher_flip"
  | "local_index_restart_prompt"
  | "app_restart";

/** One executed step: the wire name plus the decision that mandated it. */
export interface ConsequenceStep {
  effect: ConfigEffect;
  /** `EffectSource::label` — ADR-0005/0002 stay encoded as sources. */
  source: string;
}

/** The ordered plan returned by `config_set`. `effects` is in execution
 *  order; notice selection below ranks a subset of it, it does not reorder. */
export interface ConsequencePlan {
  effects: ConsequenceStep[];
}

/** Notice key for a finished save, read straight from the plan that was just
 *  executed. An in-place library switch outranks a service rebuild, which
 *  outranks the plain 「已保存」. This is notice presentation, not consequence
 *  inference: the effects it inspects were decided by the backend. */
export function savedTipKey(plan: ConsequencePlan | undefined): TKey {
  const effects = new Set(plan?.effects.map((step) => step.effect) ?? []);
  if (effects.has("local_index_restart_prompt")) return "localIndexSavedRestart";
  if (effects.has("service_restart")) return "savedServiceRestart";
  return "savedTip";
}
