"""AIC units, third generation.

The form language of the game's own facility models, studied in a model viewer and rebuilt from
nothing (no game mesh, texture or decal is used):

  - every unit stands on the common dark foundation (`aic_kit.plinth`);
  - the body is ONE big simple white volume (tower, cabinet, drum) with chamfered corners and fine
    seams; smaller dark and white blocks step down around its foot;
  - dark truss plates with X bracing, bolted, edged with white rails;
  - splayed struts with a yellow / black band;
  - an open bay that shows the working part (core blades, drive trays, fans);
  - one accent band that wraps the volume, lettering on a large white face, a mast.

Builders have the signature of the second generation (`aic_kit.build_*_unit`) and the same part
names (`cores`, `blades`, `fans`), so the scene scripts can swap them in.
"""

from __future__ import annotations

import math

from mathutils import Matrix, Vector

import common_studio as cs
from aic_kit import (
    FACE_ROT,
    R90,
    Face,
    Unit,
    _pbr,
    arrow,
    between,
    bolt,
    box,
    cyl,
    fan,
    hose,
    label,
    octa,
    plaque,
    plinth,
    ring,
    vent,
)

# ---------------------------------------------------------------------------
# Shared parts
# ---------------------------------------------------------------------------


def rail_plate(u: Unit, name: str, w: float, h: float, t: float = 0.05, rail: float = 0.04) -> None:
    """Truss plate in the local XY plane (w along X, h along Y, +Z outward), centred on the origin:
    a dark lattice with X bracing and hub discs, bolted corners, a white rail on each long edge."""
    bar = 0.05
    for sy in (-1, 1):
        box(u, f"{name}_H{sy}", (w, bar, t), (0.0, sy * (h * 0.5 - bar * 0.5), 0.0), "frame", bevel=0.006)
    for sx in (-1, 1):
        box(u, f"{name}_V{sx}", (bar, h, t), (sx * (w * 0.5 - bar * 0.5), 0.0, 0.0), "frame", bevel=0.006)
    box(u, f"{name}_Web", (w - 2 * bar, h - 2 * bar, t * 0.3), (0.0, 0.0, -t * 0.1), "recess", bevel=0.0)
    cells = max(1, round(h / (w * 1.15)))
    cell = (h - 2 * bar) / cells
    inner = w - 2 * bar
    ang = math.atan2(cell, inner)
    diag = math.hypot(cell, inner) * 0.96
    for i in range(cells):
        cy = -h * 0.5 + bar + cell * (i + 0.5)
        for s in (-1, 1):
            box(u, f"{name}_X{i}{s}", (diag, bar * 0.6, t * 0.7), (0.0, cy, 0.0), "frame", bevel=0.004, rot=(0.0, 0.0, s * ang))
        cyl(u, f"{name}_Hub{i}", bar * 0.62, t * 1.15, (0.0, cy, 0.0), "steel", verts=18)
        if i:
            box(u, f"{name}_Tie{i}", (inner, bar * 0.7, t * 0.8), (0.0, cy - cell * 0.5, 0.0), "frame", bevel=0.004)
    for sx in (-1, 1):
        box(u, f"{name}_Rail{sx}", (rail, h + 0.03, t + 0.035), (sx * (w * 0.5 + rail * 0.15), 0.0, 0.0), "ceramic", bevel=0.01)
        for sy in (-1, 1):
            bolt(u, f"{name}_B{sx}{sy}", 0.013, (sx * (w * 0.5 - bar * 0.5), sy * (h * 0.5 - bar * 0.5), t * 0.5))


def strut(u: Unit, name: str, p0, p1, r: float = 0.034) -> None:
    """Splayed leg from the foot `p0` to the body `p1`: dark tube, yellow / black band above the
    foot, a round foot pad."""
    between(u, name, p0, p1, r, "frame")
    a, b = Vector(p0), Vector(p1)
    d = b - a
    for i, (f0, f1, mat) in enumerate(((0.16, 0.25, "yellow"), (0.25, 0.31, "hazard_black"), (0.31, 0.40, "yellow"))):
        between(u, f"{name}_Band{i}", tuple(a + d * f0), tuple(a + d * f1), r * 1.14, mat)
    cyl(u, f"{name}_Foot", r * 2.1, 0.03, (p0[0], p0[1], p0[2] + 0.015), "frame", verts=20)
    cyl(u, f"{name}_Knee", r * 1.5, r * 2.4, tuple(b), "steel", rot=(R90, 0.0, math.atan2(d.y, d.x) + R90), verts=16)


def mast(u: Unit, name: str, loc, h: float, mat: str = "orange") -> None:
    """Blade antenna on a dark foot: accent-coloured shaft, white tip, a lamp that lights when active."""
    x, y, z = loc
    box(u, f"{name}_Base", (0.10, 0.10, 0.08), (x, y, z + 0.04), "frame", bevel=0.012)
    # part "mast": scene scripts leave it out of the pointer hit box (it is thin and tall).
    box(u, name, (0.05, 0.032, h), (x, y, z + 0.08 + h * 0.5), mat, bevel=0.006, part="mast")
    box(u, f"{name}_Tip", (0.055, 0.036, h * 0.18), (x, y, z + 0.08 + h * 1.09), "ceramic", bevel=0.006, part="mast")
    box(u, f"{name}_Lamp", (0.022, 0.038, 0.03), (x, y, z + 0.08 + h * 0.84), "line_off", bevel=0.0, lit="glow_hot", part="mast")


def band(u: Unit, name: str, sx: float, sy: float, cut: float, z: float, h: float = 0.07, mat: str = "yellow") -> None:
    """Accent stripe that wraps an octagonal volume of plan `sx` x `sy` at height `z` (centre)."""
    octa(u, name, sx + 0.012, sy + 0.012, h, cut, (0.0, 0.0, z), mat, bevel=0.004)


def seam_ring(u: Unit, name: str, sx: float, sy: float, cut: float, z: float) -> None:
    """Fine dark panel seam around an octagonal volume."""
    octa(u, name, sx + 0.004, sy + 0.004, 0.008, cut, (0.0, 0.0, z), "recess", bevel=0.0)


def lettering(u: Unit, name: str, text: str, size: float, face: Face, x: float = 0.0, y: float = 0.0,
              vertical: bool = False, mat: str = "frame") -> None:
    """Text printed on a face (reads bottom to top when `vertical`)."""
    with u.on(face, f"{name}_F"):
        label(u, name, text, size, (x, y, 0.002), rot=(0.0, 0.0, R90 if vertical else 0.0), mat=mat)


