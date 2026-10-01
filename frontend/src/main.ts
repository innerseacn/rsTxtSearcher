import { invoke } from "@tauri-apps/api/core";

async function ping() {
  const resultEl = document.querySelector("#ping-result");
  if (resultEl) {
    resultEl.textContent = await invoke("ping");
  }
}

window.addEventListener("DOMContentLoaded", () => {
  document.querySelector("#ping-btn")?.addEventListener("click", () => {
    void ping();
  });
  void ping();
});
