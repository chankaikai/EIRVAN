#!/usr/bin/env python3
"""EIRVAN icon: strip the fake-transparency checkerboard from the source
art, crop/centre, and emit the multi-size PNG set + Windows .ico.

Background removal: the checkerboard is neutral gray (channel spread
<= ~7) while every foreground edge is saturated blue (spread >= ~50).
Flood-fill the low-saturation region connected to the image border ->
background. Enclosed whites (the document) are unreachable, so they
stay opaque. The 1-2px anti-aliased rim gets alpha from its saturation
and is un-blended against the average checker gray to kill the fringe.
"""
import io
import struct
import sys
from pathlib import Path

import numpy as np
from PIL import Image, ImageFilter
from scipy import ndimage

SRC = Path(sys.argv[1])
OUT = Path(sys.argv[2])  # assets/icon dir
SITE = Path(sys.argv[3])  # site dir
SIZES = [16, 24, 32, 48, 64, 128, 256]

rgb = np.asarray(Image.open(SRC).convert("RGB")).astype(np.float32)
sat = rgb.max(2) - rgb.min(2)

# --- background = low-saturation pixels connected to the border ---
low = sat < 20
labels, _ = ndimage.label(low)
border_labels = np.unique(
    np.concatenate([labels[0], labels[-1], labels[:, 0], labels[:, -1]])
)
border_labels = border_labels[border_labels != 0]
bg = np.isin(labels, border_labels)

# Checkerboard islands trapped between the orbit ring and the tile are
# not border-connected. They are the only sizable low-saturation
# regions with checker-gray mean luminance (~175); enclosed whites
# (document, highlights) average >245.
lum = rgb.mean(2)
count = labels.max()
sizes = ndimage.sum(np.ones_like(lum), labels, range(1, count + 1))
means = ndimage.mean(lum, labels, range(1, count + 1))
islands = [
    i + 1 for i in range(count) if sizes[i] > 200 and means[i] < 215
]
print("checker islands removed:", islands)
bg |= np.isin(labels, islands)

# One island is tinted blue by the orbit ring's glow (saturation ~37),
# so repeat with a wider "grayish" mask. On this source the only
# sizable grayish components are the checkerboard itself.
grayish = (sat < 45) & (lum > 120) & (lum < 225)
glabels, gcount = ndimage.label(grayish)
gsizes = ndimage.sum(np.ones_like(lum), glabels, range(1, gcount + 1))
gborder = set(
    np.unique(
        np.concatenate([glabels[0], glabels[-1], glabels[:, 0], glabels[:, -1]])
    )
)
gislands = [
    i + 1
    for i in range(gcount)
    if gsizes[i] > 100 and (i + 1) not in gborder
]
print("tinted checker islands removed:", gislands)
bg |= np.isin(glabels, gislands)

# The left sliver is tinted harder still (saturation up to ~70) where
# the ring glows over it. Widen the mask; artwork light-blues average
# luminance >=218 and the pen's gray shadows sit inside the tile, so
# require mean luminance <200 and a bbox clear of the tile interior.
wide = (sat < 70) & (lum > 110) & (lum < 235)
wlabels, wcount = ndimage.label(wide)
wobjs = ndimage.find_objects(wlabels)
wislands = []
for i, sl in enumerate(wobjs):
    m = wlabels[sl] == i + 1
    if m.sum() <= 300 or lum[sl][m].mean() >= 200:
        continue
    inside_tile = (
        sl[1].start < 1100 and sl[1].stop > 150
        and sl[0].start < 1100 and sl[0].stop > 150
    )
    if not inside_tile:
        wislands.append(i + 1)
print("hard-tinted checker islands removed:", wislands)
bg |= np.isin(wlabels, wislands)

# --- alpha: 0 in bg, 1 in fg, saturation ramp on the rim band ---
alpha = np.where(bg, 0.0, 1.0).astype(np.float32)
band = ndimage.binary_dilation(bg, iterations=2) & ~bg
# rim pixels blended with gray: saturation scales with coverage
alpha[band] = np.clip((sat[band] - 6) / 55.0, 0.0, 1.0)
# also soften the first bg ring next to fg (sub-pixel coverage)
ring = ndimage.binary_dilation(~bg, iterations=1) & bg
alpha[ring] = np.clip((sat[ring] - 4) / 55.0, 0.0, 0.6)

# --- despill: un-blend checker gray (~172) where alpha is partial ---
gray = 172.0
partial = (alpha > 0.02) & (alpha < 0.98)
a = alpha[partial][:, None]
rgb[partial] = np.clip((rgb[partial] - (1 - a) * gray) / a, 0, 255)

rgba = np.dstack([rgb, alpha * 255]).astype(np.uint8)
img = Image.fromarray(rgba, "RGBA")

# --- crop to content, centre on a square canvas with ~1.5% margin ---
bbox = img.getchannel("A").point(lambda v: 255 if v > 8 else 0).getbbox()
print("content bbox:", bbox)
content = img.crop(bbox)
side = max(content.size)
pad = round(side * 0.015)
canvas = Image.new("RGBA", (side + 2 * pad, side + 2 * pad), (0, 0, 0, 0))
canvas.paste(
    content,
    ((canvas.width - content.width) // 2, (canvas.height - content.height) // 2),
)
print("master:", canvas.size)

OUT.mkdir(parents=True, exist_ok=True)
canvas.save(OUT / "eirvan-1024.png") if canvas.width >= 1024 else None
master = canvas.resize((1024, 1024), Image.LANCZOS)
master.save(OUT / "eirvan-1024.png", optimize=True)

pngs = {}
for s in SIZES + [512]:
    im = canvas.resize((s, s), Image.LANCZOS)
    # tiny sizes: slight sharpening so the tile edge survives
    if s <= 48:
        im = im.filter(ImageFilter.UnsharpMask(radius=1, percent=60, threshold=2))
    im.save(OUT / f"eirvan-{s}.png", optimize=True)
    pngs[s] = im

# --- .ico: PNG-compressed entries (Vista+), all sizes ---
def ico_bytes(images):
    entries = []
    for s, im in images:
        buf = io.BytesIO()
        im.save(buf, "PNG", optimize=True)
        entries.append((s, buf.getvalue()))
    header = struct.pack("<HHH", 0, 1, len(entries))
    offset = 6 + 16 * len(entries)
    dirs, blobs = b"", b""
    for s, data in entries:
        dirs += struct.pack(
            "<BBBBHHII", s % 256, s % 256, 0, 0, 1, 32, len(data), offset
        )
        blobs += data
        offset += len(data)
    return header + dirs + blobs

ico = ico_bytes([(s, pngs[s]) for s in SIZES])
(OUT / "eirvan.ico").write_bytes(ico)
print("ico bytes:", len(ico))

# --- site favicon set ---
SITE.mkdir(parents=True, exist_ok=True)
(SITE / "favicon.ico").write_bytes(ico_bytes([(s, pngs[s]) for s in (16, 32, 48)]))
pngs[32].save(SITE / "favicon-32.png", optimize=True)
canvas.resize((180, 180), Image.LANCZOS).save(
    SITE / "apple-touch-icon.png", optimize=True
)
canvas.resize((512, 512), Image.LANCZOS).save(SITE / "icon-512.png", optimize=True)
print("done")