def _leaning(a: float, lean: float) -> tuple[float, float, float]:
    """Euler rotation of a plate whose local X is tangent to the circle at angle `a`, whose local Z
    points outward and up by `lean` (so the plate's top leans toward the axis)."""
    x = Vector((-math.sin(a), math.cos(a), 0.0))
    zv = Vector((math.cos(a) * math.cos(lean), math.sin(a) * math.cos(lean), math.sin(lean)))
    y = zv.cross(x)
    return tuple(Matrix((x, y, zv)).transposed().to_euler("XYZ"))


# ---------------------------------------------------------------------------
# Units
# ---------------------------------------------------------------------------


def port_hood(u: Unit, name: str, depth: float, width: float, height: float) -> list:
    """Hooded port, built in the current group's frame: +X is its mouth (where a belt comes in or
    goes out), z = 0 the floor it stands on. Two side walls, a back wall and a white roof around a
    dark cavity `height` tall; a yellow lip over the mouth; a light strip on the roof that turns
    white when the unit is active. Whatever enters it is hidden from above. Returns its parts."""
    t = 0.035
    return [
        box(u, f"{name}_L", (depth, t, height), (0.0, width * 0.5 - t * 0.5, height * 0.5), "frame", bevel=0.008),
        box(u, f"{name}_R", (depth, t, height), (0.0, -(width * 0.5 - t * 0.5), height * 0.5), "frame", bevel=0.008),
        box(u, f"{name}_Back", (t, width - 2 * t, height), (-depth * 0.5 + t * 0.5, 0.0, height * 0.5), "frame", bevel=0.006),
        box(u, f"{name}_Dark", (depth - t, width - 2 * t, 0.004), (t * 0.5, 0.0, 0.002), "recess", bevel=0.0),
        box(u, f"{name}_Roof", (depth + 0.02, width + 0.02, 0.03), (0.0, 0.0, height + 0.015), "ceramic", bevel=0.008),
        box(u, f"{name}_Lip", (0.014, width + 0.024, 0.028), (depth * 0.5 + 0.005, 0.0, height + 0.004), "yellow", bevel=0.003),
        box(u, f"{name}_Led", (depth * 0.26, width * 0.52, 0.006), (-depth * 0.10, 0.0, height + 0.031), "glow_yellow", bevel=0.0,
            lit="glow_white"),
    ]


def build_protocol_core(mats, col, loc, yaw_deg=45.0, scale=0.84, name="core") -> Unit:
    """Protocol core, the centre every belt runs to: a wide dark platform with brass ring inlays,
    four hooded intake ports and yellow corner triangles; above it a white core capsule hung
    inside a four-legged trussed tower with a yellow collar, a head block and a mast. The capsule's
    light ring is always on. Ports face the unit's own +X, +Y, -X, -Y; a port's mouth is flush with
    the edge of the base (radius 0.65), its cavity is centred on radius 0.545, and its floor is
    the top of the base (z = 0.13). Parts `port0` .. `port3` are the four hoods."""
    u = Unit(name, col, mats)
    mats.setdefault("brass", _pbr("AIC_Brass", 0xB8963A, metallic=0.85, rough=0.34, dirt=0.3, bevel=0.003))
    w = 1.30
    octa(u, "Base", w, w, 0.10, w * 0.22, (0.0, 0.0, 0.05), "frame", bevel=0.012)
    octa(u, "Deck", w - 0.08, w - 0.08, 0.03, w * 0.20, (0.0, 0.0, 0.115), "slate_top", bevel=0.006)
    z = 0.13
    ring(u, "BrassOut", 0.42, 0.40, 0.012, (0.0, 0.0, z + 0.004), "brass")
    ring(u, "BrassIn", 0.345, 0.325, 0.012, (0.0, 0.0, z + 0.004), "brass")
    for i in range(4):
        a = math.radians(90.0 * i)
        with u.group(f"Port{i}", (0.545 * math.cos(a), 0.545 * math.sin(a), z), (0.0, 0.0, a)):
            u.parts[f"port{i}"] = port_hood(u, f"Port{i}", 0.21, 0.34, 0.135)
        b = a + math.radians(45.0)
        arrow(u, f"Mark{i}", 0.15, (0.60 * math.cos(b), 0.60 * math.sin(b), z + 0.004), math.degrees(b), mat="yellow")
    lean = math.radians(15.0)
    for i in range(4):
        a = math.radians(45.0 + 90.0 * i)
        with u.group(f"Leg{i}", (0.335 * math.cos(a), 0.335 * math.sin(a), z + 0.52), _leaning(a, lean)):
            rail_plate(u, f"LegT{i}", 0.20, 1.04, t=0.04, rail=0.03)
    zt = z + 1.03
    cyl(u, "Collar", 0.27, 0.08, (0.0, 0.0, zt), "frame", verts=40)
    # `lit` parts light up when a product arrives (the scene renders that state as a pulse overlay).
    ring(u, "CollarBand", 0.28, 0.22, 0.03, (0.0, 0.0, zt + 0.03), "yellow", lit="glow_hot")
    ring(u, "Dock", 0.25, 0.19, 0.05, (0.0, 0.0, z + 0.03), "frame")
    cyl(u, "CapsuleTip", 0.09, 0.12, (0.0, 0.0, z + 0.17), "frame", verts=24)
    cyl(u, "Capsule", 0.17, 0.60, (0.0, 0.0, z + 0.53), "ceramic", bevel=0.02, verts=40)
    cyl(u, "CapsuleBand", 0.174, 0.10, (0.0, 0.0, z + 0.72), "yellow", bevel=0.003, verts=40, lit="glow_hot")
    # part "scan": the light ring `pose_core` runs up the capsule.
    ring(u, "CapsuleGlow", 0.176, 0.15, 0.028, (0.0, 0.0, z + 0.40), "glow_yellow", part="scan")
    ring(u, "CapsuleSeam", 0.172, 0.15, 0.006, (0.0, 0.0, z + 0.60), "recess")
    octa(u, "Head", 0.44, 0.44, 0.12, 0.11, (0.0, 0.0, zt + 0.10), "ceramic", bevel=0.012)
    box(u, "HeadCap", (0.24, 0.24, 0.04), (0.0, 0.0, zt + 0.18), "frame", bevel=0.008)
    mast(u, "Mast", (0.0, 0.0, zt + 0.20), 0.72)
    return u.place(loc, yaw_deg, scale)


