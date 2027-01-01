#!/usr/bin/env python3
"""Generate the macOS menu-bar template icon from the app icon's alpha silhouette.

macOS template images (NSImage.isTemplate) use only the alpha channel as a mask
and let the system paint the glyph black on light / white on dark menu bars.
Therefore every pixel must have RGB = (0, 0, 0) and a transparent background.

Outputs (relative to the repo root):
  crates/app/icons/tray-template.png      18x18 (1x, for review/tooling)
  crates/app/icons/tray-template@2x.png   36x36 (2x, for review/tooling)
  crates/app/icons/tray-template@2x.rgba  raw 36x36 RGBA embedded by tray.rs

The raw RGBA file is embedded with include_bytes! instead of decoding the PNG at
runtime: tauri's `image-png` feature requires the optional `image` crate, which
is intentionally not vendored in this offline-first checkout.
"""

from pathlib import Path

from PIL import Image

ROOT = Path(__file__).resolve().parent.parent
ICON_DIR = ROOT / "crates" / "app" / "icons"
SRC = ICON_DIR / "icon.png"
SIZES = ((18, "tray-template.png"), (36, "tray-template@2x.png"))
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

    rgba_2x = None
    for size, name in SIZES:
        mask = crop.resize((size, size), Image.Resampling.LANCZOS)
        out = Image.new("RGBA", (size, size), (0, 0, 0, 0))
        out.putalpha(mask)
        out.save(ICON_DIR / name)
        if size == 36:
            rgba_2x = out.tobytes()

    assert rgba_2x is not None
    (ICON_DIR / "tray-template@2x.rgba").write_bytes(rgba_2x)
    print(f"wrote {', '.join(name for _, name in SIZES)} and tray-template@2x.rgba")


if __name__ == "__main__":
    main()
