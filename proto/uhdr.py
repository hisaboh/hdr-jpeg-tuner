"""Ultra HDR (JPEG + gain map) decoder.

Supports the Adobe/Google XMP gain map metadata (hdrgm:*), which Sigma BF/FP2
also writes alongside the ISO 21496-1 binary block. The gain map image is located
through the MPF (Multi-Picture Format) index in the primary image.
"""
from __future__ import annotations

import io
import re
import struct
from dataclasses import dataclass

import cv2
import numpy as np
from PIL import Image


@dataclass
class GainMapMeta:
    gain_min: np.ndarray      # log2, per channel (3,)
    gain_max: np.ndarray      # log2, per channel (3,)
    gamma: np.ndarray         # (3,)
    offset_sdr: np.ndarray    # (3,)
    offset_hdr: np.ndarray    # (3,)
    cap_min: float            # log2
    cap_max: float            # log2
    base_is_hdr: bool

    @property
    def headroom_stops(self) -> float:
        return float(self.cap_max)


@dataclass
class UltraHDR:
    sdr: np.ndarray           # float32 HxWx3, sRGB-encoded 0..1 (RGB order)
    gainmap: np.ndarray       # float32 hxwx3 (or hxwx1), 0..1 as stored
    meta: GainMapMeta

    def sdr_linear(self) -> np.ndarray:
        return srgb_to_linear(self.sdr)

    def gain_log2(self, size: tuple[int, int] | None = None) -> np.ndarray:
        """Per-pixel log2 boost at full weight, resized to (w, h) of the base."""
        h, w = self.sdr.shape[:2]
        g = cv2.resize(self.gainmap, size or (w, h), interpolation=cv2.INTER_LINEAR)
        if g.ndim == 2:
            g = g[..., None]
        g = np.clip(g, 0, 1) ** (1.0 / self.meta.gamma)
        return self.meta.gain_min * (1 - g) + self.meta.gain_max * g

    def hdr_linear(self, weight: float = 1.0) -> np.ndarray:
        """Reconstruct linear HDR (relative: 1.0 = SDR diffuse white).

        weight: 0 = SDR rendition, 1 = full HDR rendition (cap_max headroom).
        """
        m = self.meta
        sdr = self.sdr_linear()
        logb = self.gain_log2()
        hdr = (sdr + m.offset_sdr) * np.exp2(logb * weight) - m.offset_hdr
        return np.maximum(hdr, 0).astype(np.float32)


def srgb_to_linear(x: np.ndarray) -> np.ndarray:
    x = np.asarray(x, dtype=np.float32)
    return np.where(x <= 0.04045, x / 12.92, ((x + 0.055) / 1.055) ** 2.4).astype(np.float32)


def linear_to_srgb(x: np.ndarray) -> np.ndarray:
    x = np.clip(np.asarray(x, dtype=np.float32), 0, 1)
    return np.where(x <= 0.0031308, x * 12.92, 1.055 * np.power(x, 1 / 2.4) - 0.055).astype(np.float32)


# --------------------------------------------------------------------------- parsing

def _segments(d: bytes, start: int):
    """Yield (marker, payload_start, payload_len) up to SOS."""
    i = start + 2
    while i + 4 <= len(d) and d[i] == 0xFF:
        m = d[i + 1]
        if m == 0xDA or m == 0xD9:
            return
        L = struct.unpack(">H", d[i + 2:i + 4])[0]
        yield m, i + 4, L - 2
        i += 2 + L


def _mpf_images(d: bytes) -> list[tuple[int, int]]:
    """Return [(offset, size)] for images listed in the MPF index."""
    for m, p, L in _segments(d, 0):
        if m == 0xE2 and d[p:p + 4] == b"MPF\x00":
            base = p + 4
            le = d[base:base + 2] == b"II"
            e = "<" if le else ">"
            ifd = struct.unpack(e + "I", d[base + 4:base + 8])[0]
            n = struct.unpack(e + "H", d[base + ifd:base + ifd + 2])[0]
            entries = None
            for k in range(n):
                t = base + ifd + 2 + 12 * k
                tag, typ, cnt, val = struct.unpack(e + "HHII", d[t:t + 12])
                if tag == 0xB002:
                    entries = (val, cnt)
            if not entries:
                return []
            off, cnt = entries
            out = []
            for k in range(cnt // 16):
                q = base + off + 16 * k
                _attr, size, ofs = struct.unpack(e + "III", d[q:q + 12])
                out.append((0 if ofs == 0 else base + ofs, size))
            return out
    return []


def _xmp(d: bytes, start: int) -> str | None:
    for m, p, L in _segments(d, start):
        if m == 0xE1 and d[p:p + 29] == b"http://ns.adobe.com/xap/1.0/\x00":
            return d[p + 29:p + L].decode("utf-8", "replace")
    return None


def _xmp_vals(x: str, key: str, default: float) -> np.ndarray:
    m = re.search(rf'hdrgm:{key}="([^"]+)"', x)
    if m:
        return np.full(3, float(m.group(1)), np.float32)
    m = re.search(rf"<hdrgm:{key}>(.*?)</hdrgm:{key}>", x, re.S)
    if m:
        v = [float(s) for s in re.findall(r"<rdf:li>([^<]+)</rdf:li>", m.group(1))]
        if len(v) == 1:
            v = v * 3
        return np.array(v, np.float32)
    return np.full(3, default, np.float32)


def _parse_meta(x: str) -> GainMapMeta:
    m = re.search(r'hdrgm:BaseRenditionIsHDR="([^"]+)"', x)
    return GainMapMeta(
        gain_min=_xmp_vals(x, "GainMapMin", 0.0),
        gain_max=_xmp_vals(x, "GainMapMax", 1.0),
        gamma=_xmp_vals(x, "Gamma", 1.0),
        offset_sdr=_xmp_vals(x, "OffsetSDR", 1 / 64),
        offset_hdr=_xmp_vals(x, "OffsetHDR", 1 / 64),
        cap_min=float(_xmp_vals(x, "HDRCapacityMin", 0.0)[0]),
        cap_max=float(_xmp_vals(x, "HDRCapacityMax", 1.0)[0]),
        base_is_hdr=bool(m and m.group(1).lower() == "true"),
    )


def _decode(b: bytes) -> np.ndarray:
    im = Image.open(io.BytesIO(b))
    im = im.convert("RGB") if im.mode not in ("L", "RGB") else im
    a = np.asarray(im, dtype=np.float32) / 255.0
    return a


def load(path: str) -> UltraHDR:
    d = open(path, "rb").read()
    candidates = [o for o, _ in _mpf_images(d)[1:]]
    if not candidates:  # fallback: scan for embedded JPEGs
        candidates = [mm.start() for mm in re.finditer(rb"\xff\xd8\xff", d) if mm.start() > 0]
    for off in candidates:
        x = _xmp(d, off)
        if x and "GainMapMax" in x:
            meta = _parse_meta(x)
            if meta.base_is_hdr:
                raise NotImplementedError("HDR base rendition is not supported")
            return UltraHDR(sdr=_decode(d), gainmap=_decode(d[off:]), meta=meta)
    raise ValueError(f"{path}: no gain map found (not an Ultra HDR JPEG?)")