def build_cpu_tower(mats, col, loc, yaw_deg=0.0, scale=1.0, name="cpu", cores=8) -> Unit:
    """Compute tower: a tall white tower with an open bay of core blades, a trussed pylon on its
    flank, a yellow band under the cap, a mast, and control blocks around its foot."""
    u = Unit(name, col, mats)
    z = plinth(u, "Pl", 1.70, 1.70, 0.20)
    tw, td, th, cut = 0.90, 0.78, 1.42, 0.11
    octa(u, "Collar", tw + 0.10, td + 0.10, 0.12, cut + 0.02, (0.0, 0.0, z + 0.06), "frame", bevel=0.012)
    band(u, "CollarBand", tw + 0.10, td + 0.10, cut + 0.02, z + 0.10, h=0.026)
    zt = z + 0.12
    octa(u, "Tower", tw, td, th, cut, (0.0, 0.0, zt + th * 0.5), "ceramic", bevel=0.016)
    seam_ring(u, "SeamLo", tw, td, cut, zt + th * 0.10)
    seam_ring(u, "SeamHi", tw, td, cut, zt + th * 0.78)
    band(u, "Band", tw, td, cut, zt + th * 0.86, h=0.09)
    octa(u, "Cap", tw + 0.06, td + 0.06, 0.07, cut, (0.0, 0.0, zt + th + 0.035), "frame", bevel=0.012)
    octa(u, "CapTop", tw - 0.18, td - 0.18, 0.035, cut * 0.7, (0.0, 0.0, zt + th + 0.087), "ceramic_grey", bevel=0.008)
    top = Face((0.0, 0.0, zt + th + 0.105), FACE_ROT["t"], tw - 0.18, td - 0.18)
    with u.on(top, "Top"):
        vent(u, "TVent", 0.34, 0.26, 4, (0.08, 0.0, 0.0))

    south = Face((0.0, -td * 0.5, zt + th * 0.44), FACE_ROT["s"], tw - 2 * cut, th * 0.60)
    with u.on(south, "Bay"):
        bw, bh = south.w * 0.94, south.h
        box(u, "BayBed", (bw, bh, 0.06), (0.0, 0.0, -0.022), "recess", bevel=0.0)
        box(u, "BayHood", (bw + 0.07, 0.05, 0.05), (0.0, bh * 0.5 + 0.02, 0.012), "frame", bevel=0.008)
        box(u, "BaySill", (bw + 0.07, 0.07, 0.07), (0.0, -bh * 0.5 - 0.03, 0.02), "ceramic_grey", bevel=0.01)
        pitch = bw / cores
        for i in range(cores):
            x = -bw * 0.5 + pitch * (i + 0.5)
            box(u, f"Blade{i}", (pitch * 0.60, bh * 0.95, 0.034), (x, 0.0, 0.006), "ceramic_grey", bevel=0.004, part="cores")
            box(u, f"BladeLed{i}", (pitch * 0.20, bh * 0.46, 0.006), (x, bh * 0.14, 0.026), "line_off", bevel=0.0, lit="glow_yellow",
                part="leds")
            box(u, f"BladeTab{i}", (pitch * 0.34, bh * 0.05, 0.010), (x, -bh * 0.40, 0.026), "frame", bevel=0.002)

    lettering(u, "BandTag", "CPU-01", 0.058, Face((0.0, -(td + 0.012) * 0.5, zt + th * 0.86), FACE_ROT["s"], tw - 2 * cut, 0.09),
              x=-(tw - 2 * cut) * 0.22)
    east = Face((tw * 0.5, 0.0, zt + th * 0.5), FACE_ROT["e"], td - 2 * cut, th)
    lettering(u, "Tag", "CPU-01", 0.10, east, x=east.w * 0.08, y=-th * 0.10, vertical=True)
    with u.on(east, "EastDeco"):
        box(u, "Logo", (0.055, 0.055, 0.004), (-east.w * 0.28, th * 0.25, 0.002), "orange", bevel=0.0)
        vent(u, "EVent", east.w * 0.56, th * 0.09, 3, (0.0, -th * 0.37, 0.0))

    west = Face((-(tw * 0.5 + 0.10), 0.0, zt + 0.72), FACE_ROT["w"], 0.48, 1.44)
    with u.on(west, "Pylon"):
        rail_plate(u, "Truss", 0.48, 1.44)
    for i, f in enumerate((0.22, 0.78)):
        box(u, f"Tie{i}", (0.12, 0.07, 0.05), (-(tw * 0.5 + 0.05), 0.0, zt + 1.44 * f), "frame", bevel=0.008)
    mast(u, "Mast", (-(tw * 0.5) + 0.16, td * 0.5 - 0.16, zt + th + 0.07), 0.66)

    box(u, "Ctl", (0.30, 0.28, 0.38), (0.60, -0.56, z + 0.19), "frame", bevel=0.014)
    box(u, "CtlTop", (0.24, 0.22, 0.02), (0.60, -0.56, z + 0.39), "ceramic_grey", bevel=0.006)
    box(u, "CtlPlate", (0.14, 0.008, 0.07), (0.60, -0.701, z + 0.27), "orange", bevel=0.002)
    box(u, "CtlLed", (0.05, 0.008, 0.02), (0.60, -0.701, z + 0.34), "line_off", bevel=0.0, lit="glow_yellow")
    box(u, "Block", (0.40, 0.30, 0.22), (-0.50, -0.60, z + 0.11), "ceramic", bevel=0.014)
    box(u, "BlockTop", (0.30, 0.20, 0.03), (-0.50, -0.60, z + 0.235), "frame", bevel=0.006)
    box(u, "Step", (0.46, 0.20, 0.07), (0.05, -0.66, z + 0.035), "slate_top", bevel=0.008)
    hose(u, "Feed", [(0.60, -0.42, z + 0.30), (0.60, -0.30, z + 0.30), (0.52, -0.22, z + 0.20), (0.50, -0.20, zt + 0.05)], 0.022)
    plaque(u, "Plate", "COMPUTE", 0.30, 0.06, (0.05, -0.79, z))
    return u.place(loc, yaw_deg, scale)


