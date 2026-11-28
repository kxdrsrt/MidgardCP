#!/usr/bin/env python3
"""Makes an animated WebP banner from a transparent logo (PNG): the flames at the top sway and flicker and embers rise,
the lettering below stays still. Loops seamlessly.

    scripts/animate-banner.py logo.png banner.webp --size 1500x400
    scripts/animate-banner.py logo.png logo-animated.webp --transparent --width 720
    scripts/animate-banner.py logo.png banner.webp --size 1500x420 --seamless --align right

Needs Pillow and NumPy (`pip install pillow numpy`). Put the result into `<data>/assets/site/hero-<number>.webp`
(see docs/09-deployment.md, section 4c).
"""
import argparse
import math

import numpy as np
from PIL import Image

TWO_PI = 2 * math.pi


def sway(img, t, amp):
    """Wave the upper half of the picture sideways (and a little up and down); the lower 45 % stays put."""
    a = np.asarray(img).astype(np.float32)
    h, w = a.shape[:2]
    yy, xx = np.mgrid[0:h, 0:w].astype(np.float32)
    yn, xn = yy / h, xx / w
    weight = np.clip((0.55 - yn) / 0.5, 0, 1)
    weight = weight * weight * (3 - 2 * weight)
    dx = amp * weight * (0.6 * np.sin(TWO_PI * (2.6 * yn + t) + 7 * xn) + 0.4 * np.sin(TWO_PI * (5.0 * yn + 2 * t) + 3 * xn + 1.0))
    dy = amp * 0.45 * weight * np.sin(TWO_PI * t + 9 * xn)
    sx = np.clip(xx + dx, 0, w - 1.001)
    sy = np.clip(yy + dy, 0, h - 1.001)
    x0, y0 = sx.astype(np.int32), sy.astype(np.int32)
    fx, fy = (sx - x0)[..., None], (sy - y0)[..., None]
    out = (
        a[y0, x0] * (1 - fx) * (1 - fy)
        + a[y0, x0 + 1] * fx * (1 - fy)
        + a[y0 + 1, x0] * (1 - fx) * fy
        + a[y0 + 1, x0 + 1] * fx * fy
    )
    flicker = 1 + 0.12 * weight * np.sin(TWO_PI * 2 * t + 6 * xn + 4 * yn)
    out[..., :3] = np.clip(out[..., :3] * flicker[..., None], 0, 255)
    return out


def embers(canvas, t, seed, count, scale):
    h, w = canvas.shape[:2]
    rng = np.random.default_rng(seed)
    for _ in range(count):
        x0 = rng.uniform(0.08, 0.92) * w
        speed = rng.choice([1, 1, 2])  # whole turns per loop, so the loop is seamless
        phase = rng.uniform(0, 1)
        drift = rng.uniform(8, 26) * scale
        radius = rng.uniform(2.4, 5.0) * scale
        warm = rng.uniform(0, 1)
        life = (t * speed + phase) % 1.0
        y = h * (0.78 - 0.85 * life)
        x = x0 + drift * math.sin(TWO_PI * (life * 1.5 + phase))
        fade = math.sin(math.pi * life) ** 0.8
        colour = (255, 150 + 105 * warm, 40 + 60 * warm)
        r = int(radius * 3) + 2
        ys = slice(max(0, int(y) - r), min(h, int(y) + r + 1))
        xs = slice(max(0, int(x) - r), min(w, int(x) + r + 1))
        if ys.start >= ys.stop or xs.start >= xs.stop:
            continue
        gy, gx = np.mgrid[ys, xs]
        g = np.exp(-(((gx - x) ** 2 + (gy - y) ** 2) / (2 * (radius * 0.8) ** 2))) * fade
        patch = canvas[ys, xs]
        for c in range(3):
            patch[..., c] = np.clip(patch[..., c] * (1 - g) + colour[c] * g, 0, 255)
        patch[..., 3] = np.clip(np.maximum(patch[..., 3], 255 * g), 0, 255)


