"""Compare HDR->SDR tone mapping methods on Ultra HDR JPEGs.

usage: python proto/compare.py sample/hdr [-o out] [--size 2400] [--methods a,b,c]
Then open out/index.html in a browser.
"""
from __future__ import annotations

import argparse
import glob
import html
import json
import os
import sys
import time

import cv2
import numpy as np
from PIL import Image

sys.path.insert(0, os.path.dirname(__file__))
import tmo  # noqa: E402
import uhdr  # noqa: E402
import uhdr_encode  # noqa: E402
import uhdr_write  # noqa: E402


def save_jpeg(path, linear_rgb, quality=95):
    enc = (uhdr.linear_to_srgb(linear_rgb) * 255 + 0.5).astype(np.uint8)
    Image.fromarray(enc).save(path, quality=quality, subsampling=0)


def downsize(img: uhdr.UltraHDR, size: int) -> uhdr.UltraHDR:
    h, w = img.sdr.shape[:2]
    s = size / max(h, w)
    if s >= 1:
        return img
    lin = cv2.resize(img.sdr_linear(), (round(w * s), round(h * s)), interpolation=cv2.INTER_AREA)
    return uhdr.UltraHDR(sdr=uhdr.linear_to_srgb(lin), gainmap=img.gainmap, meta=img.meta)