def build_thermal_stack(mats, col, loc, yaw_deg=0.0, scale=1.0, name="thermal") -> Unit:
    """Cooling stack: a white drum with an orange foot band, held inside four leaning truss legs,
    a fan in the cap plate, a tall mast."""
    u = Unit(name, col, mats)
    z = plinth(u, "Pl", 1.70, 1.70, 0.20)
    cyl(u, "Seat", 0.52, 0.06, (0.0, 0.0, z + 0.03), "frame", bevel=0.01, verts=48)
    for i in range(8):
        a = math.radians(22.5 + 45.0 * i)
        bolt(u, f"SeatBolt{i}", 0.015, (0.47 * math.cos(a), 0.47 * math.sin(a), z + 0.06))
    zc = z + 0.06
    ch = 1.02
    cyl(u, "Core", 0.33, ch, (0.0, 0.0, zc + ch * 0.5), "ceramic", bevel=0.014, verts=56)
    cyl(u, "CoreBand", 0.336, ch * 0.24, (0.0, 0.0, zc + ch * 0.20), "orange", bevel=0.004, verts=56)
    ring(u, "CoreSeam", 0.334, 0.30, 0.008, (0.0, 0.0, zc + ch * 0.62), "recess")
    ring(u, "Glow", 0.338, 0.30, 0.022, (0.0, 0.0, zc + ch * 0.37), "line_off", lit="glow_yellow")
    for i in range(12):
        a = math.radians(30.0 * i)
        box(u, f"Rib{i}", (0.03, 0.012, ch * 0.20), (0.338 * math.cos(a), 0.338 * math.sin(a), zc + ch * 0.80), "ceramic_grey",
            bevel=0.002, rot=(0.0, 0.0, a))
    cyl(u, "Neck", 0.22, 0.10, (0.0, 0.0, zc + ch + 0.05), "frame", verts=32)
    zcap = zc + ch + 0.10
    octa(u, "Cap", 0.94, 0.94, 0.09, 0.20, (0.0, 0.0, zcap + 0.045), "ceramic", bevel=0.012)
    for s in (-1, 1):
        box(u, f"CapPatch{s}", (0.20, 0.11, 0.012), (s * 0.31, -0.30, zcap + 0.092), "orange", bevel=0.003)
        box(u, f"CapSlot{s}", (0.10, 0.03, 0.014), (s * 0.31, 0.32, zcap + 0.092), "recess", bevel=0.0)
    fan(u, "Fan", 0.27, (0.0, 0.0, zcap + 0.09), blades=9, depth=0.08)
    lean = math.radians(13.0)
    for i in range(4):
        a = math.radians(45.0 + 90.0 * i)
        ca, sa = math.cos(a), math.sin(a)
        with u.group(f"Leg{i}", (0.60 * ca, 0.60 * sa, z + 0.66), _leaning(a, lean)):
            rail_plate(u, f"LegT{i}", 0.36, 1.22)
        box(u, f"Foot{i}", (0.20, 0.34, 0.09), (0.76 * ca, 0.76 * sa, z + 0.045), "frame", bevel=0.012, rot=(0.0, 0.0, a))
        cyl(u, f"FootPin{i}", 0.055, 0.40, (0.76 * ca, 0.76 * sa, z + 0.11), "steel", rot=(R90, 0.0, a), verts=16)
        between(u, f"Brace{i}", (0.50 * ca, 0.50 * sa, zc + ch * 0.92), (0.30 * ca, 0.30 * sa, zc + ch * 0.92), 0.022, "steel")
    mast(u, "Mast", (0.34, 0.34, zcap + 0.085), 0.86)
    hose(u, "Cool", [(0.0, -0.33, zc + 0.52), (0.0, -0.52, zc + 0.52), (0.26, -0.66, zc + 0.30), (0.26, -0.66, z + 0.012)], 0.024)
    plaque(u, "Plate", "COOLING", 0.30, 0.06, (-0.10, -0.79, z))
    label(u, "Tag", "FAN-04", 0.05, (0.34, -0.79, z + 0.002))
    return u.place(loc, yaw_deg, scale)


def build_gpu_array(mats, col, loc, yaw_deg=0.0, scale=1.0, name="gpu") -> Unit:
    """Render array: a long white shroud with two fans in its face, carried between two trussed end
    plates on splayed struts, a yellow band with the tag, a fin stack on its back."""
    u = Unit(name, col, mats)
    z = plinth(u, "Pl", 2.00, 1.50, 0.20)
    bw, bd, bh = 1.40, 0.48, 0.80
    zb = z + 0.26
    for s in (-1, 1):
        end = Face((s * (bw * 0.5 + 0.07), 0.0, z + 0.60), FACE_ROT["e" if s > 0 else "w"], 0.66, 1.10)
        with u.on(end, f"End{s}"):
            rail_plate(u, f"EndT{s}", 0.66, 1.10)
        strut(u, f"LegA{s}", (s * 0.88, -0.56, z), (s * 0.60, -0.16, zb + 0.04))
        strut(u, f"LegB{s}", (s * 0.88, 0.56, z), (s * 0.60, 0.16, zb + 0.04))
    box(u, "Keel", (bw * 0.9, bd * 0.6, 0.08), (0.0, 0.0, zb - 0.03), "frame", bevel=0.012)
    box(u, "Shroud", (bw, bd, bh), (0.0, 0.0, zb + bh * 0.5), "ceramic", bevel=0.035)
    box(u, "Band", (bw + 0.012, bd + 0.012, 0.085), (0.0, 0.0, zb + bh * 0.885), "yellow", bevel=0.004)
    box(u, "Seam", (bw + 0.004, bd + 0.004, 0.008), (0.0, 0.0, zb + bh * 0.80), "recess", bevel=0.0)
    south = Face((0.0, -bd * 0.5, zb + bh * 0.40), FACE_ROT["s"], bw, bh * 0.76)
    with u.on(south, "Front"):
        r = 0.255
        for s in (-1, 1):
            cyl(u, f"Well{s}", r * 1.24, 0.05, (s * 0.37, 0.0, -0.018), "recess", bevel=0.0, verts=48)
            fan(u, f"Fan{s}", r, (s * 0.37, 0.0, 0.0), blades=9, depth=0.07, part="fans")
        box(u, "Mid", (0.085, south.h * 0.86, 0.03), (0.0, 0.0, 0.012), "frame", bevel=0.006)
        box(u, "MidLed", (0.028, south.h * 0.56, 0.008), (0.0, 0.0, 0.03), "line_off", bevel=0.0, lit="glow_yellow")
    tag = Face((0.0, -(bd + 0.012) * 0.5, zb + bh * 0.885), FACE_ROT["s"], bw, 0.085)
    lettering(u, "Tag", "GPU-02", 0.06, tag, x=-bw * 0.30)
    box(u, "Spine", (bw * 0.94, bd * 0.52, 0.05), (0.0, 0.03, zb + bh + 0.025), "frame", bevel=0.01)
    for i in range(11):
        box(u, f"Fin{i}", (0.022, bd * 0.44, 0.11), (-bw * 0.42 + i * bw * 0.084, 0.03, zb + bh + 0.10), "steel", bevel=0.002)
    for s in (-1, 1):
        hose(u, f"Pwr{s}", [(s * 0.30, bd * 0.5, zb + 0.30), (s * 0.30, bd * 0.5 + 0.14, zb + 0.30), (s * 0.34, 0.56, z + 0.20),
                            (s * 0.34, 0.56, z + 0.012)], 0.026)
    box(u, "Ctl", (0.26, 0.22, 0.26), (-0.66, -0.56, z + 0.13), "frame", bevel=0.012)
    box(u, "CtlPlate", (0.12, 0.008, 0.05), (-0.66, -0.671, z + 0.18), "orange", bevel=0.002)
    plaque(u, "Plate", "RENDER", 0.30, 0.06, (0.10, -0.68, z))
    return u.place(loc, yaw_deg, scale)


