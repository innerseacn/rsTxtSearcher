import { ref } from "vue";
import { t, type TKey } from "./i18n";

/** Bumps whenever setLang() changes the active language (dispatched by i18n.ts). */
export const langTick = ref(0);
if (typeof window !== "undefined") {
  window.addEventListener("rstxt-lang", () => {
    langTick.value++;
  });
}

/** Reactive translation helper for Vue templates/computeds. */
export function tr(k: TKey, vars?: Record<string, string | number>): string {
  langTick.value;
  return t(k, vars);
}