def background(w, h, dark, glow):
    y, x = np.mgrid[0:h, 0:w]
    d = np.sqrt(((x - w / 2) / (w * 0.55)) ** 2 + ((y - h * 0.55) / (h * 0.8)) ** 2)
    t = np.clip(1 - d, 0, 1) ** 1.6
    c0, c1 = np.array(dark), np.array(glow)
    return Image.fromarray((c0 * (1 - t[..., None]) + c1 * t[..., None]).astype("uint8")).convert("RGBA")


def seamless_background(w, h, glow, strength):
    """A soft glow whose opacity falls to zero well before the edges, so the banner has no visible box on any page colour."""
    y, x = np.mgrid[0:h, 0:w]
    d = np.sqrt(((x - w * 0.72) / (w * 0.34)) ** 2 + ((y - h * 0.55) / (h * 0.5)) ** 2)
    t = np.clip(1 - d, 0, 1) ** 1.8
    a = np.zeros((h, w, 4), dtype=np.uint8)
    a[..., :3] = glow
    a[..., 3] = (t * 255 * strength).astype(np.uint8)
    return Image.fromarray(a, "RGBA")


def hex_colour(s):
    s = s.lstrip("#")
    return tuple(int(s[i : i + 2], 16) for i in (0, 2, 4))


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("logo")
    p.add_argument("out")
    p.add_argument("--size", default="1500x400", help="banner size WxH (default 1500x400)")
    p.add_argument("--transparent", action="store_true", help="keep the background transparent (logo only, no banner)")
    p.add_argument("--width", type=int, default=720, help="logo width with --transparent")
    p.add_argument("--seamless", action="store_true", help="transparent banner: only a soft glow and the logo, no background box")
    p.add_argument("--align", choices=["center", "right"], default="center", help="logo position in the banner")
    p.add_argument("--dark", default="#120A07", help="banner background, edge colour")
    p.add_argument("--glow", default="#4A1A08", help="banner background, centre colour")
    p.add_argument("--frames", type=int, default=36)
    p.add_argument("--ms", type=int, default=55, help="milliseconds per frame")
    p.add_argument("--quality", type=int, default=68)
    a = p.parse_args()

    logo = Image.open(a.logo).convert("RGBA")
    if a.transparent:
        w, h = a.width, round(logo.height * a.width / logo.width)
        base, bg, origin = logo.resize((w, h), Image.LANCZOS), None, (0, 0)
        size = (w, h)
    else:
        w, h = (int(v) for v in a.size.lower().split("x"))
        lh = int(h * 0.92)
        lw = round(logo.width * lh / logo.height)
        base = logo.resize((lw, lh), Image.LANCZOS)
        if a.seamless:
            bg = seamless_background(w, h, hex_colour(a.glow), 0.55)
        else:
            bg = background(w, h, hex_colour(a.dark), hex_colour(a.glow))
        x0 = w - lw - round(w * 0.04) if a.align == "right" else (w - lw) // 2
        origin, size = (x0, (h - lh) // 2 + 8), (w, h)

    frames = []
    for i in range(a.frames):
        t = i / a.frames
        arr = sway(base, t, amp=base.width * 0.012)
        embers(arr, t, 11, 22, base.width / 960)
        im = Image.fromarray(arr.astype(np.uint8), "RGBA")
        if bg is None:
            frames.append(im)
        else:
            f = bg.copy()
            f.alpha_composite(im, origin)
            frames.append(f if a.seamless else f.convert("RGB"))
    frames[0].save(
        a.out, "WEBP", save_all=True, append_images=frames[1:], duration=a.ms, loop=0, quality=a.quality, method=4, alpha_quality=60
    )
    print(f"{a.out}: {len(frames)} frames, {size[0]}x{size[1]}")


if __name__ == "__main__":
    main()