def build_disk_stash(mats, col, loc, yaw_deg=0.0, scale=1.0, name="disk", trays=4) -> Unit:
    """Storage stash: a white cabinet on four splayed struts, an open bay of drive trays, an orange
    stripe above its foot, the tag printed up its flank."""
    u = Unit(name, col, mats)
    z = plinth(u, "Pl", 1.70, 1.70, 0.20)
    cw, cd, chh, cut = 0.86, 0.76, 1.00, 0.09
    zc = z + 0.27
    for sx in (-1, 1):
        for sy in (-1, 1):
            strut(u, f"Leg{sx}{sy}", (sx * 0.60, sy * 0.56, z), (sx * 0.30, sy * 0.26, zc + 0.01), r=0.032)
    octa(u, "Belly", cw * 0.72, cd * 0.72, 0.10, cut, (0.0, 0.0, zc - 0.03), "frame", bevel=0.01)
    octa(u, "Cab", cw, cd, chh, cut, (0.0, 0.0, zc + chh * 0.5), "ceramic", bevel=0.016)
    band(u, "Stripe", cw, cd, cut, zc + 0.12, h=0.042, mat="orange")
    seam_ring(u, "Seam", cw, cd, cut, zc + chh * 0.82)
    octa(u, "Cap", cw - 0.12, cd - 0.12, 0.05, cut * 0.8, (0.0, 0.0, zc + chh + 0.025), "frame", bevel=0.01)
    south = Face((0.0, -cd * 0.5, zc + chh * 0.50), FACE_ROT["s"], cw - 2 * cut, chh * 0.54)
    with u.on(south, "Front"):
        fw, fh = south.w, south.h
        box(u, "BayBed", (fw * 0.94, fh, 0.05), (0.0, 0.0, -0.018), "recess", bevel=0.0)
        th = fh / trays
        for i in range(trays):
            y = -fh * 0.5 + th * (i + 0.5)
            tray = [
                box(u, f"Tray{i}", (fw * 0.86, th * 0.74, 0.026), (0.0, y, 0.004), "ceramic_grey", bevel=0.004, part="blades"),
                box(u, f"TrayGrip{i}", (fw * 0.24, th * 0.20, 0.008), (-fw * 0.20, y, 0.02), "recess", bevel=0.0),
                box(u, f"TrayLed{i}", (fw * 0.07, th * 0.26, 0.006), (fw * 0.29, y, 0.02), "line_off", bevel=0.0, lit="glow_yellow",
                    part="leds"),
            ]
            # part "tray<i>": what `pose_disk_stash` slides out together (i = 0 is the lowest tray).
            u.parts[f"tray{i}"] = tray
        cyl(u, "Lens", 0.034, 0.02, (-fw * 0.36, fh * 0.5 + chh * 0.10, 0.006), "glass", verts=20)
        ring(u, "LensRim", 0.046, 0.034, 0.014, (-fw * 0.36, fh * 0.5 + chh * 0.10, 0.004), "frame")
        label(u, "FrontTag", "DISK-03", 0.07, (fw * 0.12, fh * 0.5 + chh * 0.10, 0.002))
    east = Face((cw * 0.5, 0.0, zc + chh * 0.5), FACE_ROT["e"], cd - 2 * cut, chh)
    lettering(u, "Tag", "DISK-03", 0.085, east, x=east.w * 0.10, y=chh * 0.04, vertical=True)
    with u.on(east, "EastDeco"):
        box(u, "Handle", (0.03, chh * 0.20, 0.022), (-east.w * 0.30, chh * 0.22, 0.011), "frame", bevel=0.008)
        box(u, "Tab", (0.012, chh * 0.10, 0.006), (east.w * 0.42, -chh * 0.10, 0.003), "yellow", bevel=0.0)
    top = Face((0.0, 0.0, zc + chh + 0.05), FACE_ROT["t"], cw - 0.12, cd - 0.12)
    with u.on(top, "Top"):
        vent(u, "TVent", 0.36, 0.30, 5, (0.0, 0.0, 0.0))
    hose(u, "Trunk", [(0.18, cd * 0.5, zc + 0.30), (0.18, cd * 0.5 + 0.14, zc + 0.30), (0.22, 0.62, z + 0.20), (0.22, 0.62, z + 0.012)], 0.028)
    plaque(u, "Plate", "STORAGE", 0.30, 0.06, (0.0, -0.79, z))
    return u.place(loc, yaw_deg, scale)


