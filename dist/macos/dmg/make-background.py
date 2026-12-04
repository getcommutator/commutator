#!/usr/bin/env python3
"""Renders the Commutator DMG window's background picture.

The canvas is 2× with 144-DPI metadata: Finder draws the picture at its
DPI-derived size, so the window still sees 660×372 points (the 660×400
window's content, title bar is 28pt) while retina screens get every pixel.
DPI-less Finder behaviour (verified on macOS 26): drawn at natural size and
cropped, so the metadata is what keeps the layout whole.

Brand: the warm cream of the app icon's plate, ink near-black, Geist Mono
for the small print. The wordmark is the site footer's: the word rendered
tiny, one cell per pixel, the covered cells dithered on a 4×4 Bayer matrix,
dense on the left and thinning to the right, cropped mid-letter at the
bottom edge — the site's "the page ends mid-letter". The ghost glyph is the
icon's art, plate removed, at 500% and 15% opacity, pinned at the window's
50% top / 65% left.

Run from the repo root: python3 dist/macos/dmg/make-background.py
Deps: Pillow (pip install pillow). Deterministic: the grain is seeded.
"""

from pathlib import Path

import numpy as np
from PIL import Image, ImageCms, ImageDraw, ImageFilter, ImageFont

REPO = Path(__file__).resolve().parents[3]
OUT = Path(__file__).resolve().parent / "background.png"

SCALE = 2  # retina pixels per window point; DPI metadata carries it
W, H = 660 * SCALE, 372 * SCALE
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


def grain(image, amplitude=2.6, seed=22):
    rng = np.random.default_rng(seed)
    noise = rng.normal(0, amplitude, (H, W, 1))
    arr = np.asarray(image).astype(np.int16) + noise
    return Image.fromarray(np.clip(arr, 0, 255).astype(np.uint8), "RGB")


def ghost_glyph():
    """The icon art as a pale watermark: the glyph, its plate dropped.

    500% of the window's 100pt icon, 15% opacity, top at the window's
    halfway line, left at 65% of its width — bleeding off the corner.
    """
    art = Image.open(REPO / "dist/macos/Commutator.icon/Assets/art.png").convert("RGB")
    arr = np.asarray(art).astype(np.float32)
    lum = arr.mean(axis=2)
    # The plate is ~236; the glyph ~18. Distance below the plate is the alpha.
    alpha = np.clip((210.0 - lum) / (210.0 - 60.0), 0, 1)
    mask = Image.fromarray((alpha * 255).astype(np.uint8), "L").filter(ImageFilter.GaussianBlur(2))
    glyph = Image.new("RGBA", art.size, ink_alpha(1.0))
    glyph.putalpha(mask)

    size = 500 * SCALE
    glyph = glyph.resize((size, size), Image.LANCZOS)
    a = glyph.getchannel("A").point(lambda v: int(v * 0.15))  # opacity 15%
    glyph.putalpha(a)

    out = Image.new("RGBA", (W, H), (0, 0, 0, 0))
    out.alpha_composite(glyph, (int(0.65 * W), int(0.50 * H)))
    return out


def footer_wordmark():
    """The site footer's dithered name, site.js drawMark() line for line."""
    cell = 3 * SCALE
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
                    [i * cell, H - height + j * cell, (i + 1) * cell - SCALE, H - height + (j + 1) * cell - SCALE],
                    fill=FROST + (255,),
                )
    return dots


def main():
    base = grain(vertical_gradient()).convert("RGBA")

    overlay = Image.new("RGBA", (W, H), (0, 0, 0, 0))
    d = ImageDraw.Draw(overlay)

    # Text is sized for Finder's 1× rasterization: the background bitmap is
    # drawn at point size and GPU-upscaled to retina (measured on macOS 26;
    # a known macOS limitation), so fine strokes smear — keep them fat.
    geist_mono = load_font("crates/ui/assets/fonts/GeistMono.ttf", 13 * SCALE)

    # The small print, top center: the site's signature line.
    tagline = "start it at your desk · finish it from your phone"
    tw = d.textlength(tagline, font=geist_mono)
    d.text(((W - tw) / 2, 48 * SCALE), tagline, font=geist_mono, fill=ink_alpha(0.62), anchor="lm")

    # The drag hint: a dashed run from the app to Applications, its
    # arrowhead, and one word of instruction under it. y is the icons'
    # centre line, which the DS_Store pins at 190.
    y = 190 * SCALE
    x0, x1 = 262 * SCALE, 386 * SCALE
    step, dash = 13 * SCALE, 7 * SCALE
    for x in range(x0, x1, step):
        d.line([(x, y), (min(x + dash, x1 - 8 * SCALE), y)], fill=ink_alpha(0.55), width=3 * SCALE)
    head = x1 + SCALE
    d.line([(head - 8 * SCALE, y - 6 * SCALE), (head, y)], fill=ink_alpha(0.55), width=3 * SCALE)
    d.line([(head - 8 * SCALE, y + 6 * SCALE), (head, y)], fill=ink_alpha(0.55), width=3 * SCALE)
    hint = "drag to Applications"
    hw = d.textlength(hint, font=geist_mono)
    d.text(((W - hw) / 2, y + 30 * SCALE), hint, font=geist_mono, fill=ink_alpha(0.68), anchor="lm")

    base.alpha_composite(ghost_glyph())
    base.alpha_composite(overlay)
    base.alpha_composite(footer_wordmark())
    # The sRGB tag matters: Finder color-matches untagged pictures against a
    # generic profile and the highlights shift (measured: cream ~19 points
    # too dark, faint ink washed out entirely) while saturated colours pass
    # unchanged — the picture looked "поплыло".
    srgb = ImageCms.ImageCmsProfile(ImageCms.createProfile("sRGB")).tobytes()
    base.convert("RGB").save(OUT, dpi=(72 * SCALE, 72 * SCALE), icc_profile=srgb, optimize=True)
    print(f"→ {OUT}  ({W}×{H} @ {72 * SCALE}dpi = 660×372pt)")


if __name__ == "__main__":
    main()
