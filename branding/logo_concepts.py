"""CorePilot logo concepts, round 1 (2026-11-21): six marks, each on the dark and the light plate.

One shape list per mark feeds both outputs, so the PNG preview is the SVG's geometry:
  branding/logo-concepts-r1.svg   the sheet (also what the chat widget shows)
  branding/logo-concepts-r1.png   a raster preview
Colours are the tokens of design-system/MASTER.md: yellow #FFF100, ink #191919, plate #EEEEEE.
Run: python branding/logo_concepts.py
"""
import math
import os

from PIL import Image, ImageDraw

HERE = os.path.dirname(os.path.abspath(__file__))
YELLOW, INK, PLATE = "#FFF100", "#191919", "#EEEEEE"
MID = {"dark": "#5C5C5C", "light": "#B4B4B4"}


def rot(pts, deg, c=(48, 48)):
    a = math.radians(deg)
    return [(c[0] + (x - c[0]) * math.cos(a) - (y - c[1]) * math.sin(a),
             c[1] + (x - c[0]) * math.sin(a) + (y - c[1]) * math.cos(a)) for x, y in pts]


def rect(x, y, w, h):
    return [(x, y), (x + w, y), (x + w, y + h), (x, y + h)]


def arc_band(cx, cy, r, width, a0, a1, steps=48):
    """A ring segment from a0 to a1 degrees (0 = east, clockwise) as one polygon."""
    outer = [(cx + (r + width / 2) * math.cos(math.radians(a0 + (a1 - a0) * i / steps)),
              cy + (r + width / 2) * math.sin(math.radians(a0 + (a1 - a0) * i / steps))) for i in range(steps + 1)]
    inner = [(cx + (r - width / 2) * math.cos(math.radians(a0 + (a1 - a0) * i / steps)),
              cy + (r - width / 2) * math.sin(math.radians(a0 + (a1 - a0) * i / steps))) for i in range(steps, -1, -1)]
    return outer + inner


def frame(pts, width):
    """The outline of a convex polygon as a band `width` wide, drawn inside it (one polygon with a hole)."""
    n = len(pts)
    cx = sum(p[0] for p in pts) / n
    cy = sum(p[1] for p in pts) / n
    edges = []
    for i in range(n):
        (x1, y1), (x2, y2) = pts[i], pts[(i + 1) % n]
        dx, dy = x2 - x1, y2 - y1
        length = math.hypot(dx, dy)
        nx, ny = -dy / length, dx / length
        if (cx - x1) * nx + (cy - y1) * ny < 0:
            nx, ny = -nx, -ny
        edges.append(((x1 + nx * width, y1 + ny * width), (dx, dy)))
    inner = []
    for i in range(n):
        (p, d), (q, e) = edges[i - 1], edges[i]
        t = ((q[0] - p[0]) * e[1] - (q[1] - p[1]) * e[0]) / (d[0] * e[1] - d[1] * e[0])
        inner.append((p[0] + d[0] * t, p[1] + d[1] * t))
    return ("hole", pts, inner)


# Every mark lives in a 96 x 96 box. Roles: fg = the plate's ink, y = yellow, mid = grey.
MARKS = []

# A. The die and the heading: a chip with Endfield's one cut corner, a pilot's heading arrow inside.
die = [(8, 8), (64, 8), (88, 32), (88, 88), (8, 88)]
MARKS.append(("A", "芯片与航向", [
    (frame(die, 7), "fg"),
    (("poly", rot([(48, 22), (68, 70), (48, 58), (28, 70)], 45)), "y"),
]))

# B. The orbit: the hub's ring with its ticks, open toward the heading, a core in the middle.
ticks = [("poly", rot(rect(46.5, 2, 3, 8), a)) for a in range(0, 360, 30) if a not in (30, 60)]
MARKS.append(("B", "中枢环", [
    (("poly", arc_band(48, 48, 31, 7, -8, 262)), "fg"),
    *[(t, "mid") for t in ticks],
    (("poly", rot(rect(37, 37, 22, 22), 45)), "y"),
    (("poly", rot(rect(44.5, 6, 7, 16), 45)), "y"),
]))

# C. The monogram: C and P cut from one square stroke, the yellow lip of the key under them.
s = 11
MARKS.append(("C", "CP 字标", [
    (("poly", rect(6, 14, 40, s)), "fg"), (("poly", rect(6, 14, s, 58)), "fg"), (("poly", rect(6, 61, 40, s)), "fg"),
    (("poly", rect(54, 14, s, 58)), "fg"), (("poly", rect(54, 14, 36, s)), "fg"),
    (("poly", rect(79, 14, s, 33)), "fg"), (("poly", rect(54, 36, 36, s)), "fg"),
    (("poly", [(9, 80), (90, 80), (90, 86), (7.3, 86)]), "y"),
]))

# D. The stack: two dies, the upper one lit: the 3D V-Cache layer the app was built around.
top = [(48, 14), (88, 34), (48, 54), (8, 34)]
MARKS.append(("D", "堆叠晶片", [
    (("poly", [(x, y + 30) for x, y in top]), "mid"),
    (("poly", [(x, y + 15) for x, y in top]), "fg"),
    (("poly", top), "y"),
    (("poly", [(48, 26), (64, 34), (48, 42), (32, 34)]), "ink"),
]))