def build_mem_bank(mats, col, loc, yaw_deg=0.0, scale=1.0, name="mem", sticks=4) -> Unit:
    """Memory bank: a long white cabinet whose open top bay holds upright memory boards with lit
    edges, a trussed plate on its east end, a yellow band with the tag, a short mast."""
    u = Unit(name, col, mats)
    z = plinth(u, "Pl", 1.70, 1.70, 0.20)
    cw, cd, ch, cut = 1.16, 0.72, 0.60, 0.08
    octa(u, "Collar", cw + 0.08, cd + 0.08, 0.08, cut, (0.0, 0.0, z + 0.04), "frame", bevel=0.01)
    zc = z + 0.08
    octa(u, "Cab", cw, cd, ch, cut, (0.0, 0.0, zc + ch * 0.5), "ceramic", bevel=0.016)
    seam_ring(u, "Seam", cw, cd, cut, zc + ch * 0.30)
    band(u, "Band", cw, cd, cut, zc + ch * 0.80, h=0.075)
    lettering(u, "Tag", "MEM-05", 0.052, Face((0.0, -(cd + 0.012) * 0.5, zc + ch * 0.80), FACE_ROT["s"], cw - 2 * cut, 0.075),
              x=-(cw - 2 * cut) * 0.26)
    top = zc + ch
    bw, bd = cw * 0.78, cd * 0.64
    box(u, "BayBed", (bw, bd, 0.05), (0.0, 0.0, top - 0.02), "recess", bevel=0.0)
    for sy in (-1, 1):
        box(u, f"BayRim{sy}", (bw + 0.05, 0.03, 0.03), (0.0, sy * (bd * 0.5 + 0.012), top + 0.012), "frame", bevel=0.006)
    pitch = bw / sticks
    for i in range(sticks):
        x = -bw * 0.5 + pitch * (i + 0.5)
        box(u, f"Stick{i}", (pitch * 0.26, bd * 0.86, 0.32), (x, 0.0, top + 0.15), "pcb", bevel=0.004, part="sticks")
        box(u, f"Spreader{i}", (pitch * 0.34, bd * 0.90, 0.07), (x, 0.0, top + 0.30), "ceramic_grey", bevel=0.008)
        box(u, f"StickLed{i}", (pitch * 0.10, bd * 0.62, 0.008), (x, 0.0, top + 0.339), "line_off", bevel=0.0, lit="glow_yellow")
    east = Face((cw * 0.5 + 0.07, 0.0, z + 0.50), FACE_ROT["e"], 0.56, 0.88)
    with u.on(east, "End"):
        rail_plate(u, "EndT", 0.56, 0.88)
    mast(u, "Mast", (-(cw * 0.5) + 0.12, cd * 0.5 - 0.12, top), 0.42)
    box(u, "Ctl", (0.26, 0.22, 0.26), (-0.60, -0.60, z + 0.13), "frame", bevel=0.012)
    box(u, "CtlPlate", (0.12, 0.008, 0.05), (-0.60, -0.711, z + 0.18), "orange", bevel=0.002)
    hose(u, "Bus", [(0.20, cd * 0.5, zc + 0.24), (0.20, cd * 0.5 + 0.14, zc + 0.24), (0.24, 0.64, z + 0.18), (0.24, 0.64, z + 0.012)], 0.026)
    plaque(u, "Plate", "MEMORY", 0.30, 0.06, (0.10, -0.79, z))
    return u.place(loc, yaw_deg, scale)


def build_net_relay(mats, col, loc, yaw_deg=0.0, scale=1.0, name="net") -> Unit:
    """Relay: a slim white column inside three leaning truss legs, a ring antenna with a lit rim
    under its head, an orange foot band, a tall mast."""
    u = Unit(name, col, mats)
    z = plinth(u, "Pl", 1.70, 1.70, 0.20)
    cyl(u, "Seat", 0.44, 0.06, (0.0, 0.0, z + 0.03), "frame", bevel=0.01, verts=40)
    zc = z + 0.06
    ch = 1.04
    cyl(u, "Column", 0.19, ch, (0.0, 0.0, zc + ch * 0.5), "ceramic", bevel=0.012, verts=40)
    cyl(u, "ColumnBand", 0.195, ch * 0.20, (0.0, 0.0, zc + ch * 0.18), "orange", bevel=0.004, verts=40)
    ring(u, "ColumnSeam", 0.193, 0.17, 0.008, (0.0, 0.0, zc + ch * 0.55), "recess")
    lean = math.radians(12.0)
    for i in range(3):
        a = math.radians(90.0 + 120.0 * i)
        ca, sa = math.cos(a), math.sin(a)
        with u.group(f"Leg{i}", (0.44 * ca, 0.44 * sa, z + 0.60), _leaning(a, lean)):
            rail_plate(u, f"LegT{i}", 0.26, 1.12, t=0.04, rail=0.03)
        box(u, f"Foot{i}", (0.18, 0.28, 0.08), (0.60 * ca, 0.60 * sa, z + 0.04), "frame", bevel=0.012, rot=(0.0, 0.0, a))
    zr = zc + ch * 0.86
    ring(u, "Dish", 0.50, 0.455, 0.05, (0.0, 0.0, zr), "ceramic")
    ring(u, "DishGlow", 0.452, 0.43, 0.022, (0.0, 0.0, zr), "line_off", lit="glow_yellow")
    for i in range(3):
        a = math.radians(30.0 + 120.0 * i)
        between(u, f"Spoke{i}", (0.19 * math.cos(a), 0.19 * math.sin(a), zr), (0.44 * math.cos(a), 0.44 * math.sin(a), zr), 0.014, "steel")
    octa(u, "Head", 0.36, 0.36, 0.12, 0.09, (0.0, 0.0, zc + ch + 0.06), "ceramic", bevel=0.012)
    box(u, "HeadCap", (0.20, 0.20, 0.04), (0.0, 0.0, zc + ch + 0.14), "frame", bevel=0.008)
    mast(u, "Mast", (0.0, 0.0, zc + ch + 0.16), 0.80)
    hose(u, "Trunk", [(0.0, -0.19, zc + 0.40), (0.0, -0.40, zc + 0.40), (0.24, -0.62, zc + 0.22), (0.24, -0.62, z + 0.012)], 0.022)
    plaque(u, "Plate", "RELAY", 0.30, 0.06, (-0.14, -0.79, z))
    label(u, "Tag", "NET-06", 0.05, (0.32, -0.79, z + 0.002))
    return u.place(loc, yaw_deg, scale)


def build_pwr_cell(mats, col, loc, yaw_deg=0.0, scale=1.0, name="pwr") -> Unit:
    """Power cell: two white capacitor drums on a dark cradle between trussed end plates, a bus bar
    with a yellow strip and the tag across their heads, a lit ring on each drum, feed hoses."""
    u = Unit(name, col, mats)
    z = plinth(u, "Pl", 1.70, 1.70, 0.20)
    box(u, "Cradle", (1.10, 0.62, 0.10), (0.0, 0.0, z + 0.05), "frame", bevel=0.012)
    zc = z + 0.10
    dh = 0.84
    for s in (-1, 1):
        x = s * 0.29
        cyl(u, f"Drum{s}", 0.245, dh, (x, 0.0, zc + dh * 0.5), "ceramic", bevel=0.014, verts=48)
        cyl(u, f"DrumBand{s}", 0.25, dh * 0.10, (x, 0.0, zc + dh * 0.78), "yellow", bevel=0.003, verts=48)
        ring(u, f"DrumGlow{s}", 0.251, 0.22, 0.022, (x, 0.0, zc + dh * 0.30), "line_off", lit="glow_yellow")
        ring(u, f"DrumSeam{s}", 0.248, 0.22, 0.008, (x, 0.0, zc + dh * 0.52), "recess")
        cyl(u, f"DrumCap{s}", 0.19, 0.05, (x, 0.0, zc + dh + 0.025), "frame", verts=36)
        cyl(u, f"Terminal{s}", 0.05, 0.07, (x, 0.0, zc + dh + 0.085), "steel", verts=20)
        end = Face((s * 0.64, 0.0, z + 0.58), FACE_ROT["e" if s > 0 else "w"], 0.58, 1.04)
        with u.on(end, f"End{s}"):
            rail_plate(u, f"EndT{s}", 0.58, 1.04)
    zb = zc + dh + 0.12
    box(u, "Bus", (0.86, 0.12, 0.06), (0.0, 0.0, zb + 0.03), "frame", bevel=0.01)
    box(u, "BusStrip", (0.86, 0.125, 0.012), (0.0, 0.0, zb + 0.066), "yellow", bevel=0.0)
    label(u, "Tag", "PWR-07", 0.05, (0.0, 0.0, zb + 0.073))
    mast(u, "Mast", (0.50, 0.26, z + 1.12), 0.46)
    for s in (-1, 1):
        hose(u, f"Feed{s}", [(s * 0.29, 0.245, zc + 0.20), (s * 0.29, 0.44, zc + 0.20), (s * 0.34, 0.62, z + 0.16), (s * 0.34, 0.62, z + 0.012)], 0.026)
    box(u, "Gauge", (0.30, 0.012, 0.10), (0.0, -0.316, z + 0.05), "glass", bevel=0.003)
    box(u, "GaugeLed", (0.22, 0.008, 0.02), (0.0, -0.324, z + 0.05), "line_off", bevel=0.0, lit="glow_yellow")
    plaque(u, "Plate", "POWER", 0.30, 0.06, (0.0, -0.79, z))
    return u.place(loc, yaw_deg, scale)


