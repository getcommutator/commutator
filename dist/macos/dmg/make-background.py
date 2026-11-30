#!/usr/bin/env python3
"""Renders the Commutator DMG window's background picture.

The canvas is 1×: exactly the 660×372 content of the 660×400 Finder window
(title bar is 28pt). Finder has drawn the picture at its natural pixel size
and cropped the rest (verified on macOS 26), so a 2× canvas would show only
its top half — soft-on-retina beats half a picture.

Brand: the warm cream of the app icon's plate, ink near-black, Geist Mono
for the small print. The wordmark is the site footer's: the word rendered
tiny, one cell per pixel, the covered cells dithered on a 4×4 Bayer matrix,
dense on the left and thinning to the right, cropped mid-letter at the
bottom edge — the site's "the page ends mid-letter".

Run from the repo root: python3 dist/macos/dmg/make-background.py
Deps: Pillow (pip install pillow). Deterministic: the grain is seeded.
"""

from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw, ImageFont

REPO = Path(__file__).resolve().parents[3]
OUT = Path(__file__).resolve().parent / "background.png"

W, H = 660, 372  # the Finder window's content area, 1×
CREAM_TOP = (244, 242, 236)  # slightly lifted cream, the top catches light
CREAM_BOTTOM = (234, 231, 224)
INK = (25, 24, 21)  # the icon's dark plate, a hair warmer than pure black
FROST = (94, 129, 172)  # the site's --frost on a light ground

BAYER = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5]


def ink_alpha(opacity):
    return INK + (int(round(255 * opacity)),)


def load_font(rel, size):
    return ImageFont.truetype(str(REPO / rel), size)


def vertical_gradient():
    top = np.linspace(0, 1, H)[:, None, None]
    grad = (1 - top) * np.array(CREAM_TOP) + top * np.array(CREAM_BOTTOM)
    return Image.fromarray(grad.astype(np.uint8), "RGB")


def grain(image, amplitude=2.2, seed=22):
    rng = np.random.default_rng(seed)
    noise = rng.normal(0, amplitude, (H, W, 1))
    arr = np.asarray(image).astype(np.int16) + noise
    return Image.fromarray(np.clip(arr, 0, 255).astype(np.uint8), "RGB")


def footer_wordmark():
    """The site footer's dithered name, site.js drawMark() line for line."""
    cell = 3
    cols = W // cell

    # Fit the word to the full width at weight 600, tracked -4% like the
    # site: the word is rasterized one cell per pixel, so the fit happens in
    # cell units (site.js: size = 100×cols / measureText).
    probe = load_font("crates/ui/assets/fonts/Geist-SemiBold.ttf", 100)
    word = "Commutator"
    plain = sum(probe.getbbox(ch)[2] - probe.getbbox(ch)[0] for ch in word)
    size = 100 * cols / (plain - 4)  # the site measures at -4px letter-spacing

    # The word, one cell per pixel, baseline at 0.76×size like the site.
    rows = int(np.ceil(size * 0.86))
    small = Image.new("L", (cols, rows), 0)
    font = load_font("crates/ui/assets/fonts/Geist-SemiBold.ttf", int(round(size)))
    d = ImageDraw.Draw(small)
    x = 0
    for ch in word:  # hand-rolled tracking, PIL has none
        d.text((x, 0.76 * size), ch, font=font, fill=255, anchor="ls")
        x += font.getbbox(ch)[2] - font.getbbox(ch)[0] - 0.04 * size
    alpha = np.asarray(small) > 127

    # Dither: covered cells pass the Bayer threshold, dense left, thin right.
    dots = Image.new("RGBA", (W, H), (0, 0, 0, 0))
    dd = ImageDraw.Draw(dots)
    height = rows * cell  # cell rows tall, sitting on the bottom edge
    for j in range(rows):
        for i in range(cols):
            if not alpha[j, i]:
                continue
            value = 0.97 - 0.6 * (i / cols)
            if value > (BAYER[(j & 3) * 4 + (i & 3)] + 0.5) / 16:
                dd.rectangle(
                    [i * cell, H - height + j * cell, (i + 1) * cell - 2, H - height + (j + 1) * cell - 2],
                    fill=FROST + (255,),
                )
    return dots


def main():
    base = grain(vertical_gradient()).convert("RGBA")

    overlay = Image.new("RGBA", (W, H), (0, 0, 0, 0))
    d = ImageDraw.Draw(overlay)

    geist_mono = load_font("crates/ui/assets/fonts/GeistMono.ttf", 11)

    # The small print, top center: the site's signature line.
    tagline = "start it at your desk · finish it from your phone"
    tw = d.textlength(tagline, font=geist_mono)
    d.text(((W - tw) / 2, 46), tagline, font=geist_mono, fill=ink_alpha(0.44), anchor="lm")

    # The drag hint: a dashed run from the app to Applications, its
    # arrowhead, and one word of instruction under it. y is the icons'
    # centre line, which layout.applescript pins at 190.
    y = 190
    x0, x1 = 262, 386
    for x in range(x0, x1, 13):
        d.line([(x, y), (min(x + 7, x1 - 8), y)], fill=ink_alpha(0.42), width=2)
    head = x1 + 1
    d.line([(head - 8, y - 6), (head, y)], fill=ink_alpha(0.42), width=2)
    d.line([(head - 8, y + 6), (head, y)], fill=ink_alpha(0.42), width=2)
    hint = "drag to Applications"
    hw = d.textlength(hint, font=geist_mono)
    d.text(((W - hw) / 2, y + 27), hint, font=geist_mono, fill=ink_alpha(0.50), anchor="lm")

    base.alpha_composite(overlay)
    base.alpha_composite(footer_wordmark())
    base.convert("RGB").save(OUT, optimize=True)
    print(f"→ {OUT}  ({W}×{H}, 1× — drawn at natural size, so pixels are points)")


if __name__ == "__main__":
    main()
