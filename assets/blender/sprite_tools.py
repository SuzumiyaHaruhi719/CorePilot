"""Sprite post-processing for the scene scripts. Runs under the system Python (Pillow); Blender's
own Python has no image library.

    python sprite_tools.py crop  <src.png> <dst.webp> <pad> <alpha_threshold> [x0,y0,x1,y1]
    python sprite_tools.py strip <dst.webp> <rows> <gutter> <x0,y0,x1,y1> <frame.png>...
    python sprite_tools.py diff  <base.png> <lit.png> <dst.webp> <pad>
    python sprite_tools.py bloom <frame.png> <threshold> <strength>

`crop`: the image cut to its alpha bounds (with a region: only what lies inside it).
`strip`: an animation atlas. The frames are given row after row (`rows` rows of equal length, a row
is one state of the unit); frame 0 of a row is that row's still. Only pixels that change within a
row are kept, inside the given region (canvas px), so a cell laid over the still shows exactly its
frame and nothing else of the still is drawn twice. Cells sit `gutter` transparent px apart.
`diff`: the pixels of `lit` that differ from `base` (a state drawn over the still as an overlay).
`bloom`: the light spill of a frame's emitters, baked into the frame (run it before the others).

Each command prints one JSON line; rects are [u0, v0, u1, v1] of the canvas.
"""

from __future__ import annotations

import json
import sys

from PIL import Image, ImageChops, ImageFilter

QUALITY = 94
# Channel difference (0..255) above which a pixel counts as changed; render noise stays below it.
CHANGED = 14


def _rect(box, size) -> list[float]:
    w, h = size
    return [round(box[0] / w, 5), round(box[1] / h, 5), round(box[2] / w, 5), round(box[3] / h, 5)]


def _changed(a: Image.Image, b: Image.Image) -> Image.Image:
    """255 where any channel of `a` and `b` differs by more than CHANGED, else 0."""
    r, g, bl, al = ImageChops.difference(a, b).split()
    worst = ImageChops.lighter(ImageChops.lighter(r, g), ImageChops.lighter(bl, al))
    return worst.point(lambda p: 255 if p > CHANGED else 0)


def _soften(mask: Image.Image) -> Image.Image:
    return mask.filter(ImageFilter.MaxFilter(5)).filter(ImageFilter.GaussianBlur(0.8))


def _masked(im: Image.Image, mask: Image.Image) -> Image.Image:
    out = im.copy()
    out.putalpha(ImageChops.multiply(im.getchannel("A"), mask))
    return out


def crop(src: str, dst: str, pad: str, threshold: str, region: str = "") -> dict:
    im = Image.open(src).convert("RGBA")
    if region:
        # Keep only what lies inside the region (one of several things rendered in one frame).
        x0, y0, x1, y1 = (int(v) for v in region.split(","))
        window = Image.new("L", im.size, 0)
        window.paste(255, (max(0, x0), max(0, y0), min(im.width, x1), min(im.height, y1)))
        im.putalpha(ImageChops.multiply(im.getchannel("A"), window))
    box = im.getchannel("A").point(lambda p: 255 if p > int(threshold) else 0).getbbox() or (0, 0, *im.size)
    p = int(pad)
    box = (max(0, box[0] - p), max(0, box[1] - p), min(im.width, box[2] + p), min(im.height, box[3] + p))
    im.crop(box).save(dst, "WEBP", quality=QUALITY, method=6)
    return {"rect": _rect(box, im.size)}


