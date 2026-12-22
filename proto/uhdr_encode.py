"""Ultra HDR (JPEG + gain map) encoder.

encode(base_srgb_u8, hdr_linear, ...) builds a new gain map so that
    (base_linear + o) * 2**G - o  ==  hdr_linear
and writes primary JPEG + gain map JPEG with XMP (hdrgm + GContainer),
ISO 21496-1 metadata and an MPF index.
"""
from __future__ import annotations

import io
import struct

import cv2
import numpy as np
from PIL import Image

from uhdr import srgb_to_linear

OFFSET = 1 / 64
ISO_URN = b"urn:iso:std:iso:ts:21496:-1\x00"
XMP_NS = b"http://ns.adobe.com/xap/1.0/\x00"
DEN = 100000


def _seg(marker: int, payload: bytes) -> bytes:
    if len(payload) + 2 > 0xFFFF:
        raise ValueError("segment too large")
    return bytes([0xFF, marker]) + struct.pack(">H", len(payload) + 2) + payload


def _jpeg(rgb_u8: np.ndarray, quality: int, exif: bytes | None = None) -> bytes:
    b = io.BytesIO()
    kw = {"exif": exif} if exif else {}
    Image.fromarray(rgb_u8).save(b, "JPEG", quality=quality, subsampling=0, **kw)
    return b.getvalue()


def _split_after_app(jpg: bytes) -> tuple[bytes, bytes]:
    """Split a JPEG into (SOI + leading APPn segments, rest)."""
    i = 2
    while jpg[i] == 0xFF and 0xE0 <= jpg[i + 1] <= 0xEF:
        i += 2 + struct.unpack(">H", jpg[i + 2:i + 4])[0]
    return jpg[:i], jpg[i:]


# --------------------------------------------------------------------------- metadata

def _xmp_primary(gm_len: int) -> bytes:
    x = f"""<x:xmpmeta xmlns:x="adobe:ns:meta/" x:xmptk="jpeg-h2s">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:Container="http://ns.google.com/photos/1.0/container/"
    xmlns:Item="http://ns.google.com/photos/1.0/container/item/"
    xmlns:hdrgm="http://ns.adobe.com/hdr-gain-map/1.0/"
   hdrgm:Version="1.0">
   <Container:Directory>
    <rdf:Seq>
     <rdf:li rdf:parseType="Resource">
      <Container:Item Item:Semantic="Primary" Item:Mime="image/jpeg"/>
     </rdf:li>
     <rdf:li rdf:parseType="Resource">
      <Container:Item Item:Semantic="GainMap" Item:Mime="image/jpeg" Item:Length="{gm_len}"/>
     </rdf:li>
    </rdf:Seq>
   </Container:Directory>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>"""
    return XMP_NS + x.encode()


def _xmp_gainmap(gmin, gmax, cap_max) -> bytes:
    li = lambda v: "".join(f"<rdf:li>{x:.6g}</rdf:li>" for x in v)
    x = f"""<x:xmpmeta xmlns:x="adobe:ns:meta/" x:xmptk="jpeg-h2s">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about="" xmlns:hdrgm="http://ns.adobe.com/hdr-gain-map/1.0/"
   hdrgm:Version="1.0" hdrgm:BaseRenditionIsHDR="False"
   hdrgm:OffsetSDR="{OFFSET:.6g}" hdrgm:OffsetHDR="{OFFSET:.6g}"
   hdrgm:HDRCapacityMin="0" hdrgm:HDRCapacityMax="{cap_max:.6g}">
   <hdrgm:GainMapMin><rdf:Seq>{li(gmin)}</rdf:Seq></hdrgm:GainMapMin>
   <hdrgm:GainMapMax><rdf:Seq>{li(gmax)}</rdf:Seq></hdrgm:GainMapMax>
   <hdrgm:Gamma><rdf:Seq>{li([1, 1, 1])}</rdf:Seq></hdrgm:Gamma>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>"""
    return XMP_NS + x.encode()