# ---------------------------------------------------------------------------
# Hero dressing: the facility's frame around a second-generation hero unit
# ---------------------------------------------------------------------------


def dress_hero(u: Unit, w: float, d: float, z: float, tag: str, gantry_h: float = 0.40, mast_h: float = 0.0,
               span: tuple[float, float] | None = None) -> None:
    """Add the facility frame to a placed hero unit whose foundation is `w` x `d` with its deck at
    `z` (all in the unit's own coordinates): a gantry along the back (north) edge made of two truss
    posts with white rails and a white beam with a yellow band and the tag, and (when `mast_h` > 0) a
    mast on its west post. `span` is the beam's extent along X (default: the whole edge less 0.15 at
    each end); a page that prints a readout above the back edge passes the part that stays clear of
    it. Everything stays behind the working parts, so nothing the page overlays is covered."""
    y = d * 0.5 - 0.07
    x0, x1 = span or (-(w * 0.5 - 0.15), w * 0.5 - 0.15)
    mid, bw = (x0 + x1) * 0.5, (x1 - x0) - 0.30
    pw = min(0.24, bw * 0.45)
    for s in (-1, 1):
        post = Face((mid + s * bw * 0.5, y, z + gantry_h * 0.5), FACE_ROT["n"], pw, gantry_h)
        with u.on(post, f"GantryPost{s}"):
            rail_plate(u, f"GantryT{s}", pw, gantry_h, t=0.045, rail=0.032)
    box(u, "GantryBeam", (bw + 0.30, 0.13, 0.11), (mid, y, z + gantry_h + 0.055), "ceramic", bevel=0.014)
    box(u, "GantryBand", (bw + 0.312, 0.142, 0.036), (mid, y, z + gantry_h + 0.062), "yellow", bevel=0.003)
    lettering(u, "GantryTag", tag, 0.03, Face((mid, y - 0.071, z + gantry_h + 0.062), FACE_ROT["s"], bw, 0.036), x=-bw * 0.30)
    box(u, "GantryLamp", (min(0.16, bw * 0.3), 0.012, 0.02), (mid + bw * 0.36, y - 0.066, z + gantry_h + 0.025), "line_off", bevel=0.0, lit="glow_yellow")
    if mast_h > 0.0:
        mast(u, "GantryMast", (mid - bw * 0.5, y, z + gantry_h + 0.11), mast_h)


# ---------------------------------------------------------------------------
# The production line: conveyors, products, and each unit's working motion
# ---------------------------------------------------------------------------

# Height of a conveyor's belt above the deck: level with the top of the protocol core's base at
# scale 1.05, so a product slides straight into a port.
BELT_TOP = 0.14
BELT_PITCH = 0.13
# Product colours are the hardware identity hues of the design system (MASTER.md 1.2).
ITEM_GLOW = {"cpu": ("glow_hot", 0xFFF100), "gpu": ("glow_data", 0x72E3FF), "disk": ("glow_magenta", 0xFF1AAC),
             "thermal": ("glow_fire", 0xF86038)}


def plinth_reach(w: float, d: float, local_deg: float) -> float:
    """Distance from the centre of a `w` x `d` plinth to its wall along a direction given in the
    plinth's own frame."""
    a = math.radians(local_deg)
    ca, sa = abs(math.cos(a)), abs(math.sin(a))
    return min(w * 0.5 / ca if ca > 1e-6 else math.inf, d * 0.5 / sa if sa > 1e-6 else math.inf)


def conveyor(u: Unit, name: str, p0, p1, z: float, width: float = 0.24) -> dict:
    """Conveyor from `p0` to `p1` (XY) standing on `z`: a dark bed on feet, orange side rails with
    a light line, a roller at each end and a rubber belt whose chevrons point at `p1`. Returns the
    handle `set_belt_phase` moves the chevrons with."""
    dx, dy = p1[0] - p0[0], p1[1] - p0[1]
    length = math.hypot(dx, dy)
    top = BELT_TOP
    marks = []
    first = len(u.objs)
    with u.group(f"{name}_Conv", ((p0[0] + p1[0]) * 0.5, (p0[1] + p1[1]) * 0.5, z), (0.0, 0.0, math.atan2(dy, dx))):
        feet = max(2, round(length / 0.26))
        for i in range(feet):
            x = -length * 0.5 + length * (i + 0.5) / feet
            box(u, f"{name}_Foot{i}", (0.05, width + 0.11, top - 0.05), (x, 0.0, (top - 0.05) * 0.5), "frame", bevel=0.006)
        box(u, f"{name}_Bed", (length, width + 0.05, 0.045), (0.0, 0.0, top - 0.032), "frame", bevel=0.006)
        rubber = box(u, name, (length - 0.012, width, 0.012), (0.0, 0.0, top - 0.006), "belt_rubber", bevel=0.0)
        for s in (-1, 1):
            y = s * (width * 0.5 + 0.028)
            box(u, f"{name}_Rail{s}", (length, 0.032, 0.052), (0.0, y, top - 0.004), "orange", bevel=0.006)
            box(u, f"{name}_Line{s}", (length - 0.05, 0.008, 0.004), (0.0, y, top + 0.023), "belt_edge", bevel=0.0)
            for e in (-1, 1):
                box(u, f"{name}_Cap{s}{e}", (0.05, 0.04, 0.062), (e * (length * 0.5 - 0.025), y, top - 0.002), "frame", bevel=0.006)
        for e in (-1, 1):
            cyl(u, f"{name}_Roll{e}", 0.02, width + 0.01, (e * (length * 0.5 - 0.02), 0.0, top - 0.021), "steel", rot=(R90, 0.0, 0.0), verts=16)
        for k in range(int(length / BELT_PITCH) + 2):
            marks.append(arrow(u, f"{name}_M{k}", width * 0.40, (0.0, 0.0, top + 0.0005), 0.0))
    conv = {"marks": marks, "belt": rubber, "objs": [o for o in u.objs[first:] if o.type == "MESH"], "length": length,
            "p0": p0, "p1": p1, "top": z + top}
    set_belt_phase(conv, 0.0)
    return conv