def strip(dst: str, rows: str, gutter: str, region: str, *paths: str) -> dict:
    n_rows, g = int(rows), int(gutter)
    frames = [Image.open(p).convert("RGBA") for p in paths]
    per_row = len(frames) // n_rows
    assert per_row * n_rows == len(frames) and per_row > 1, "frames must fill the rows"
    size = frames[0].size
    mask = Image.new("L", size, 0)
    for r in range(n_rows):
        row = frames[r * per_row:(r + 1) * per_row]
        for frame in row[1:]:
            mask = ImageChops.lighter(mask, _changed(row[0], frame))
    x0, y0, x1, y1 = (int(v) for v in region.split(","))
    window = Image.new("L", size, 0)
    window.paste(255, (max(0, x0), max(0, y0), min(size[0], x1), min(size[1], y1)))
    mask = ImageChops.multiply(_soften(mask), window)
    box = mask.point(lambda p: 255 if p > 2 else 0).getbbox()
    assert box is not None, "nothing moves inside the region"
    cw, ch = box[2] - box[0], box[3] - box[1]
    atlas = Image.new("RGBA", (per_row * (cw + 2 * g), n_rows * (ch + 2 * g)), (0, 0, 0, 0))
    cell_mask = mask.crop(box)
    for i, frame in enumerate(frames):
        cell = _masked(frame.crop(box), cell_mask)
        atlas.paste(cell, ((i % per_row) * (cw + 2 * g) + g, (i // per_row) * (ch + 2 * g) + g))
    atlas.save(dst, "WEBP", quality=QUALITY, method=6)
    return {"rect": _rect(box, size), "cell": [cw, ch], "frames": per_row, "rows": n_rows, "gutter": g}


def diff(base: str, lit: str, dst: str, pad: str) -> dict:
    a, b = Image.open(base).convert("RGBA"), Image.open(lit).convert("RGBA")
    mask = _soften(_changed(a, b))
    box = mask.point(lambda p: 255 if p > 2 else 0).getbbox()
    assert box is not None, "the two states are identical"
    p = int(pad)
    box = (max(0, box[0] - p), max(0, box[1] - p), min(a.width, box[2] + p), min(a.height, box[3] + p))
    _masked(b, mask).crop(box).save(dst, "WEBP", quality=QUALITY, method=6)
    return {"rect": _rect(box, a.size)}


def _blur(a, sigma: float):
    """Gaussian blur of a float image (H, W, C): three box passes per axis, edges padded with zero."""
    import numpy as np

    w = max(1, round((4.0 * sigma * sigma + 1.0) ** 0.5)) | 1
    r = w // 2
    for axis in (0, 1):
        for _ in range(3):
            pad = [(0, 0)] * a.ndim
            pad[axis] = (r + 1, r)
            c = np.cumsum(np.pad(a, pad), axis=axis, dtype=np.float64)
            n = c.shape[axis]
            a = (np.take(c, range(w, n), axis=axis) - np.take(c, range(0, n - w), axis=axis)) / w
    return a


def bloom(path: str, threshold: str, strength: str) -> dict:
    """Light spill around what glows, written back to `path`. A pixel glows by how far its
    brightest channel is above `threshold` (0..255: emitters clip, lit paint does not). The spill
    is added inside the picture and, outside it, becomes a halo of the emitter's own colour.
    Computed in floating point: an 8-bit blur shows as contour lines in the halo's thin end."""
    import numpy as np

    im = Image.open(path).convert("RGBA")
    box = im.getchannel("A").getbbox()
    if box is None:
        return {"glowing_px": 0}
    m = 72
    box = (max(0, box[0] - m), max(0, box[1] - m), min(im.width, box[2] + m), min(im.height, box[3] + m))
    px = np.asarray(im.crop(box), dtype=np.float64) / 255.0
    rgb, alpha = px[..., :3], px[..., 3:]
    t = int(threshold) / 255.0
    glows = np.clip((rgb.max(axis=2, keepdims=True) - t) / (1.0 - t), 0.0, 1.0) * alpha
    if not glows.any():
        return {"glowing_px": 0}
    src = np.concatenate([rgb * glows, glows], axis=2)
    # A tight core, a body and a wide skirt: together they fall off like light in haze.
    spill = sum(_blur(src, sigma) * weight for sigma, weight in ((2.2, 0.50), (7.0, 0.32), (18.0, 0.18))) * float(strength)
    out_a = alpha + (1.0 - alpha) * np.clip(spill[..., 3:], 0.0, 1.0)
    out_rgb = np.clip((rgb * alpha + spill[..., :3]) / np.maximum(out_a, 1e-6), 0.0, 1.0)
    out = Image.fromarray((np.concatenate([out_rgb, out_a], axis=2) * 255.0 + 0.5).astype(np.uint8), "RGBA")
    im.paste(out, box[:2])
    im.save(path, "PNG")
    return {"glowing_px": int((glows > 0.0).sum())}

if __name__ == "__main__":
    print(json.dumps({"crop": crop, "strip": strip, "diff": diff, "bloom": bloom}[sys.argv[1]](*sys.argv[2:])))
