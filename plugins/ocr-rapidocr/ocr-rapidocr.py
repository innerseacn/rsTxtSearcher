#!/usr/bin/env python3
"""RapidOCR sidecar for rsTxtSearcher (#323, protocol v1 from #319).

Reads one JSON request per line, writes one JSON response per line.
Engine: RapidOCR 3.10.1 (PP-OCRv6 small ONNX) + gray min-max normalization
(#328). PDF pages are rendered in-plugin with pypdfium2.
"""
import json
import os
import sys
import time
import tomllib

HERE = os.path.dirname(os.path.abspath(__file__))

# manifest.toml [limits] is the single source of truth for both the host's
# handshake and this sidecar's runtime enforcement (#323).
_FALLBACK_LIMITS = {"max_input_bytes": 10485760, "max_output_chars": 20000000, "timeout_ms": 5000}


def _load_limits():
    try:
        with open(os.path.join(HERE, "manifest.toml"), "rb") as fh:
            limits = tomllib.load(fh)["limits"]
        return {k: int(limits[k]) for k in _FALLBACK_LIMITS}
    except (OSError, KeyError, ValueError, tomllib.TOMLDecodeError):
        return dict(_FALLBACK_LIMITS)


LIMITS = _load_limits()
# Enforcement is a soft wall-clock check between pages and after each engine
# call: the host treats limits as plugin self-report (manifest.rs) and a hard
# process kill would need host-side supervision. #328 measured A4 at ~2.1s.
MODELS = {
    "det": "PP-OCRv6_det_small.onnx",
    "rec": "PP-OCRv6_rec_small.onnx",
    "cls": "ch_ppocr_mobile_v2.0_cls_mobile.onnx",
}
_ENGINE = None


def emit(obj):
    sys.stdout.write(json.dumps(obj, ensure_ascii=False) + "\n")
    sys.stdout.flush()


def error(code, detail):
    return {"error": {"code": code, "detail": str(detail)[:500]}}


def model_dir():
    env = os.environ.get("RSTXT_OCR_MODELS")
    if env:
        return env
    for cand in (os.path.join(HERE, "resources", "models"),
                 os.path.join(HERE, "runtime", "models"),
                 os.path.join(HERE, "runtime", "python", "Lib", "site-packages", "rapidocr", "models"),
                 os.path.join(HERE, "runtime", "python", "lib", "python3.12", "site-packages", "rapidocr", "models")):
        if os.path.isdir(cand):
            return cand
    return os.path.join(HERE, "resources", "models")


def get_engine():
    global _ENGINE
    if _ENGINE is not None:
        return _ENGINE
    mdir = model_dir()
    missing = [n for n in MODELS.values() if not os.path.isfile(os.path.join(mdir, n))]
    if missing:
        raise FileNotFoundError("model files missing in %s: %s" % (mdir, ", ".join(missing)))
    try:
        from rapidocr import RapidOCR
    except Exception as exc:  # noqa: BLE001
        raise FileNotFoundError("rapidocr runtime missing: %s" % exc)
    params = {
        "Global.model_root_dir": mdir,
        "Global.log_level": "error",
        "Global.use_cls": True,
    }
    _ENGINE = RapidOCR(params=params)
    return _ENGINE


def prep_array(pil_img, mode):
    import cv2
    import numpy as np
    rgb = np.array(pil_img.convert("RGB"))
    if mode != "gray_norm":
        return rgb[:, :, ::-1].copy()
    gray = cv2.cvtColor(rgb, cv2.COLOR_RGB2GRAY)
    return cv2.normalize(gray, None, 0, 255, cv2.NORM_MINMAX)


def load_pages(path, ext):
    """Yield (label, preprocessed array) for an image or each PDF page."""
    if ext == "pdf":
        import pypdfium2 as pdfium
        doc = pdfium.PdfDocument(path)
        try:
            n = len(doc)
            if n == 0:
                return
            for i in range(n):
                page = doc[i]
                try:
                    pil = page.render(scale=2.0).to_pil()
                finally:
                    page.close()
                yield "page-%d" % (i + 1), pil
        finally:
            doc.close()
        return
    from PIL import Image
    with Image.open(path) as img:
        yield "image", img.copy()


def run_request(req):
    path = req.get("path", "")
    options = req.get("options") or {}
    mode = str(options.get("preprocess", "gray_norm"))
    if mode not in ("gray_norm", "none"):
        mode = "gray_norm"
    if not path or not os.path.isfile(path):
        return error("INVALID_INPUT", "file not found: %s" % path)
    try:
        size = os.path.getsize(path)
    except OSError as exc:
        return error("INVALID_INPUT", exc)
    if size > LIMITS["max_input_bytes"]:
        return error("OVERSIZE", "input %d bytes > %d" % (size, LIMITS["max_input_bytes"]))
    ext = os.path.splitext(path)[1].lower().lstrip(".")
    if ext not in ("jpg", "jpeg", "png", "tif", "tiff", "bmp", "webp", "pdf"):
        return error("INVALID_INPUT", "unsupported extension: %s" % ext)
    started = time.monotonic()
    try:
        engine = get_engine()
    except FileNotFoundError as exc:
        return error("MODEL_MISSING", exc)
    except Exception as exc:  # noqa: BLE001
        return error("ENGINE_CRASH", exc)
    texts = []
    try:
        for label, pil in load_pages(path, ext):
            if time.monotonic() - started > LIMITS["timeout_ms"] / 1000.0:
                return error("TIMED_OUT", "wall clock exceeded after %s" % label)
            arr = prep_array(pil, mode)
            res = engine(arr)
            rows = list(res.txts) if getattr(res, "txts", None) else []
            texts.append("\n".join(str(x) for x in rows if str(x).strip()))
            joined = "\n".join(t for t in texts if t)
            if len(joined) > LIMITS["max_output_chars"]:
                return error("OVERSIZE", "output chars > %d" % LIMITS["max_output_chars"])
            if time.monotonic() - started > LIMITS["timeout_ms"] / 1000.0:
                return error("TIMED_OUT", "wall clock exceeded on %s" % label)
    except Exception as exc:  # noqa: BLE001
        msg = str(exc)
        if "password" in msg.lower() or "encrypt" in msg.lower():
            return error("ENCRYPTED", msg)
        return error("ENGINE_CRASH", "%s: %s" % (type(exc).__name__, msg))
    text = "\n".join(t for t in texts if t)
    return {"segments": [{"text": text}]} if text else {"segments": []}


def main():
    # Host pipes are UTF-8 JSON regardless of the Windows ANSI code page.
    for stream in (sys.stdin, sys.stdout):
        if hasattr(stream, "reconfigure"):
            stream.reconfigure(encoding="utf-8")
    emit({"protocol_version": 1, "limits": LIMITS})
    for raw in sys.stdin:
        line = raw.strip()
        if not line:
            continue
        try:
            req = json.loads(line)
        except Exception as exc:  # noqa: BLE001
            emit(error("INVALID_INPUT", "bad request json: %s" % exc))
            continue
        emit(run_request(req))


if __name__ == "__main__":
    main()