# E. The beacon: the protocol core of the scene, a hexagonal base and the light that rises from it.
hexa = [(48 + 34 * math.cos(math.radians(a)), 56 + 34 * math.sin(math.radians(a))) for a in range(0, 360, 60)]
MARKS.append(("E", "协议核心", [
    (frame(hexa, 7), "fg"),
    (("poly", rect(44, 4, 8, 52)), "y"),
    (("poly", rot(rect(40, 48, 16, 16), 45, (48, 56))), "y"),
]))

# F. The bracket name: Endfield's bracketed title with its one highlighted block, slanted 12 in 42.
MARKS.append(("F", "括号词块", [
    (("poly", rect(6, 18, 8, 60)), "fg"), (("poly", rect(6, 18, 20, 8)), "fg"), (("poly", rect(6, 70, 20, 8)), "fg"),
    (("poly", rect(82, 18, 8, 60)), "fg"), (("poly", rect(70, 18, 20, 8)), "fg"), (("poly", rect(70, 70, 20, 8)), "fg"),
    (("poly", [(36, 30), (68, 30), (60, 66), (28, 66)]), "y"),
    (("poly", [(46, 42), (56, 42), (53, 54), (43, 54)]), "ink"),
]))


def colour(role, mode):
    if role == "fg":
        return PLATE if mode == "dark" else INK
    if role == "y":
        return YELLOW
    if role == "ink":
        return INK
    return MID[mode]


TILE_W, TILE_H, GAP, LEFT, TOP, ROW = 148, 120, 12, 26, 20, 158


def layout():
    for i, (code, name, shapes) in enumerate(MARKS):
        row, col = divmod(i, 2)
        for k, mode in enumerate(("dark", "light")):
            x = LEFT + (col * 2 + k) * (TILE_W + GAP)
            y = TOP + row * ROW
            yield code, name, shapes, mode, x, y, k


def svg():
    out = ['<svg width="100%%" viewBox="0 0 680 %d" role="img" xmlns="http://www.w3.org/2000/svg">' % (TOP + 3 * ROW),
           "<title>CorePilot logo concepts</title>",
           "<desc>Six logo marks, each shown on a dark and a light plate.</desc>"]
    for code, name, shapes, mode, x, y, k in layout():
        bg = INK if mode == "dark" else PLATE
        out.append('<rect x="%d" y="%d" width="%d" height="%d" fill="%s"/>' % (x, y, TILE_W, TILE_H, bg))
        ox, oy = x + (TILE_W - 96) / 2, y + (TILE_H - 96) / 2
        for shape, role in shapes:
            fill = colour(role, mode)
            if shape[0] == "hole":
                d = "".join("M" + " L".join("%.1f %.1f" % (ox + px, oy + py) for px, py in ring) + " Z" for ring in shape[1:])
                out.append('<path d="%s" fill="%s" fill-rule="evenodd"/>' % (d, fill))
            else:
                pts = " ".join("%.1f,%.1f" % (ox + px, oy + py) for px, py in shape[1])
                out.append('<polygon points="%s" fill="%s"/>' % (pts, fill))
        if k == 0:
            out.append('<text class="ts" x="%d" y="%d">%s · %s</text>' % (x, y + TILE_H + 20, code, name))
    out.append("</svg>")
    return "\n".join(out)


def png(scale=4):
    w, h = 680 * scale, (TOP + 3 * ROW) * scale
    img = Image.new("RGB", (w, h), "#2A2A2A")
    d = ImageDraw.Draw(img)
    for code, name, shapes, mode, x, y, k in layout():
        bg = INK if mode == "dark" else PLATE
        d.rectangle([x * scale, y * scale, (x + TILE_W) * scale, (y + TILE_H) * scale], fill=bg)
        ox, oy = x + (TILE_W - 96) / 2, y + (TILE_H - 96) / 2
        for shape, role in shapes:
            fill = colour(role, mode)
            at = lambda ring: [((ox + px) * scale, (oy + py) * scale) for px, py in ring]
            if shape[0] == "hole":
                d.polygon(at(shape[1]), fill=fill)
                d.polygon(at(shape[2]), fill=bg)
            else:
                d.polygon(at(shape[1]), fill=fill)
    return img.resize((680 * 2, (TOP + 3 * ROW) * 2), Image.LANCZOS)


def marks_json():
    """The marks' geometry for assets/blender/model_logo.py (Blender's Python has no PIL to import this file with)."""
    import json

    out = []
    for code, name, shapes in MARKS:
        out.append({"code": code, "name": name,
                    "shapes": [{"role": role, "rings": [[list(p) for p in ring] for ring in shape[1:]]} for shape, role in shapes]})
    return json.dumps(out)


if __name__ == "__main__":
    with open(os.path.join(HERE, "logo-concepts-r1.json"), "w", encoding="utf-8") as f:
        f.write(marks_json())
    with open(os.path.join(HERE, "logo-concepts-r1.svg"), "w", encoding="utf-8") as f:
        f.write(svg())
    png().save(os.path.join(HERE, "logo-concepts-r1.png"))
    print("written", len(MARKS), "marks")
