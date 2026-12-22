"""Rewrite Ultra HDR gain map metadata without re-encoding any pixels.

scale_gain(data, k) multiplies the gain map's log2 range (GainMapMin/Max) and the
alternate HDR headroom by k, in both the XMP (hdrgm:*) and the ISO 21496-1 block.
The resulting HDR rendition is (SDR + o) * boost**k - o, i.e. k = 0.5 gives half the
stops of brightening everywhere. MPF offsets/sizes are fixed up afterwards.
"""
from __future__ import annotations

import re
import struct

from uhdr import _mpf_images, _segments

ISO_URN = b"urn:iso:std:iso:ts:21496:-1\x00"
XMP_NS = b"http://ns.adobe.com/xap/1.0/\x00"


# --------------------------------------------------------------------------- ISO 21496-1

def _scale_iso(p: bytes, k: float) -> bytes:
    """p: payload after the URN. Scales alternate headroom and gain map min/max."""
    if len(p) < 5:
        return p  # version-only block (primary image)
    i = 0
    min_v, wr_v, flags = struct.unpack_from(">HHB", p, i); i += 5
    nch = 3 if flags & 0x80 else 1
    common = bool(flags & 0x08)
    out = bytearray(p)

    def scale_at(off, signed=True):
        fmt = ">i" if signed else ">I"
        v = struct.unpack_from(fmt, p, off)[0]
        struct.pack_into(fmt, out, off, int(round(v * k)))

    if common:
        i += 4                       # common denominator
        i += 4                       # base headroom N
        scale_at(i, False); i += 4   # alternate headroom N
        for _ in range(nch):
            scale_at(i); i += 4      # gain map min N
            scale_at(i); i += 4      # gain map max N
            i += 12                  # gamma, base offset, alternate offset
    else:
        i += 8                       # base headroom N/D
        scale_at(i, False); i += 8   # alternate headroom N/D
        for _ in range(nch):
            scale_at(i); i += 8      # min N/D
            scale_at(i); i += 8      # max N/D
            i += 24                  # gamma, base offset, alternate offset (N/D each)
    return bytes(out)


# --------------------------------------------------------------------------- XMP

def _fmt(v: float) -> str:
    return f"{v:.6g}"


def _scale_xmp(x: str, k: float) -> str:
    keys = ("GainMapMin", "GainMapMax", "HDRCapacityMin", "HDRCapacityMax")
    for key in keys:
        x = re.sub(rf'(hdrgm:{key}=")([^"]+)(")',
                   lambda m: m.group(1) + _fmt(float(m.group(2)) * k) + m.group(3), x)
        x = re.sub(rf"(<hdrgm:{key}>)(.*?)(</hdrgm:{key}>)",
                   lambda m: m.group(1) + re.sub(
                       r"(<rdf:li>)([^<]+)(</rdf:li>)",
                       lambda n: n.group(1) + _fmt(float(n.group(2)) * k) + n.group(3),
                       m.group(2)) + m.group(3),
                   x, flags=re.S)
    return x


# --------------------------------------------------------------------------- JPEG rebuild

def _rewrite_segments(jpg: bytes, k: float) -> bytes:
    out = bytearray(b"\xff\xd8")
    end = 2
    for m, p, L in _segments(jpg, 0):
        payload = jpg[p:p + L]
        if m == 0xE1 and payload.startswith(XMP_NS):
            x = payload[len(XMP_NS):].decode("utf-8")
            payload = XMP_NS + _scale_xmp(x, k).encode("utf-8")
        elif m == 0xE2 and payload.startswith(ISO_URN):
            payload = ISO_URN + _scale_iso(payload[len(ISO_URN):], k)
        out += bytes([0xFF, m]) + struct.pack(">H", len(payload) + 2) + payload
        end = p + L
    return bytes(out) + jpg[end:]


def _mpf_entry_fields(d: bytes):
    """Yield (size_field_pos, offset_field_pos, endian, base) for each MP entry."""
    for m, p, L in _segments(d, 0):
        if m == 0xE2 and d[p:p + 4] == b"MPF\x00":
            base = p + 4
            e = "<" if d[base:base + 2] == b"II" else ">"
            ifd = struct.unpack(e + "I", d[base + 4:base + 8])[0]
            n = struct.unpack(e + "H", d[base + ifd:base + ifd + 2])[0]
            for j in range(n):
                t = base + ifd + 2 + 12 * j
                tag, _typ, cnt, val = struct.unpack(e + "HHII", d[t:t + 12])
                if tag == 0xB002:
                    return [(base + val + 16 * q + 4, base + val + 16 * q + 8, e, base)
                            for q in range(cnt // 16)]
    return []


def scale_gain(data: bytes, k: float) -> bytes:
    images = _mpf_images(data)
    gm_idx = None
    for idx, (off, size) in enumerate(images):
        if idx == 0:
            continue
        seg = data[off:off + size]
        if any(m == 0xE1 and b"GainMapMax" in seg[p:p + L] for m, p, L in _segments(seg, 0)):
            gm_idx = idx
            break
    if gm_idx is None:
        raise ValueError("gain map image not found via MPF")

    off, size = images[gm_idx]
    new_gm = _rewrite_segments(data[off:off + size], k)
    delta = len(new_gm) - size
    out = bytearray(data[:off] + new_gm + data[off + size:])

    # fix MPF: the MPF segment lives in the primary image, before `off`, so its position is stable
    for idx, (size_pos, ofs_pos, e, _base) in enumerate(_mpf_entry_fields(data)):
        if idx == gm_idx:
            struct.pack_into(e + "I", out, size_pos, len(new_gm))
        elif images[idx][0] > off:
            ofs = struct.unpack_from(e + "I", data, ofs_pos)[0]
            struct.pack_into(e + "I", out, ofs_pos, ofs + delta)
    return bytes(out)


if __name__ == "__main__":
    import argparse
    import os

    ap = argparse.ArgumentParser(description="Write Ultra HDR JPEGs with scaled gain (in stops)")
    ap.add_argument("inputs", nargs="+")
    ap.add_argument("-o", "--out", default="out_uhdr")
    ap.add_argument("--scales", default="0.75,0.5,0.25")
    args = ap.parse_args()
    os.makedirs(args.out, exist_ok=True)
    for f in args.inputs:
        d = open(f, "rb").read()
        stem = os.path.splitext(os.path.basename(f))[0]
        for s in map(float, args.scales.split(",")):
            p = os.path.join(args.out, f"{stem}_gain{round(s * 100)}.jpg")
            open(p, "wb").write(scale_gain(d, s))
            print(p)
