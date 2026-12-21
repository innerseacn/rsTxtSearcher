# ocr-rapidocr

First-party CPU offline OCR plugin for rsTxtSearcher (#323): RapidOCR 3.10.1
(PP-OCRv6 small ONNX) + onnxruntime CPU + pypdfium2, with gray min-max
normalization (#328).

## Runtime modes

- **Online completion (default):** the settings page shows missing pinned
  components from `components.json`; enabling the plugin asks for explicit
  confirmation before running `bootstrap.ps1` (Windows) / `bootstrap.py`
  (Unix dev), which downloads only the manifest URLs, verifies each SHA-256,
  extracts into `runtime/python/`, and writes markers under
  `runtime/.installed/`.
- **Offline bundle:** `python3 scripts/package-ocr-offline.py --out <dir>`
  builds a complete plugin directory (embedded CPython 3.12, wheels, models,
  licenses, markers). The settings page's "Import offline bundle" button copies
  that directory idempotently to `<RSTXT_HOME>/plugins/ocr-rapidocr/` with zero
  network access. The bundle's declared id and pinned component set must match
  the installed plugin, and its runtime markers must already be complete.
- **Shared helpers:** `ocr_bootstrap_common.py` is the single Python
  implementation of SHA-256 verification, download, extraction and markers,
  used by both `bootstrap.py` and `scripts/package-ocr-offline.py`. Installed
  state is per-component markers, so already-installed components are never
  re-downloaded; the embedded runtime is deliberate (the pinned hashes stay
  authoritative rather than depending on whatever system Python provides).

## Files

- `manifest.toml` — sidecar contract (#319); `ocr-rapidocr.py` — stdio JSON sidecar.
- `components.json` — pinned Windows x86_64 components (URL, version, SHA-256, license).
- `LICENSES/` — `COMPONENTS.md` index, extracted license texts, `MODEL_LICENSES.md`.
- `bootstrap.ps1` / `bootstrap.py` / `bootstrap.sh` — shared marker layout.
