"""App icon for HDR JPEG Tuner (ADR 0019): one photo shown as HDR (left, glowing) and SDR
(right) with the compare divider, and a tuning slider below.

Usage: .venv/bin/python app/icon/make_icon.py   -> app/icon/icon-1024.png
Then:  cd app && npx tauri icon icon/icon-1024.png   (writes src-tauri/icons/*)
"""
import pathlib
import numpy as np
from PIL import Image, ImageDraw, ImageFilter

S = 2048  # drawn at 2x, then reduced (smooth edges)
k = S / 1024
OUT = pathlib.Path(__file__).with_name("icon-1024.png")
ACCENT = (233, 166, 64)


def px(*v):
    return [round(x * k) for x in v]


def vgrad(w, h, stops):
    """Vertical gradient image from [(t, (r,g,b)), ...]."""
    t = np.linspace(0, 1, h)[:, None]
    ts = [s[0] for s in stops]
    cols = np.array([s[1] for s in stops], float)
    rgb = np.stack([np.interp(t[:, 0], ts, cols[:, c]) for c in range(3)], -1)
    a = np.repeat(rgb[:, None, :], w, 1)
    return Image.fromarray(a.clip(0, 255).astype(np.uint8), "RGB")


def mask_round(size, box, r):
    m = Image.new("L", size, 0)
    ImageDraw.Draw(m).rounded_rectangle(box, r, fill=255)
    return m


def scene(w, h, hdr):
    """Sunset over hills and water. hdr=True: brighter sun with a wide glow."""
    horizon = int(h * 0.62)
    if hdr:
        sky = vgrad(w, horizon, [(0, (24, 38, 92)), (0.55, (196, 92, 70)), (1, (255, 186, 96))])
    else:
        sky = vgrad(w, horizon, [(0, (40, 52, 92)), (0.55, (168, 98, 84)), (1, (222, 168, 112))])
    img = Image.new("RGB", (w, h))
    img.paste(sky, (0, 0))
    water = vgrad(w, h - horizon, [(0, (150, 96, 78) if hdr else (138, 104, 92)), (1, (18, 24, 46))])
    img.paste(water, (0, horizon))
    sun = (int(w * 0.5), int(horizon - h * 0.10))
    # glow: wide and bright in HDR, short in SDR
    glow = Image.new("RGB", (w, h), 0)
    g = ImageDraw.Draw(glow)
    rad = h * (0.34 if hdr else 0.16)
    g.ellipse([sun[0] - rad, sun[1] - rad, sun[0] + rad, sun[1] + rad], fill=(255, 200, 120) if hdr else (200, 150, 110))
    glow = glow.filter(ImageFilter.GaussianBlur(h * (0.12 if hdr else 0.06)))
    img = Image.fromarray(np.minimum(255, np.asarray(img, int) + np.asarray(glow, int) * (0.9 if hdr else 0.45)).astype(np.uint8))
    d = ImageDraw.Draw(img)
    r = h * 0.085
    d.ellipse([sun[0] - r, sun[1] - r, sun[0] + r, sun[1] + r], fill=(255, 250, 236) if hdr else (246, 222, 180))
    # reflection on the water
    for i in range(5):
        y = horizon + h * (0.05 + i * 0.065)
        half = w * (0.16 - i * 0.022)
        d.rounded_rectangle([sun[0] - half, y, sun[0] + half, y + h * 0.022], h * 0.011,
                            fill=(255, 226, 170) if hdr else (214, 176, 140))
    # hills (same in both)
    hill = (22, 20, 34)
    d.polygon([(0, horizon), (0, horizon - h * 0.16), (w * 0.18, horizon - h * 0.27), (w * 0.36, horizon - h * 0.08),
               (w * 0.42, horizon)], fill=hill)
    d.polygon([(w * 0.58, horizon), (w * 0.72, horizon - h * 0.20), (w * 0.86, horizon - h * 0.12), (w, horizon - h * 0.22),
               (w, horizon)], fill=hill)
    return img


def main():
    icon = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    # body: macOS-style rounded square with a dark gradient (the app's colors)
    body_box = px(100, 100, 924, 924)
    body = vgrad(S, S, [(0, (44, 44, 50)), (1, (16, 16, 19))]).convert("RGBA")
    shadow = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    ImageDraw.Draw(shadow).rounded_rectangle(px(100, 116, 924, 940), round(185 * k), fill=(0, 0, 0, 120))
    icon.alpha_composite(shadow.filter(ImageFilter.GaussianBlur(18 * k)))
    icon.paste(body, (0, 0), mask_round((S, S), body_box, round(185 * k)))
    ImageDraw.Draw(icon).rounded_rectangle(body_box, round(185 * k), outline=(255, 255, 255, 28), width=round(3 * k))

    # photo: HDR on the left, SDR on the right of the divider
    x0, y0, x1, y1 = px(190, 214, 834, 690)
    w, h = x1 - x0, y1 - y0
    photo = scene(w, h, True)
    photo.paste(scene(w, h, False).crop((w // 2, 0, w, h)), (w // 2, 0))
    icon.paste(photo, (x0, y0), mask_round((w, h), [0, 0, w - 1, h - 1], round(40 * k)))
    d = ImageDraw.Draw(icon)
    cx = x0 + w // 2
    d.rectangle([cx - round(4 * k), y0, cx + round(4 * k), y1], fill=(255, 255, 255))
    kr = round(34 * k)
    cy = y0 + int(h * 0.80)  # over the water: the sun stays visible on both sides
    d.ellipse([cx - kr, cy - kr, cx + kr, cy + kr], fill=(24, 24, 28), outline=(255, 255, 255), width=round(7 * k))
    a = round(13 * k)
    for s in (-1, 1):  # ⇔ arrows on the knob
        d.polygon([(cx + s * (a + round(4 * k)), cy), (cx + s * round(4 * k), cy - a), (cx + s * round(4 * k), cy + a)], fill=(255, 255, 255))

    # tuning slider
    ty = round(792 * k)
    tx0, tx1 = px(214, 810)
    th = round(10 * k)
    d.rounded_rectangle([tx0, ty - th, tx1, ty + th], th, fill=(70, 70, 78))
    knob_x = tx0 + int((tx1 - tx0) * 0.72)
    d.rounded_rectangle([tx0, ty - th, knob_x, ty + th], th, fill=ACCENT)
    kr = round(36 * k)
    d.ellipse([knob_x - kr, ty - kr, knob_x + kr, ty + kr], fill=(250, 246, 238), outline=ACCENT, width=round(8 * k))

    icon.resize((1024, 1024), Image.LANCZOS).save(OUT)
    print(OUT)


if __name__ == "__main__":
    main()
