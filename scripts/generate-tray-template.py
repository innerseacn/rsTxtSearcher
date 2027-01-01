#!/usr/bin/env python3
"""Generate the macOS menu-bar template icon from the app icon's alpha silhouette.

macOS template images (NSImage.isTemplate) use only the alpha channel as a mask
and let the system paint the glyph black on light / white on dark menu bars.
Therefore every pixel must have RGB = (0, 0, 0) and a transparent background.

Output (relative to the repo root):
  crates/app/icons/tray-template@2x.rgba  raw 36x36 RGBA embedded by tray.rs

The raw RGBA file is embedded with include_bytes! instead of decoding the PNG at
runtime: tauri's `image-png` feature requires the optional `image` crate, which
is intentionally not vendored in this offline-first checkout.

Reproduction requires Pillow (`pip install Pillow`); this script is a dev-time
asset generator and is not part of the offline build.
"""

from pathlib import Path

from PIL import Image

ROOT = Path(__file__).resolve().parent.parent
ICON_DIR = ROOT / "crates" / "app" / "icons"
SRC = ICON_DIR / "icon.png"
OUT = ICON_DIR / "tray-template@2x.rgba"
SIZE = 36
PADDING = 0.04  # keep the glyph from touching the menu-bar cell edges


def main() -> None:
    alpha = Image.open(SRC).convert("RGBA").getchannel("A")
    bbox = alpha.getbbox()
    if bbox is None:
        raise SystemExit(f"{SRC} has no visible pixels")

    left, top, right, bottom = bbox
    side = max(right - left, bottom - top)
    cx, cy = (left + right) // 2, (top + bottom) // 2
    half = side * (1 + 2 * PADDING) / 2
    crop = alpha.crop(
        (round(cx - half), round(cy - half), round(cx + half), round(cy + half))
    )

    mask = crop.resize((SIZE, SIZE), Image.Resampling.LANCZOS)
    out = Image.new("RGBA", (SIZE, SIZE), (0, 0, 0, 0))
    out.putalpha(mask)
    OUT.write_bytes(out.tobytes())
    print(f"wrote {OUT.relative_to(ROOT)}")


if __name__ == "__main__":
    main()
