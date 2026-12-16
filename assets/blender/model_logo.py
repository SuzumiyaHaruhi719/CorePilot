"""CorePilot logo concepts as Endfield AIC emblems (round 1, 2026-11-21).

The six marks of branding/logo_concepts.py, built as objects: each stands on a facility plinth,
on a dark key plate with a ceramic backing and a yellow lip, its strokes in white ceramic and its
accent lit. Two of them are rebuilt in true depth instead of extruded from their drawing: the
stacked dies (D) are three real plates on posts, and the beacon (E) throws a beam of light.
The stage is the performance scene's: tiled ground that fades out, one hard spot, a cold rim.

Run (after `python branding/logo_concepts.py`, which writes the marks' geometry):
    blender --background --python assets/blender/model_logo.py
Writes .tmp/blender/previews/logo3d_r1.png (RGBA).
"""
from __future__ import annotations

import json
import math
import sys
from pathlib import Path

import bmesh
import bpy
from mathutils import Euler, Vector

SCRIPT_DIR = Path(__file__).resolve().parent
if str(SCRIPT_DIR) not in sys.path:
    sys.path.insert(0, str(SCRIPT_DIR))

import aic_kit as k  # noqa: E402
import common_studio as cs  # noqa: E402
import model_perf as mp  # noqa: E402
from aic_kit import Unit, box, cyl, octa  # noqa: E402

MARKS = json.loads((cs.REPO_ROOT / "branding" / "logo-concepts-r1.json").read_text(encoding="utf-8"))
OUT = cs.PREVIEW_OUT_DIR / "logo3d_r1.png"

# A mark's 96-unit box is 1.5 wide in the world.
S = 1.5 / 96.0
PLINTH = (2.5, 2.5, 0.20)
PLATE = 0.93          # half side of the key plate
PLATE_CUT = 0.30      # its one cut corner (top right, as on every Endfield plate)
PLATE_H = 0.07
# Height of a stroke above the plate, by role; the ink lies on the yellow.
RISE = {"fg": 0.11, "y": 0.17, "mid": 0.05}
# The accent is enamel that glows a little: lit, and still shaded so its depth reads.
MAT = {"fg": "ceramic", "y": "logo_yellow", "mid": "ceramic_grey", "ink": "die"}
# Nearer and lower than the performance scene's camera: the six emblems fill the frame.
CAM_LOC = (-1.0, -12.6, 7.7)
CAM_TARGET = (0.0, 0.45, 0.30)
# Where each emblem stands, back row first, and how far it turns toward the camera.
PLACES = {"A": (-3.7, 2.45, 7.0), "B": (0.0, 2.45, 0.0), "C": (3.7, 2.45, -7.0),
          "D": (-3.7, -1.0, 9.0), "E": (0.0, -1.0, 0.0), "F": (3.7, -1.0, -9.0)}


def world(p) -> tuple[float, float]:
    """A point of a mark's drawing (y down) on the plate (y away from the viewer)."""
    return ((p[0] - 48.0) * S, (48.0 - p[1]) * S)


def slab(u: Unit, name: str, rings, z0: float, h: float, mat: str, bevel: float = 0.010):
    """A prism over a polygon (one ring), or over a frame (an outer and an inner ring of the same
    length, corner for corner)."""
    mesh = bpy.data.meshes.new(f"{u.name}_{name}_Mesh")
    bm = bmesh.new()
    bot = [[bm.verts.new((x, y, 0.0)) for x, y in ring] for ring in rings]
    top = [[bm.verts.new((x, y, h)) for x, y in ring] for ring in rings]
    if len(rings) == 1:
        bm.faces.new(bot[0])
        bm.faces.new(top[0])
    else:
        n = len(rings[0])
        for layer in (bot, top):
            for i in range(n):
                j = (i + 1) % n
                bm.faces.new([layer[0][i], layer[0][j], layer[1][j], layer[1][i]])
    for b, t in zip(bot, top):
        n = len(b)
        for i in range(n):
            j = (i + 1) % n
            bm.faces.new([b[i], b[j], t[j], t[i]])
    bmesh.ops.recalc_face_normals(bm, faces=bm.faces)
    bm.to_mesh(mesh)
    bm.free()
    obj = bpy.data.objects.new(f"{u.name}_{name}", mesh)
    obj.location = Vector((0.0, 0.0, z0))
    cs.link_obj(obj, u.col)
    cs.assign_mat(obj, u.mats[mat])
    cs._apply_smooth_and_bevel(obj, bevel=bevel, segments=2)
    return u.add(obj)


