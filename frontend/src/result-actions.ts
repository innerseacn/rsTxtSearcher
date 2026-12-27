import { t } from "./i18n.ts";

/** #344: the two inline actions attached to the end of a result row's
 *  name / dir text. Both operate on the row's `hit.path` only. */
export type ResultAction = "openFile" | "revealDir";

/** Decode a `[data-action]` attribute from VirtualTable's delegated click.
 *  Unknown / missing values never trigger an action. */
export function resultActionFor(attr: string | undefined): ResultAction | null {
  return attr === "openFile" || attr === "revealDir" ? attr : null;
}

/** Which cell owns the hover affordance for each action. */
export function resultActionColumn(action: ResultAction): "col-name" | "col-dir" {
  return action === "openFile" ? "col-name" : "col-dir";
}

export function resultActionTitle(action: ResultAction): string {
  return t(action === "openFile" ? "openFile" : "openDir");
}

/** Same wording + raw error shape as PreviewPane.vue's action error line. */
export function resultActionErrorText(action: ResultAction, err: unknown): string {
  return t(action === "openFile" ? "openFailed" : "revealFailed") + JSON.stringify(err);
}