def _iso_gainmap(gmin, gmax, cap_max) -> bytes:
    multi = not (np.allclose(gmin, gmin[0]) and np.allclose(gmax, gmax[0]))
    flags = (0x80 if multi else 0) | 0x40  # is_multichannel, use_base_colour_space
    p = struct.pack(">HHB", 0, 0, flags)
    p += struct.pack(">IIII", 0, 1, round(cap_max * DEN), DEN)  # base / alternate headroom
    for c in range(3 if multi else 1):
        p += struct.pack(">iI", round(gmin[c] * DEN), DEN)
        p += struct.pack(">iI", round(gmax[c] * DEN), DEN)
        p += struct.pack(">II", 1, 1)                       # gamma
        p += struct.pack(">iI", 1, 64)                      # base offset
        p += struct.pack(">iI", 1, 64)                      # alternate offset
    return ISO_URN + p


def _mpf(primary_len: int, gm_len: int, gm_rel_offset: int) -> bytes:
    """MPF APP2 payload (little endian), 2 images."""
    n_tags = 3
    ifd_off = 8
    entries_off = ifd_off + 2 + 12 * n_tags + 4
    t = b"II*\x00" + struct.pack("<I", ifd_off)
    t += struct.pack("<H", n_tags)
    t += struct.pack("<HHI4s", 0xB000, 7, 4, b"0100")
    t += struct.pack("<HHII", 0xB001, 4, 1, 2)
    t += struct.pack("<HHII", 0xB002, 7, 32, entries_off)
    t += struct.pack("<I", 0)
    t += struct.pack("<IIIHH", 0x030000, primary_len, 0, 0, 0)
    t += struct.pack("<IIIHH", 0x000000, gm_len, gm_rel_offset, 0, 0)
    return b"MPF\x00" + t


# --------------------------------------------------------------------------- encode

def compute_gainmap(base_lin, hdr_lin, scale=2, clip_pct=(0.0, 100.0)):
    """Per-channel log2 gain, downsampled by `scale`, normalised to uint8."""
    g = np.log2((np.maximum(hdr_lin, 0) + OFFSET) / (np.maximum(base_lin, 0) + OFFSET)).astype(np.float32)
    h, w = g.shape[:2]
    g = cv2.resize(g, (max(1, w // scale), max(1, h // scale)), interpolation=cv2.INTER_AREA)
    lo = np.percentile(g.reshape(-1, 3), clip_pct[0], axis=0)
    hi = np.percentile(g.reshape(-1, 3), clip_pct[1], axis=0)
    # one shared range keeps the metadata single-channel (like the camera's files)
    gmin, gmax = float(lo.min()), float(hi.max())
    if gmax - gmin < 1e-4:
        gmax = gmin + 1e-4
    q = np.clip((g - gmin) / (gmax - gmin), 0, 1)
    return (q * 255 + 0.5).astype(np.uint8), np.full(3, gmin), np.full(3, gmax)


def encode(base_srgb_u8: np.ndarray, hdr_lin: np.ndarray, cap_max: float,
           exif: bytes | None = None, quality: int = 95, gm_quality: int = 95, gm_scale: int = 2) -> bytes:
    # 1. encode the base, then build the gain map against the *decoded* base
    base_jpg = _jpeg(base_srgb_u8, quality, exif)
    base_dec = np.asarray(Image.open(io.BytesIO(base_jpg)).convert("RGB"), np.float32) / 255
    gm_u8, gmin, gmax = compute_gainmap(srgb_to_linear(base_dec), hdr_lin, gm_scale)
    cap = max(cap_max, 1e-3)

    # 2. gain map JPEG
    gm_head, gm_rest = _split_after_app(_jpeg(gm_u8, gm_quality))
    gm_jpg = (b"\xff\xd8" + _seg(0xE1, _xmp_gainmap(gmin, gmax, cap))
              + _seg(0xE2, _iso_gainmap(gmin, gmax, cap)) + gm_rest)

    # 3. primary: SOI, original APPn (JFIF/Exif), XMP, ISO version, MPF
    head, rest = _split_after_app(base_jpg)
    pre = head + _seg(0xE1, _xmp_primary(len(gm_jpg))) + _seg(0xE2, ISO_URN + struct.pack(">HH", 0, 0))
    mpf_dummy = _seg(0xE2, _mpf(0, 0, 0))
    primary_len = len(pre) + len(mpf_dummy) + len(rest)
    mpf_hdr_pos = len(pre) + 4 + 4  # marker+len, "MPF\0"
    mpf = _seg(0xE2, _mpf(primary_len, len(gm_jpg), primary_len - mpf_hdr_pos))
    assert len(mpf) == len(mpf_dummy)
    return pre + mpf + rest + gm_jpg