def square(half: float, turn_deg: float = 0.0):
    a = math.radians(turn_deg)
    return [(x * math.cos(a) - y * math.sin(a), x * math.sin(a) + y * math.cos(a))
            for x, y in ((-half, -half), (half, -half), (half, half), (-half, half))]


def hexagon(r: float):
    return [(r * math.cos(math.radians(a)), r * math.sin(math.radians(a))) for a in range(0, 360, 60)]


def light_column(u: Unit, name: str, r0: float, r1: float, h: float, z0: float, mat) -> None:
    """A cone of light standing on z0 (its material fades with the object's own z)."""
    def cone(bm):
        made = bmesh.ops.create_cone(bm, cap_ends=False, segments=40, radius1=r0, radius2=r1, depth=h)
        bmesh.ops.translate(bm, verts=made["verts"], vec=(0.0, 0.0, h * 0.5))

    obj = mp.plain_mesh(f"{u.name}_{name}", u.col, cone, loc=(0.0, 0.0, z0))
    cs.assign_mat(obj, mat)
    mp.ghost(obj)
    u.add(obj)


def build_emblem(mats, col, mark: dict, beam) -> Unit:
    code = mark["code"]
    u = Unit(f"logo{code}", col, mats)
    deck = k.plinth(u, "plinth", *PLINTH)
    # The key plate: a ceramic backing shifted from under it, the dark face with its cut corner,
    # the yellow lip along the front.
    cut = [(-PLATE, -PLATE), (PLATE, -PLATE), (PLATE, PLATE - PLATE_CUT), (PLATE - PLATE_CUT, PLATE), (-PLATE, PLATE)]
    slab(u, "backing", [[(x + 0.07, y - 0.07) for x, y in cut]], deck, 0.035, "ceramic", bevel=0.012)
    slab(u, "plate", [cut], deck + 0.035, PLATE_H, "slate_top", bevel=0.014)
    box(u, "lip", (PLATE * 2 - 0.10, 0.022, 0.018), (0.0, -PLATE - 0.004, deck + 0.035 + PLATE_H * 0.5), "glow_hot", bevel=0.003)
    z = deck + 0.035 + PLATE_H
    if code == "D":
        # Three dies on posts, the top one lit, its core set into it.
        t, gap = 0.06, 0.075
        for i, mat in enumerate(("frame", "ceramic", "logo_yellow")):
            zi = z + i * (t + gap)
            slab(u, f"die{i}", [square(0.50, 45.0)], zi, t, mat, bevel=0.012)
            if i < 2:
                for j, (px, py) in enumerate(square(0.30, 45.0)):
                    cyl(u, f"post{i}{j}", 0.030, gap, (px, py, zi + t + gap * 0.5), "steel", bevel=0.002, verts=20)
        slab(u, "core", [square(0.20, 45.0)], z + 2 * (t + gap) + t, 0.010, "die", bevel=0.003)
    elif code == "E":
        # The beacon: a hexagonal curb, a dark floor, the core block, and the light it throws.
        slab(u, "curb", [hexagon(0.74), hexagon(0.58)], z, 0.12, "ceramic", bevel=0.012)
        slab(u, "floor", [hexagon(0.58)], z, 0.02, "die", bevel=0.0)
        slab(u, "core", [square(0.17, 45.0)], z + 0.02, 0.20, "logo_yellow", bevel=0.010)
        light_column(u, "beam", 0.10, 0.045, 1.05, z + 0.22, beam["veil"])
        light_column(u, "ray", 0.014, 0.008, 0.90, z + 0.22, beam["ray"])
    else:
        rise = dict(RISE)
        if code == "C":
            rise["y"] = 0.05   # the lip under the letters lies low
        for i, shape in enumerate(mark["shapes"]):
            rings = [[world(p) for p in ring] for ring in shape["rings"]]
            role = shape["role"]
            if role == "ink":
                slab(u, f"s{i}", rings, z + rise["y"], 0.010, MAT[role], bevel=0.003)
            else:
                slab(u, f"s{i}", rings, z, rise[role], MAT[role], bevel=0.010 if role != "mid" else 0.004)
    x, y, yaw = PLACES[code]
    u.place((x, y, 0.0), yaw_deg=yaw)
    return u


