import { ref } from "vue";

/** Shared UI preferences loaded from config.toml at boot (票 #139 / #343). */
export const previewWrapPref = ref(true);

/** #343: whether the unified preview tool panel starts open on next preview. */
export const previewPanelDefaultOpenPref = ref(false);