def contact_sheet(tiles: list[tuple[str, np.ndarray]], cols=4, tw=600):
    rows = []
    for i in range(0, len(tiles), cols):
        row = []
        for name, im in tiles[i:i + cols]:
            h, w = im.shape[:2]
            t = cv2.resize(im, (tw, int(h * tw / w)), interpolation=cv2.INTER_AREA)
            cv2.rectangle(t, (0, 0), (tw, 26), (0, 0, 0), -1)
            cv2.putText(t, name, (6, 19), cv2.FONT_HERSHEY_SIMPLEX, 0.6, (255, 255, 255), 1, cv2.LINE_AA)
            row.append(t)
        while len(row) < cols:
            row.append(np.zeros_like(row[0]))
        rows.append(np.hstack(row))
    return np.vstack(rows)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("inputs", nargs="+")
    ap.add_argument("-o", "--out", default="out")
    ap.add_argument("--size", type=int, default=2400, help="long edge for processing (0 = full)")
    ap.add_argument("--methods", default=",".join(tmo.OPERATORS))
    ap.add_argument("--weight", type=float, default=1.0, help="gain map weight (0..1)")
    ap.add_argument("--gain-scales", default="0.75,0.5,0.25",
                    help="also write Ultra HDR JPEGs with the gain (in stops) scaled by these factors")
    ap.add_argument("--uhdr-from", default="mertens",
                    help="methods whose SDR result becomes the base of a new Ultra HDR that reconstructs the original HDR")
    ap.add_argument("--strengths", default="0.25,0.5,0.75,1.0,1.25",
                    help="HDR strength sweep (gain in stops x k) for --uhdr-from methods")
    ap.add_argument("--gm-scale", type=int, default=1, help="gain map downscale for --uhdr-from (1 = full res)")
    args = ap.parse_args()

    files = []
    for p in args.inputs:
        files += sorted(glob.glob(os.path.join(p, "*.[jJ][pP][gG]"))) if os.path.isdir(p) else [p]
    methods = [m for m in args.methods.split(",") if m]
    gain_scales = [float(v) for v in args.gain_scales.split(",") if v]
    gain_ids = [f"uhdr_gain{round(k * 100)}" for k in gain_scales]
    uhdr_from = [m for m in args.uhdr_from.split(",") if m in methods]
    strengths = [float(v) for v in args.strengths.split(",") if v]
    pct = lambda k: f"{round(k * 100)}"
    os.makedirs(args.out, exist_ok=True)
    manifest = {"methods": [{"id": "camera_sdr", "label": "カメラのSDR (ベース画像)"}]
                + [{"id": m, "label": tmo.OPERATORS[m][2]} for m in methods]
                + [{"id": gid, "label": f"Ultra HDR ゲイン{round(k * 100)}% (HDR表示環境で確認)", "hdr": True}
                   for gid, k in zip(gain_ids, gain_scales)]
                + [{"id": f"{m}_uhdr_h{pct(k)}", "label": f"Ultra HDR: {m} / HDR強さ{pct(k)}% (ベースは{m}の結果。HDR表示環境で確認)",
                    "hdr": True} for m in uhdr_from for k in strengths]
                + [{"id": "gainmap", "label": "ゲインマップ (可視化)"}],
                "images": []}

    for f in files:
        name = os.path.splitext(os.path.basename(f))[0]
        d = os.path.join(args.out, name)
        os.makedirs(d, exist_ok=True)
        t0 = time.time()
        img = uhdr.load(f)
        img = downsize(img, args.size) if args.size else img
        hdr = img.hdr_linear(args.weight)
        peak = float(2 ** (img.meta.cap_max * args.weight))
        logg = img.gain_log2().mean(-1)
        mask = np.clip(logg / max(float(img.meta.gain_max.max()), 1e-3), 0, 1).astype(np.float32)
        print(f"{name}: {hdr.shape[1]}x{hdr.shape[0]} headroom={img.meta.cap_max:.2f} stops "
              f"(peak x{peak:.2f}) hdr max={hdr.max():.2f} load={time.time() - t0:.1f}s")

        tiles = []
        save_jpeg(os.path.join(d, "camera_sdr.jpg"), img.sdr_linear())
        tiles.append(("camera_sdr", (img.sdr * 255).astype(np.uint8)))
        timings = {}
        src_bytes = open(f, "rb").read()
        exif = Image.open(f).info.get("exif")
        for m in methods:
            fn, params, _ = tmo.OPERATORS[m]
            t = time.time()
            extra = ({"gain_mask": mask} if m == "gainmask" else
                     {"sdr": img.sdr_linear()} if m in ("fp_shadow", "clear", "clear_white") else {})
            out = fn(hdr, peak, **params, **extra)
            timings[m] = round(time.time() - t, 2)
            save_jpeg(os.path.join(d, f"{m}.jpg"), out)
            tiles.append((m, (uhdr.linear_to_srgb(out) * 255).astype(np.uint8)))
            print(f"  {m:14s} {timings[m]:6.2f}s")
            if m in uhdr_from:
                for k in strengths:
                    # HDR strength k: per-pixel boost of the camera's gain map, in stops x k.
                    # The base is always the method's result (SDR strength is blended in the viewer).
                    hdr_k = img.hdr_linear(k)
                    base_u8 = (uhdr.linear_to_srgb(out) * 255 + 0.5).astype(np.uint8)
                    path = os.path.join(d, f"{m}_uhdr_h{pct(k)}.jpg")
                    b = uhdr_encode.encode(base_u8, hdr_k, img.meta.cap_max * k, exif=exif, gm_scale=args.gm_scale)
                    with open(path, "wb") as fp:
                        fp.write(b)
                    r = uhdr.load(path).hdr_linear()
                    err = np.abs(np.log2((r + 1 / 64) / (hdr_k + 1 / 64)))
                    print(f"  {m}_uhdr_h{pct(k):4s} {len(b) / 1e6:5.2f}MB  peak x{r.max():.2f}  "
                          f"HDR再現誤差 平均{err.mean():.3f} / p99 {np.percentile(err, 99):.3f} 段")
        for gid, k in zip(gain_ids, gain_scales):
            with open(os.path.join(d, f"{gid}.jpg"), "wb") as fp:
                fp.write(uhdr_write.scale_gain(src_bytes, k))
        gm = (np.clip(mask, 0, 1) * 255).astype(np.uint8)
        gm = cv2.applyColorMap(gm, cv2.COLORMAP_INFERNO)[..., ::-1]
        Image.fromarray(gm).save(os.path.join(d, "gainmap.jpg"), quality=90)
        tiles.append(("gainmap", gm))
        sheet = contact_sheet(tiles)
        Image.fromarray(sheet).save(os.path.join(d, "_contact.jpg"), quality=88)

        manifest["images"].append({
            "name": name,
            "original": os.path.relpath(os.path.abspath(f), os.path.abspath(args.out)),
            "headroom": round(img.meta.cap_max, 3),
            "timings": timings,
        })

    with open(os.path.join(args.out, "manifest.json"), "w") as fp:
        json.dump(manifest, fp, ensure_ascii=False, indent=1)
    tpl = open(os.path.join(os.path.dirname(__file__), "viewer.html"), encoding="utf-8").read()
    with open(os.path.join(args.out, "index.html"), "w", encoding="utf-8") as fp:
        fp.write(tpl.replace("/*MANIFEST*/null", json.dumps(manifest, ensure_ascii=False)))
    print(f"\nopen {html.escape(os.path.join(args.out, 'index.html'))}")


if __name__ == "__main__":
    main()