def floor_marks(u: Unit, mat, x: float, y: float) -> None:
    """A square of light on the ground around a plinth, open at its sides, with corner ticks."""
    half, z = 1.62, 0.004
    for sx in (-1, 1):
        for sy in (-1, 1):
            for dx, dy, w, d in ((-0.30 * sx, 0.0, 0.60, 0.012), (0.0, -0.30 * sy, 0.012, 0.60)):
                obj = box(u, f"m{x}{y}{sx}{sy}{w}", (w, d, 0.002), (x + sx * half + dx, y + sy * half + dy, z), "slate", bevel=0.0)
                cs.assign_mat(obj, mat)
                mp.ghost(obj)


def main() -> None:
    cs.ensure_dirs()
    scene = cs.reset_scene()
    cs.configure_cycles_optix(scene, mp.CANVAS_W, mp.CANVAS_H, samples=96)
    k.apply_look(scene)
    mats = k.aic_materials()
    mats["logo_yellow"] = k._pbr("Logo_Yellow", 0xFFF100, rough=0.36, coat=0.35, dirt=0.3, bevel=0.008,
                                 emit=0xFFF100, strength=0.55)
    col = cs.new_collection("Logo")
    beam = {"veil": mp.veil("Logo_beam", 0xFFF58A, 0.92, 0.80, 1.05, power=1.3, soft=True),
            "ray": mp.emitter("Logo_ray", 0xFFF58A, 3.4)}
    floor = mp.emitter("Logo_floor", 0x72E3FF, 1.25)

    def grid(bm):
        bmesh.ops.create_grid(bm, x_segments=1, y_segments=1, size=24.0)

    ground = mp.plain_mesh("Ground", col, grid)
    cs.assign_mat(ground, mp.ground_mat("Logo_Ground", 0x23272C, 0x2A2F35, 0x08090A))

    stage = Unit("stage", col, mats)
    for mark in MARKS:
        build_emblem(mats, col, mark, beam)
        x, y, _ = PLACES[mark["code"]]
        floor_marks(stage, floor, x, y)

    # The performance scene's dark stage: one hard spot from the top left, a cold rim from behind.
    lcol = k.setup_lighting(scene, "dark", scale=1.45, center=(0.0, 0.5, 0.35))
    for obj in list(lcol.objects):
        bpy.data.objects.remove(obj, do_unlink=True)
    bg = scene.world.node_tree.nodes.get("Background")
    bg.inputs["Color"].default_value = (0.30, 0.40, 0.58, 1.0)
    bg.inputs["Strength"].default_value = 0.10
    aim = (0.2, 0.7, 0.4)
    mp.lamp(lcol, "Key", "SPOT", (-6.8, -7.2, 11.5), aim, 11500.0, (1.0, 0.975, 0.93),
            spot_size=math.radians(35.0), spot_blend=0.90, shadow_soft_size=0.55)
    mp.lamp(lcol, "Rim", "AREA", (2.6, 13.0, 5.6), (0.0, 0.6, 0.9), 620.0, (0.70, 0.86, 1.0), shape="RECTANGLE", size=9.0, size_y=1.6)
    mp.lamp(lcol, "Kick", "AREA", (-10.0, 2.5, 2.4), (0.0, 0.8, 0.7), 420.0, (0.78, 0.90, 1.0), shape="RECTANGLE", size=3.0, size_y=3.0)
    mp.lamp(lcol, "Fill", "AREA", (7.5, -9.0, 4.5), aim, 380.0, (0.90, 0.94, 1.0), shape="RECTANGLE", size=6.0, size_y=4.0)
    for code, (x, y, _) in PLACES.items():
        mp.lamp(lcol, f"Glow{code}", "POINT", (x, y - 0.2, 1.05), None, 16.0, (1.0, 0.90, 0.30), shadow_soft_size=0.10)

    cs.setup_camera(scene, CAM_LOC, CAM_TARGET, lens_mm=mp.CAM_LENS)
    scene.render.image_settings.file_format = "PNG"
    scene.render.image_settings.color_mode = "RGBA"
    scene.render.filepath = str(OUT)
    bpy.ops.render.render(write_still=True)
    mp.tool("bloom", OUT, *mp.BLOOM["dark"])
    print("LOGO3D", OUT)