def set_belt_phase(conv: dict, phase: float) -> None:
    """Place a conveyor's chevrons `phase` (0..1) of one pitch along their travel. A chevron grows
    out of the belt's first roller and shrinks into its last one, so nothing pops at the ends."""
    half = conv["length"] * 0.5 - 0.05
    for k, mark in enumerate(conv["marks"]):
        x = -conv["length"] * 0.5 + (k - 0.5 + phase) * BELT_PITCH
        grow = max(0.0, min(1.0, (x + half) / (BELT_PITCH * 0.5), (half - x) / (BELT_PITCH * 0.5)))
        mark.location.x = x
        mark.scale = (max(grow, 1e-4), max(grow, 1e-4), 1.0 if grow > 0.0 else 1e-4)


def build_item(mats, col, kind: str, loc, yaw_deg: float = 0.0) -> Unit:
    """The product a unit puts on its belt, small enough to ride it (footprint under 0.17):
    cpu = compute ingot (white tray, glowing die), gpu = frame plate (dark slab, glowing face),
    disk = data cartridge (white case, glowing strip), thermal = coolant canister (white can,
    glowing band)."""
    mat, rgb = ITEM_GLOW[kind]
    if mat not in mats:
        # A dark body that emits its hue: the studio lights then add little white to it, so the
        # colour stays the identity colour instead of washing out.
        dim = sum(int(((rgb >> shift) & 0xFF) * 0.30) << shift for shift in (16, 8, 0))
        mats[mat] = _pbr(f"AIC_Item_{kind}", dim, rough=0.3, bevel=0.0, emit=rgb, strength=1.6)
    u = Unit(f"item_{kind}", col, mats)
    if kind == "cpu":
        box(u, "Tray", (0.150, 0.150, 0.034), (0.0, 0.0, 0.017), "ceramic", bevel=0.008)
        box(u, "Die", (0.096, 0.096, 0.020), (0.0, 0.0, 0.044), mat, bevel=0.0)
        for s in (-1, 1):
            box(u, f"Pin{s}", (0.012, 0.11, 0.006), (s * 0.062, 0.0, 0.037), "frame", bevel=0.0)
    elif kind == "gpu":
        box(u, "Slab", (0.165, 0.120, 0.030), (0.0, 0.0, 0.015), "frame", bevel=0.006)
        box(u, "Face", (0.128, 0.084, 0.008), (0.0, 0.0, 0.034), mat, bevel=0.0)
        box(u, "Edge", (0.012, 0.120, 0.034), (-0.076, 0.0, 0.017), "ceramic", bevel=0.003)
    elif kind == "disk":
        box(u, "Case", (0.155, 0.110, 0.056), (0.0, 0.0, 0.028), "ceramic", bevel=0.008)
        # The strip wraps over the top: the lens looks down on the belt.
        box(u, "Strip", (0.046, 0.114, 0.060), (-0.030, 0.0, 0.030), mat, bevel=0.0)
        box(u, "Label", (0.050, 0.070, 0.004), (0.040, 0.0, 0.058), "frame", bevel=0.0)
    else:
        cyl(u, "Can", 0.052, 0.100, (0.0, 0.0, 0.050), "ceramic", verts=28)
        cyl(u, "Band", 0.054, 0.044, (0.0, 0.0, 0.052), mat, bevel=0.0, verts=28)
        cyl(u, "Top", 0.042, 0.006, (0.0, 0.0, 0.103), mat, bevel=0.0, verts=28)
        cyl(u, "Cap", 0.030, 0.014, (0.0, 0.0, 0.110), "frame", verts=20)
    return u.place(loc, yaw_deg, 1.0)


def _rest(obj) -> Vector:
    """An object's own rest location, remembered the first time it is posed."""
    if "rest" not in obj:
        obj["rest"] = tuple(obj.location)
    return Vector(obj["rest"])


def pose_cpu_tower(u: Unit, frame: int, active: bool) -> None:
    """Working motion of the compute tower: one blade light runs across the bay (frame = which
    blade leads). Idle, the lights are off: the leader is bright with a yellow one behind it.
    Active, all lights are on: the leader is the one deep yellow among them."""
    u.set_active(active)
    leds = u.parts["leds"]
    head, tail = leds[frame % len(leds)], leds[(frame - 1) % len(leds)]
    if not active:
        cs.assign_mat(tail, u.mats["glow_hot"])
    cs.assign_mat(head, u.mats["glow_hot" if active else "glow_yellow"])


def pose_fans(u: Unit, frame: int, frames: int, active: bool, blades: int = 9) -> None:
    """Working motion of a fan unit: the rotors turn one blade pitch over `frames` frames."""
    u.set_active(active)
    u.spin(-2.0 * math.pi / blades * frame / frames)


def pose_disk_stash(u: Unit, frame: int, active: bool, trays: int = 4) -> None:
    """Working motion of the storage stash: the trays are pulled one after another, top first,
    each for two frames (out, half way back) with its light on."""
    u.set_active(active)
    pulled = trays - 1 - (frame // 2) % trays
    for i in range(trays):
        out = (0.034, 0.016)[frame % 2] if i == pulled else 0.0
        for obj in u.parts[f"tray{i}"]:
            obj.location = _rest(obj) + Vector((0.0, 0.0, out))
    cs.assign_mat(u.parts["leds"][pulled], u.mats["glow_hot" if active else "glow_yellow"])


def pose_core(u: Unit, frame: int, frames: int, active: bool) -> None:
    """Working motion of the protocol core: its light ring runs up the capsule."""
    u.set_active(active)
    for obj in u.parts["scan"]:
        obj.location = _rest(obj) + Vector((0.0, 0.0, 0.26 * frame / frames - 0.08))