ICON_OUT = cs.PREVIEW_OUT_DIR / "logo3d_icon.png"


def icon() -> None:
    """The app icon: mark D alone, the stacked dies, seen straight on from above the front so the
    plates read as the mark's three rhombi. Thicker plates than the emblem's: it must hold at 16 px.
    Writes .tmp/blender/previews/logo3d_icon.png (1024 x 1024, RGBA); branding/make_icon.py packs it."""
    cs.ensure_dirs()
    scene = cs.reset_scene()
    cs.configure_cycles_optix(scene, 1024, 1024, samples=128)
    k.apply_look(scene, exposure=0.0)
    mats = k.aic_materials()
    # No clear coat on the icon: a coated top throws the key light back as a white patch, and the
    # plate must stay the brand yellow across its whole face.
    mats["logo_yellow"] = k._pbr("Logo_IconYellow", 0xFFF100, rough=0.58, coat=0.0, dirt=0.2, bevel=0.010,
                                 emit=0xFFF100, strength=0.50)
    # A mid grey, not graphite: the lowest plate must show on a dark taskbar and on a light one.
    mats["logo_graphite"] = k._pbr("Logo_IconGrey", 0x6E737A, metallic=0.35, rough=0.46, dirt=0.25, bevel=0.010)
    col = cs.new_collection("Icon")
    u = Unit("icon", col, mats)
    t, gap, half = 0.13, 0.12, 0.56
    for i, mat in enumerate(("logo_graphite", "ceramic", "logo_yellow")):
        zi = i * (t + gap)
        slab(u, f"die{i}", [square(half, 45.0)], zi, t, mat, bevel=0.022)
        if i < 2:
            for j, (px, py) in enumerate(square(0.34, 45.0)):
                cyl(u, f"post{i}{j}", 0.040, gap, (px, py, zi + t + gap * 0.5), "steel", bevel=0.003, verts=24)
    top = 2 * (t + gap) + t
    slab(u, "core", [square(0.215, 45.0)], top, 0.014, "die", bevel=0.004)

    centre = (0.0, 0.0, top * 0.5)
    k.setup_lighting(scene, "dark", scale=0.42, center=centre)
    elev = math.radians(34.0)
    dist = 8.0
    cs.setup_camera(scene, (0.0, -math.cos(elev) * dist, centre[2] + math.sin(elev) * dist), centre, ortho_scale=1.84)
    scene.render.image_settings.file_format = "PNG"
    scene.render.image_settings.color_mode = "RGBA"
    scene.render.filepath = str(ICON_OUT)
    bpy.ops.render.render(write_still=True)
    print("LOGO3D_ICON", ICON_OUT)


if __name__ == "__main__":
    if "icon" in mp.ARGS:
        icon()
    else:
        main()
