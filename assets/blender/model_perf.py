"""CorePilot performance page diorama (Blender 5.3 Cycles), fourth generation: the Control Nexus as
a lit stage with a production line. Six units in the form language of the game's facilities
(`aic_units_v3.py`) stand around a protocol core on a stepped dais; each sends its own product up a
climbing conveyor into the core. The deck stands on a tiled ground that one spot lights and that
fades into the page. Relay links, floor projections, the beam over the core and the selection
cages are holograms: light without a body.

Written to `crates/corepilot-ui/assets/models/` (one 1680 x 1120 canvas; every sprite in both
themes, `{m}` = light | dark):
  - `perf_base_{m}.webp`: ground, deck and dais, with every contact shadow and the floor
    projections baked in
  - `perf_{id}_{idle,active}_{m}.webp`: each unit alone; `perf_{id}_anim_{m}.webp`: its working
    motion (row 0 idle, row 1 active)
  - `perf_belt_{id}_{m}.webp`: that unit's conveyor alone; `perf_belt_{id}_anim_{m}.webp`: its
    moving chevrons
  - `perf_port_{id}_{m}.webp`: that unit's output port, the hood its products come out of
  - `perf_item_{id}_{m}.webp`: that unit's product, as it looks half way up its conveyor
  - `perf_core_{m}.webp`: the protocol core alone; `perf_core_pulse_{m}.webp`: what lights up on
    it when a product arrives; `perf_core_anim_{m}.webp`: its working motion;
    `perf_core_ports_{m}.webp`: its intake hoods that are drawn over the products entering them
  - `perf_links_{m}.webp`: the six relay links, mast to core mast
  - `perf_holo_{m}.webp`: the beam and the two rings over the core; `perf_holo_anim_{m}.webp`:
    the rings turning
  - `perf_cage_{id}_{m}.webp`: the selection cage of a unit
  - `perf_meta.json`: rects, hit boxes, callout anchors, belt paths, link ends and timings

The page paints back to front: base; cpu, disk, mem, pwr; the back conveyors (cpu, disk), their
products, their output ports; core; the other conveyors, their products, their output ports, the
core's near intake hoods; gpu, net; then the light: the selected unit's cage, the links, the holo.

    blender --background --python assets/blender/model_perf.py                  (everything)
    blender --background --python assets/blender/model_perf.py -- look [mode] [samples]
                                           (one whole frame per theme into .tmp/blender/previews)
"""

from __future__ import annotations

import json
import math
import subprocess
import sys
from pathlib import Path

import bmesh
import bpy
from mathutils import Euler, Vector

SCRIPT_DIR = Path(__file__).resolve().parent
if str(SCRIPT_DIR) not in sys.path:
    sys.path.insert(0, str(SCRIPT_DIR))

import aic_kit as k  # noqa: E402
import aic_units_v3 as v3  # noqa: E402
import common_studio as cs  # noqa: E402
from aic_kit import Unit, arrow, between, box, cyl, octa, ring  # noqa: E402

ARGS = sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else []
CANVAS_W = 1680
CANVAS_H = 1120
SAMPLES = 96
PAD_PX = 8
GUTTER = 2
FRAME_DIR = cs.PREVIEW_OUT_DIR / "perf_frames"
TOOLS = SCRIPT_DIR / "sprite_tools.py"
MODES = ("dark", "light")

CAM_LOC = (-1.3, -18.2, 13.4)
CAM_TARGET = (0.42, 0.05, 0.95)
CAM_LENS = 44.5

# Paint order of the units, back to front.
ORDER = ("cpu", "disk", "mem", "pwr", "gpu", "net")
# Conveyors that arrive behind the core (painted before it).
BACK = ("cpu", "disk")
# Two sets of conveyors that do not touch on the canvas: each set is rendered in one frame.
BELT_SETS = (("mem", "disk", "net"), ("cpu", "pwr", "gpu"))
# Amphitheatre: nothing stands in front of the core, so every conveyor runs toward the viewer or
# across the view and none is hidden behind its own unit.
BAYS = {"cpu": (-1.30, 3.20), "disk": (1.36, 3.24), "mem": (-4.10, 1.50), "pwr": (4.16, 1.56),
        "gpu": (-3.74, -1.46), "net": (3.70, -1.50)}
YAWS = {"cpu": 8.0, "disk": -10.0, "mem": 30.0, "pwr": -28.0, "gpu": 24.0, "net": -22.0}
BUILDERS = {"cpu": (v3.build_cpu_tower, 0.98), "disk": (v3.build_disk_stash, 0.96), "mem": (v3.build_mem_bank, 0.96),
            "pwr": (v3.build_pwr_cell, 0.96), "gpu": (v3.build_gpu_array, 0.92), "net": (v3.build_net_relay, 0.96)}
# Plan of each unit's plinth (its builder's `plinth(...)` call).
PLINTHS = {"cpu": (1.70, 1.70), "disk": (1.70, 1.70), "mem": (1.70, 1.70), "pwr": (1.70, 1.70), "gpu": (2.00, 1.50),
           "net": (1.70, 1.70)}
# Height above the deck of the point a callout's leader ends on.
ANCHOR_Z = {"cpu": 1.02, "disk": 0.74, "mem": 0.62, "pwr": 0.80, "gpu": 0.64, "net": 0.90}
# Product colours of the units the hub does not have (identity hues, MASTER.md 1.2).
HUES = {"mem": 0x20C0D0, "net": 0xC0E050, "pwr": 0xFF7600}
ITEM_HUE = {"cpu": 0xFFF100, "gpu": 0x72E3FF, "disk": 0xFF1AAC, **HUES}

# The deck: width, depth, and how far its middle lies behind the core.
DECK = (11.6, 7.9, 0.72)
# The dais: (half width of the octagon, height) of each step, bottom first.
DAIS = ((1.66, 0.16), (1.22, 0.14))
DAIS_H = sum(h for _, h in DAIS)
CORE_S = 1.10
CORE_R = 0.97          # base radius of the core (its own units)
PORT_R = 0.845         # middle of an intake port's cavity
CORE_BASE_H = 0.13     # top of the core's base, where the belts arrive
OUT_PORT = (0.24, 0.42, 0.30)
OUT_SUNK = 0.10

# The ground: square tiles, and how far beyond the deck's edge it is lit before it has faded out.
TILE = 0.58
GROUND_FADE = (0.15, 1.30)

# Working motion: frames of one loop and the loop's length in seconds at full load.
FRAMES = {"cpu": 8, "disk": 8, "mem": 8, "pwr": 8, "gpu": 6, "net": 8, "core": 8, "belt": 8, "holo": 12}
LOOP_S = {"cpu": 0.64, "disk": 1.20, "mem": 0.80, "pwr": 1.20, "gpu": 0.20, "net": 0.60, "core": 1.60, "belt": 0.36,
          "holo": 2.40}
BELT_SPEED = v3.BELT_PITCH / LOOP_S["belt"]
# Products a belt carries at full load (some of them inside the ports).
SLOTS = 3

# Light without a body. Dark theme: emitters that clip and bloom. Light theme: flat ink colours.
HOLO = {
    "dark": {"line": (0x72E3FF, 3.4), "floor": (0x72E3FF, 1.25), "mark": (0x72E3FF, 1.5), "ring": (0xFFF58A, 3.4),
             "beam": (0xFFF58A, 0.92, 0.80), "glow": (0xFFF58A, 0.92, 0.17), "wall": (0xFAE701, 0.85, 0.36), "post": (0xFAE701, 3.0, 0.95)},
    "light": {"line": (0x20C0D0, 1.0), "floor": (0x72E3FF, 0.85), "mark": (0x6C6C6C, 1.0), "ring": (0x191919, 1.0),
              "beam": (0xFEEF00, 1.0, 0.40), "glow": (0xFEEF00, 1.0, 0.10), "wall": (0xFEEF00, 1.0, 0.40), "post": (0x191919, 1.0, 0.80)},
}
# sprite_tools bloom: (threshold, strength) per theme; None = no spill.
BLOOM = {"dark": (244, 0.72), "light": None}
BEAM_H = 2.8
CAGE_H = 1.45


# ---------------------------------------------------------------------------
# Tools
# ---------------------------------------------------------------------------


def tool(*args) -> dict:
    proc = subprocess.run(["python", "-I", str(TOOLS), *(str(a) for a in args)], check=True, capture_output=True, text=True)
    return json.loads(proc.stdout.strip().splitlines()[-1])


def render_png(scene: bpy.types.Scene, mode: str, name: str, out_dir: Path = FRAME_DIR) -> Path:
    """One full-canvas RGBA frame, with the light spill of its theme baked in."""
    path = out_dir / f"{mode}_{name}.png"
    scene.render.image_settings.file_format = "PNG"
    scene.render.image_settings.color_mode = "RGBA"
    scene.render.filepath = str(path)
    bpy.ops.render.render(write_still=True)
    if BLOOM[mode] is not None:
        tool("bloom", path, *BLOOM[mode])
    return path


def sprite(png: Path, stem: str, pad: int = PAD_PX, within: str = "") -> dict:
    """A frame cut to its alpha bounds (inside `within`, if given) as `<stem>.webp`."""
    out = cs.MODELS_OUT_DIR / f"{stem}.webp"
    info = tool("crop", png, out, pad, 3, *([within] if within else []))
    info["bytes"] = out.stat().st_size
    return info


def strip(stem: str, rows: int, box_px: str, frames: list[Path], loop_s: float) -> dict:
    """An animation atlas as `<stem>.webp`; returns its manifest entry."""
    info = tool("strip", cs.MODELS_OUT_DIR / f"{stem}.webp", rows, GUTTER, box_px, *frames)
    info["loop_s"] = loop_s
    return info


def region(scene, cam, objs, poses=(None,), margin: int = 5) -> str:
    """Canvas px box "x0,y0,x1,y1" the objects cover over the given poses (callables), with a margin."""
    boxes = []
    for pose in poses:
        if pose is not None:
            pose()
        bpy.context.view_layer.update()
        boxes.append(k.screen_bbox(scene, cam, objs))
    u0, v0 = min(b[0] for b in boxes), min(b[1] for b in boxes)
    u1, v1 = max(b[2] for b in boxes), max(b[3] for b in boxes)
    return f"{int(u0 * CANVAS_W) - margin},{int(v0 * CANVAS_H) - margin},{int(u1 * CANVAS_W) + 1 + margin},{int(v1 * CANVAS_H) + 1 + margin}"


def union(*boxes: str) -> str:
    rows = [[int(v) for v in b.split(",")] for b in boxes]
    return f"{min(r[0] for r in rows)},{min(r[1] for r in rows)},{max(r[2] for r in rows)},{max(r[3] for r in rows)}"


def overlap(a: str, b: str) -> bool:
    ax0, ay0, ax1, ay1 = (int(v) for v in a.split(","))
    bx0, by0, bx1, by1 = (int(v) for v in b.split(","))
    return ax0 < bx1 and bx0 < ax1 and ay0 < by1 and by0 < ay1


def border(scene: bpy.types.Scene, box_px: str | None, margin: int = 30) -> None:
    """Render only this canvas px box plus a margin for the light spill (the canvas keeps its size);
    None = the whole canvas."""
    r = scene.render
    r.use_border = box_px is not None
    r.use_crop_to_border = False
    if box_px is not None:
        x0, y0, x1, y1 = (int(v) for v in box_px.split(","))
        r.border_min_x = max(0.0, (x0 - margin) / CANVAS_W)
        r.border_max_x = min(1.0, (x1 + margin) / CANVAS_W)
        r.border_min_y = max(0.0, 1.0 - (y1 + margin) / CANVAS_H)
        r.border_max_y = min(1.0, 1.0 - (y0 - margin) / CANVAS_H)


def named(u: Unit, suffix: str):
    return next(o for o in u.objs if o.name == f"{u.name}_{suffix}")


def centre(obj) -> Vector:
    """World position of the middle of an object's bounds."""
    bpy.context.view_layer.update()
    return obj.matrix_world @ (sum((Vector(c) for c in obj.bound_box), Vector()) / 8.0)


def ghost(obj) -> None:
    """Light without a body: seen by the camera only, casts and lights nothing."""
    obj.visible_shadow = False
    obj.visible_diffuse = False
    obj.visible_glossy = False
    obj.visible_transmission = False
    obj.visible_volume_scatter = False


# ---------------------------------------------------------------------------
# Materials of the stage
# ---------------------------------------------------------------------------


def emitter(name: str, rgb: int, strength: float) -> bpy.types.Material:
    """Pure light of one colour (strength 1 = exactly that colour on screen)."""
    mat = bpy.data.materials.new(name)
    mat.use_nodes = True
    nt = mat.node_tree
    nt.nodes.clear()
    out = nt.nodes.new("ShaderNodeOutputMaterial")
    emit = nt.nodes.new("ShaderNodeEmission")
    emit.inputs["Color"].default_value = k.lin(rgb)
    emit.inputs["Strength"].default_value = strength
    nt.links.new(emit.outputs[0], out.inputs["Surface"])
    return mat


def veil(name: str, rgb: int, strength: float, opacity: float, height: float, power: float = 2.0, soft: bool = False) -> bpy.types.Material:
    """A sheet of light that is `opacity` dense at its foot (object z = 0) and gone at `height`.
    `soft` also thins it where it is seen edge-on (a round beam without a hard outline)."""
    mat = bpy.data.materials.new(name)
    mat.use_nodes = True
    nt = mat.node_tree
    nodes, links = nt.nodes, nt.links
    nodes.clear()

    def math_node(op, a, b=None):
        node = nodes.new("ShaderNodeMath")
        node.operation = op
        for slot, value in ((0, a), (1, b)):
            if value is None:
                continue
            if isinstance(value, (int, float)):
                node.inputs[slot].default_value = value
            else:
                links.new(value, node.inputs[slot])
        return node.outputs[0]

    out = nodes.new("ShaderNodeOutputMaterial")
    emit = nodes.new("ShaderNodeEmission")
    emit.inputs["Color"].default_value = k.lin(rgb)
    emit.inputs["Strength"].default_value = strength
    clear = nodes.new("ShaderNodeBsdfTransparent")
    mix = nodes.new("ShaderNodeMixShader")
    coord = nodes.new("ShaderNodeTexCoord")
    sep = nodes.new("ShaderNodeSeparateXYZ")
    links.new(coord.outputs["Object"], sep.inputs[0])
    up = nodes.new("ShaderNodeMapRange")
    up.inputs["From Min"].default_value = 0.0
    up.inputs["From Max"].default_value = height
    up.inputs["To Min"].default_value = 1.0
    up.inputs["To Max"].default_value = 0.0
    links.new(sep.outputs["Z"], up.inputs["Value"])
    fac = math_node("MULTIPLY", math_node("POWER", up.outputs["Result"], power), opacity)
    if soft:
        weight = nodes.new("ShaderNodeLayerWeight")
        weight.inputs["Blend"].default_value = 0.5
        fac = math_node("MULTIPLY", fac, math_node("POWER", math_node("SUBTRACT", 1.0, weight.outputs["Facing"]), 1.6))
    links.new(fac, mix.inputs[0])
    links.new(clear.outputs[0], mix.inputs[1])
    links.new(emit.outputs[0], mix.inputs[2])
    links.new(mix.outputs[0], out.inputs["Surface"])
    return mat


def ground_mat(name: str, tile_a: int, tile_b: int, gap: int) -> bpy.types.Material:
    """Square floor tiles that are whole around the deck and fade out with the distance from its
    edge, so the ground has no outline on the page."""
    mat = bpy.data.materials.new(name)
    mat.use_nodes = True
    nt = mat.node_tree
    nodes, links = nt.nodes, nt.links
    bsdf = nodes["Principled BSDF"]
    bsdf.inputs["Metallic"].default_value = 0.25
    bsdf.inputs["Roughness"].default_value = 0.52

    def math_node(op, a, b=None):
        node = nodes.new("ShaderNodeMath")
        node.operation = op
        for slot, value in ((0, a), (1, b)):
            if value is None:
                continue
            if isinstance(value, (int, float)):
                node.inputs[slot].default_value = value
            else:
                links.new(value, node.inputs[slot])
        return node.outputs[0]

    coord = nodes.new("ShaderNodeTexCoord")
    tiles = nodes.new("ShaderNodeTexBrick")
    tiles.offset = 0.0
    tiles.squash = 1.0
    tiles.inputs["Color1"].default_value = k.lin(tile_a)
    tiles.inputs["Color2"].default_value = k.lin(tile_b)
    tiles.inputs["Mortar"].default_value = k.lin(gap)
    tiles.inputs["Scale"].default_value = 1.0
    tiles.inputs["Mortar Size"].default_value = 0.022
    tiles.inputs["Mortar Smooth"].default_value = 0.0
    tiles.inputs["Bias"].default_value = 0.0
    tiles.inputs["Brick Width"].default_value = TILE
    tiles.inputs["Row Height"].default_value = TILE
    links.new(coord.outputs["Object"], tiles.inputs["Vector"])
    links.new(tiles.outputs["Color"], bsdf.inputs["Base Color"])
    sep = nodes.new("ShaderNodeSeparateXYZ")
    links.new(coord.outputs["Object"], sep.inputs[0])
    qx = math_node("MAXIMUM", math_node("SUBTRACT", math_node("ABSOLUTE", sep.outputs["X"]), DECK[0] * 0.5), 0.0)
    qy = math_node("MAXIMUM", math_node("SUBTRACT", math_node("ABSOLUTE", math_node("SUBTRACT", sep.outputs["Y"], DECK[2])), DECK[1] * 0.5), 0.0)
    dist = math_node("SQRT", math_node("ADD", math_node("MULTIPLY", qx, qx), math_node("MULTIPLY", qy, qy)))
    fade = nodes.new("ShaderNodeMapRange")
    fade.interpolation_type = "SMOOTHSTEP"
    fade.inputs["From Min"].default_value = GROUND_FADE[0]
    fade.inputs["From Max"].default_value = GROUND_FADE[1]
    fade.inputs["To Min"].default_value = 1.0
    fade.inputs["To Max"].default_value = 0.0
    links.new(dist, fade.inputs["Value"])
    links.new(fade.outputs["Result"], bsdf.inputs["Alpha"])
    return mat


def stage_materials() -> dict[str, dict[str, bpy.types.Material]]:
    """Per theme: the ground and every kind of light without a body."""
    out = {}
    for mode in MODES:
        h = HOLO[mode]
        out[mode] = {
            "ground": ground_mat("Stage_Ground_dark", 0x23272C, 0x2A2F35, 0x08090A) if mode == "dark"
            else ground_mat("Stage_Ground_light", 0xDCDEE0, 0xE6E8EA, 0xBDC0C4),
            **{key: emitter(f"Holo_{key}_{mode}", *h[key]) for key in ("line", "floor", "mark", "ring")},
            "beam": veil(f"Holo_beam_{mode}", h["beam"][0], h["beam"][1], h["beam"][2], BEAM_H, power=1.3, soft=True),
            "glow": veil(f"Holo_glow_{mode}", h["glow"][0], h["glow"][1], h["glow"][2], BEAM_H, power=1.1, soft=True),
            "wall": veil(f"Holo_wall_{mode}", h["wall"][0], h["wall"][1], h["wall"][2], CAGE_H, power=2.2),
            "post": veil(f"Holo_post_{mode}", h["post"][0], h["post"][1], h["post"][2], CAGE_H, power=1.2),
        }
    return out


# ---------------------------------------------------------------------------
# Light
# ---------------------------------------------------------------------------


def lamp(col, name: str, kind: str, loc, aim, energy: float, color, **props) -> None:
    data = bpy.data.lights.new(name, kind)
    data.energy = energy
    data.color = color
    for key, value in props.items():
        setattr(data, key, value)
    obj = bpy.data.objects.new(name, data)
    obj.location = Vector(loc)
    if aim is not None:
        obj.rotation_euler = (Vector(aim) - Vector(loc)).to_track_quat("-Z", "Y").to_euler()
    cs.link_obj(obj, col)


def stage_lighting(scene: bpy.types.Scene, mode: str, core_z: float, ports: dict[str, tuple[float, float, float]]) -> None:
    """Light theme: the kit's soft studio. Dark theme: a stage. One hard spot from the top left
    makes a pool on the deck that dies toward its corners and on the ground; a cold rim from behind
    draws every silhouette; almost no ambient, so shadows stay dark; the core and each output port
    are small coloured lamps of their own."""
    lcol = k.setup_lighting(scene, mode, scale=1.45, center=(0.0, 0.5, 0.35))
    if mode == "light":
        return
    for obj in list(lcol.objects):
        bpy.data.objects.remove(obj, do_unlink=True)
    bg = scene.world.node_tree.nodes.get("Background")
    bg.inputs["Color"].default_value = (0.30, 0.40, 0.58, 1.0)
    bg.inputs["Strength"].default_value = 0.10
    aim = (0.2, 0.7, 0.4)
    lamp(lcol, "Key", "SPOT", (-6.8, -7.2, 11.5), aim, 11500.0, (1.0, 0.975, 0.93),
         spot_size=math.radians(35.0), spot_blend=0.90, shadow_soft_size=0.55)
    lamp(lcol, "Rim", "AREA", (2.6, 13.0, 5.6), (0.0, 0.6, 0.9), 620.0, (0.70, 0.86, 1.0), shape="RECTANGLE", size=9.0, size_y=1.6)
    lamp(lcol, "Kick", "AREA", (-10.0, 2.5, 2.4), (0.0, 0.8, 0.7), 420.0, (0.78, 0.90, 1.0), shape="RECTANGLE", size=3.0, size_y=3.0)
    lamp(lcol, "Fill", "AREA", (7.5, -9.0, 4.5), aim, 380.0, (0.90, 0.94, 1.0), shape="RECTANGLE", size=6.0, size_y=4.0)
    lamp(lcol, "CoreLamp", "POINT", (0.0, 0.0, core_z + 0.62), None, 90.0, (1.0, 0.90, 0.30), shadow_soft_size=0.10)
    for bay, at in ports.items():
        rgb = k.lin(ITEM_HUE[bay])[:3]
        lamp(lcol, f"PortLamp_{bay}", "POINT", at, None, 14.0, rgb, shadow_soft_size=0.06)


# ---------------------------------------------------------------------------
# The line: dais, core, climbing conveyors, products
# ---------------------------------------------------------------------------


def build_nexus_core(mats, col, loc, angles: dict[str, float], name="core") -> Unit:
    """The protocol core for six lines: a round platform with one hooded intake port per belt
    (at the belts' own angles), brass ring inlays, and the trussed tower with the core capsule."""
    u = Unit(name, col, mats)
    mats.setdefault("brass", k._pbr("AIC_Brass", 0xB8963A, metallic=0.85, rough=0.34, dirt=0.3, bevel=0.003))
    cyl(u, "Base", CORE_R, 0.10, (0.0, 0.0, 0.05), "frame", bevel=0.012, verts=72)
    cyl(u, "Deck", CORE_R - 0.04, 0.03, (0.0, 0.0, 0.115), "slate_top", bevel=0.006, verts=72)
    z = CORE_BASE_H
    ring(u, "BrassOut", 0.67, 0.65, 0.012, (0.0, 0.0, z + 0.004), "brass")
    ring(u, "BrassIn", 0.345, 0.325, 0.012, (0.0, 0.0, z + 0.004), "brass")
    for bay, a in angles.items():
        with u.group(f"Port_{bay}", (PORT_R * math.cos(a), PORT_R * math.sin(a), z), (0.0, 0.0, a)):
            u.parts[f"port_{bay}"] = v3.port_hood(u, f"Port_{bay}", 0.21, 0.34, 0.135)
    srt = sorted(a % (2 * math.pi) for a in angles.values())
    for i, a in enumerate(srt):
        b = srt[(i + 1) % len(srt)] + (2 * math.pi if i == len(srt) - 1 else 0.0)
        if b - a > math.radians(52.0):
            mid = (a + b) * 0.5
            arrow(u, f"Mark{i}", 0.15, (0.86 * math.cos(mid), 0.86 * math.sin(mid), z + 0.004), math.degrees(mid), mat="yellow")
    lean = math.radians(15.0)
    for i in range(4):
        a = math.radians(45.0 + 90.0 * i)
        with u.group(f"Leg{i}", (0.335 * math.cos(a), 0.335 * math.sin(a), z + 0.52), v3._leaning(a, lean)):
            v3.rail_plate(u, f"LegT{i}", 0.20, 1.04, t=0.04, rail=0.03)
    zt = z + 1.03
    cyl(u, "Collar", 0.27, 0.08, (0.0, 0.0, zt), "frame", verts=40)
    ring(u, "CollarBand", 0.28, 0.22, 0.03, (0.0, 0.0, zt + 0.03), "yellow", lit="glow_hot")
    ring(u, "Dock", 0.25, 0.19, 0.05, (0.0, 0.0, z + 0.03), "frame")
    cyl(u, "CapsuleTip", 0.09, 0.12, (0.0, 0.0, z + 0.17), "frame", verts=24)
    cyl(u, "Capsule", 0.17, 0.60, (0.0, 0.0, z + 0.53), "ceramic", bevel=0.02, verts=40)
    cyl(u, "CapsuleBand", 0.174, 0.10, (0.0, 0.0, z + 0.72), "yellow", bevel=0.003, verts=40, lit="glow_hot")
    ring(u, "CapsuleGlow", 0.176, 0.15, 0.028, (0.0, 0.0, z + 0.40), "glow_yellow", part="scan")
    ring(u, "CapsuleSeam", 0.172, 0.15, 0.006, (0.0, 0.0, z + 0.60), "recess")
    octa(u, "Head", 0.44, 0.44, 0.12, 0.11, (0.0, 0.0, zt + 0.10), "ceramic", bevel=0.012)
    box(u, "HeadCap", (0.24, 0.24, 0.04), (0.0, 0.0, zt + 0.18), "frame", bevel=0.008)
    v3.mast(u, "Mast", (0.0, 0.0, zt + 0.20), 0.72)
    return u.place(loc, 0.0, CORE_S)


def build_dais(u: Unit, z0: float) -> None:
    """Stepped octagonal dais under the core: dark steps with a lighter tread, a light line under
    each nosing, hazard strips on the lower tread."""
    z = z0
    for i, (half, h) in enumerate(DAIS):
        side = half * 2.0
        cut = side * 0.29
        octa(u, f"Step{i}", side, side, h, cut, (0.0, 0.0, z + h * 0.5), "slate", bevel=0.014)
        octa(u, f"Tread{i}", side - 0.10, side - 0.10, 0.012, cut * 0.96, (0.0, 0.0, z + h + 0.004), "slate_top", bevel=0.004)
        octa(u, f"Glow{i}", side + 0.006, side + 0.006, 0.012, cut, (0.0, 0.0, z + h * 0.62), "glow_yellow", bevel=0.0)
        octa(u, f"Nose{i}", side + 0.012, side + 0.012, 0.030, cut, (0.0, 0.0, z + h - 0.012), "frame", bevel=0.006)
        z += h
    for i in range(4):
        a = math.radians(45.0 + 90.0 * i)
        r = DAIS[0][0] * 0.90
        k.hazard(u, f"DaisHaz{i}", 0.50, 0.04, (r * math.cos(a), r * math.sin(a), z0 + DAIS[0][1] + 0.011), rot=(0.0, 0.0, a + k.R90))


def ground_at(r: float, floor_z: float) -> float:
    """Height of what a trestle stands on at distance `r` from the centre."""
    z = floor_z
    for half, h in DAIS:
        if r < half * 0.92:
            z += h
    return z


def ramp_conveyor(u: Unit, name: str, p0, p1, z0: float, z1: float, floor_z: float, width: float = 0.24) -> dict:
    """Conveyor whose belt surface runs from `p0` at height `z0` up to `p1` at height `z1`, on
    upright trestles. Same parts and the same handle as `aic_units_v3.conveyor`."""
    dx, dy = p1[0] - p0[0], p1[1] - p0[1]
    run = math.hypot(dx, dy)
    length = math.hypot(run, z1 - z0)
    pitch = math.atan2(z1 - z0, run)
    yaw = math.atan2(dy, dx)
    marks = []
    first = len(u.objs)
    mid = ((p0[0] + p1[0]) * 0.5, (p0[1] + p1[1]) * 0.5, (z0 + z1) * 0.5)
    with u.group(f"{name}_Conv", mid, (0.0, -pitch, yaw)):
        box(u, f"{name}_Bed", (length, width + 0.05, 0.045), (0.0, 0.0, -0.032), "frame", bevel=0.006)
        rubber = box(u, name, (length - 0.012, width, 0.012), (0.0, 0.0, -0.006), "belt_rubber", bevel=0.0)
        for s in (-1, 1):
            y = s * (width * 0.5 + 0.028)
            box(u, f"{name}_Rail{s}", (length, 0.032, 0.052), (0.0, y, -0.004), "orange", bevel=0.006)
            box(u, f"{name}_Line{s}", (length - 0.05, 0.008, 0.004), (0.0, y, 0.023), "belt_edge", bevel=0.0)
            for e in (-1, 1):
                box(u, f"{name}_Cap{s}{e}", (0.05, 0.04, 0.062), (e * (length * 0.5 - 0.025), y, -0.002), "frame", bevel=0.006)
        for e in (-1, 1):
            cyl(u, f"{name}_Roll{e}", 0.02, width + 0.01, (e * (length * 0.5 - 0.02), 0.0, -0.021), "steel", rot=(k.R90, 0.0, 0.0), verts=16)
        for i in range(int(length / v3.BELT_PITCH) + 2):
            marks.append(arrow(u, f"{name}_M{i}", width * 0.40, (0.0, 0.0, 0.0005), 0.0))
    # Upright trestles: a cross beam under the bed on two legs, standing on whatever is below.
    r0, r1 = math.hypot(*p0), math.hypot(*p1)
    count = max(2, round(run / 0.42))
    for i in range(count):
        t = (i + 0.5) / count
        x, y = p0[0] + dx * t, p0[1] + dy * t
        under = z0 + (z1 - z0) * t - 0.056
        ground = ground_at(r0 + (r1 - r0) * t, floor_z)
        h = under - ground
        if h < 0.03:
            continue
        with u.group(f"{name}_Tr{i}", (x, y, ground), (0.0, 0.0, yaw)):
            box(u, f"{name}_Beam{i}", (0.06, width + 0.13, 0.03), (0.0, 0.0, h - 0.015), "frame", bevel=0.006)
            for s in (-1, 1):
                box(u, f"{name}_Leg{i}{s}", (0.04, 0.04, h), (0.0, s * (width * 0.5 + 0.04), h * 0.5), "frame", bevel=0.006)
                box(u, f"{name}_Shoe{i}{s}", (0.09, 0.07, 0.016), (0.0, s * (width * 0.5 + 0.04), 0.008), "steel", bevel=0.003)
    conv = {"marks": marks, "belt": rubber, "objs": [o for o in u.objs[first:] if o.type == "MESH"], "length": length,
            "p0": p0, "p1": p1, "z0": z0, "z1": z1, "pitch": pitch, "yaw": yaw}
    v3.set_belt_phase(conv, 0.0)
    return conv


def build_item(mats, col, kind: str, loc, yaw: float, pitch: float) -> Unit:
    """A unit's product. cpu / gpu / disk are the hub's; mem = a tray of memory boards with lit
    edges, net = a hexagonal packet with a lit ring, pwr = a power cell with a lit band."""
    if kind in v3.ITEM_GLOW:
        u = v3.build_item(mats, col, kind, loc)
    else:
        mat = f"glow_item_{kind}"
        rgb = HUES[kind]
        if mat not in mats:
            dim = sum(int(((rgb >> shift) & 0xFF) * 0.30) << shift for shift in (16, 8, 0))
            mats[mat] = k._pbr(f"AIC_Item_{kind}", dim, rough=0.3, bevel=0.0, emit=rgb, strength=1.6)
        u = Unit(f"item_{kind}", col, mats)
        if kind == "mem":
            box(u, "Tray", (0.155, 0.125, 0.026), (0.0, 0.0, 0.013), "ceramic", bevel=0.006)
            for i in range(3):
                x = -0.045 + 0.045 * i
                box(u, f"Board{i}", (0.014, 0.100, 0.060), (x, 0.0, 0.056), "pcb", bevel=0.002)
                box(u, f"Edge{i}", (0.018, 0.104, 0.010), (x, 0.0, 0.090), mat, bevel=0.0)
        elif kind == "net":
            cyl(u, "Puck", 0.078, 0.044, (0.0, 0.0, 0.022), "ceramic", bevel=0.006, verts=6)
            ring(u, "Ring", 0.058, 0.040, 0.010, (0.0, 0.0, 0.047), mat)
            cyl(u, "Pin", 0.020, 0.030, (0.0, 0.0, 0.059), "frame", verts=6)
        else:
            cyl(u, "Cell", 0.052, 0.100, (0.0, 0.0, 0.050), "ceramic", verts=28)
            cyl(u, "Band", 0.054, 0.040, (0.0, 0.0, 0.050), mat, bevel=0.0, verts=28)
            cyl(u, "Pole", 0.022, 0.016, (0.0, 0.0, 0.108), "steel", verts=16)
        u.place(loc, 0.0, 1.0)
    u.root.rotation_euler = Euler((0.0, -pitch, yaw), "XYZ")
    return u


def add_item_floor(col, loc, yaw: float, pitch: float) -> None:
    """Shadow catcher under a product: lies on its belt, narrower than the gap between the rails."""
    mesh = bpy.data.meshes.new("ItemFloorMesh")
    bm = bmesh.new()
    bm.faces.new([bm.verts.new(p) for p in ((-0.30, -0.10, 0.0), (0.30, -0.10, 0.0), (0.30, 0.10, 0.0), (-0.30, 0.10, 0.0))])
    bm.to_mesh(mesh)
    bm.free()
    obj = bpy.data.objects.new("ItemFloor", mesh)
    obj.location = loc
    obj.rotation_euler = Euler((0.0, -pitch, yaw), "XYZ")
    obj.is_shadow_catcher = True
    cs.link_obj(obj, col)


# ---------------------------------------------------------------------------
# Light without a body: floor projections, relay links, the beam, the cages
# ---------------------------------------------------------------------------


class Themed:
    """Objects whose material depends on the theme: (object, role)."""

    def __init__(self, stage_mats):
        self.mats = stage_mats
        self.items: list[tuple[bpy.types.Object, str]] = []

    def add(self, made, role: str):
        for obj in (made if isinstance(made, (list, tuple)) else [made]):
            self.items.append((obj, role))
        return made

    def apply(self, mode: str) -> None:
        for obj, role in self.items:
            cs.assign_mat(obj, self.mats[mode][role])


def plain_mesh(name: str, col, build, loc=(0.0, 0.0, 0.0), rot=(0.0, 0.0, 0.0)):
    """An object whose mesh `build(bm)` fills."""
    mesh = bpy.data.meshes.new(f"{name}_Mesh")
    bm = bmesh.new()
    build(bm)
    bm.to_mesh(mesh)
    bm.free()
    obj = bpy.data.objects.new(name, mesh)
    obj.location = Vector(loc)
    obj.rotation_euler = Euler(rot, "XYZ")
    cs.link_obj(obj, col)
    return obj


def build_ground(col, themed: Themed):
    def grid(bm):
        bmesh.ops.create_grid(bm, x_segments=1, y_segments=1, size=24.0)

    themed.add(plain_mesh("Ground", col, grid), "ground")


def build_projections(u: Unit, themed: Themed, floor_z: float) -> None:
    """Thin lines of light lying on the deck and on the ground: a ticked ring around the dais, an
    outer arc toward the viewer, the scene's tag, and register crosses on the ground."""
    z = floor_z + 0.003
    def lay(made, role):
        for obj in (made if isinstance(made, (list, tuple)) else [made]):
            ghost(obj)
        return themed.add(made, role)

    lay(ring(u, "ProjRing", 2.170, 2.158, 0.002, (0.0, 0.0, z), "stage_tmp"), "floor")
    for i in range(72):
        a = math.radians(5.0 * i)
        long = i % 6 == 0
        r0, r1 = 2.19, 2.19 + (0.11 if long else 0.05)
        lay(box(u, f"ProjTick{i}", (r1 - r0, 0.012 if long else 0.008, 0.002),
                ((r0 + r1) * 0.5 * math.cos(a), (r0 + r1) * 0.5 * math.sin(a), z), "stage_tmp", bevel=0.0, rot=(0.0, 0.0, a)), "floor")
    for i in range(46):
        a = math.radians(202.0 + 3.0 * i)
        if i % 5 == 4:
            continue
        lay(box(u, f"ProjArc{i}", (0.008, 0.115, 0.002), (2.74 * math.cos(a), 2.74 * math.sin(a), z), "stage_tmp", bevel=0.0,
                rot=(0.0, 0.0, a)), "floor")
    lay(k.label(u, "ProjTag", "NXS-02  //  PROTOCOL CORE", 0.105, (0.0, -2.97, z), mat="stage_tmp"), "floor")
    # Register crosses on tile corners of the ground, around the deck.
    half_w, half_d = DECK[0] * 0.5, DECK[1] * 0.5
    spots = [(sx * (half_w + off), DECK[2] + y) for sx in (-1, 1) for off, y in ((0.55, -2.6), (1.05, 0.4), (0.60, 3.1))]
    spots += [(x, DECK[2] - half_d - off) for x, off in ((-4.2, 0.62), (-1.1, 1.05), (2.3, 0.70), (4.9, 1.12))]
    spots += [(x, DECK[2] + half_d + off) for x, off in ((-3.4, 0.60), (0.9, 0.95), (4.0, 0.58))]
    for i, (x, y) in enumerate(spots):
        cx, cy = round(x / TILE) * TILE, round(y / TILE) * TILE
        lay(box(u, f"Cross{i}a", (0.20, 0.012, 0.002), (cx, cy, 0.004), "stage_tmp", bevel=0.0), "mark")
        lay(box(u, f"Cross{i}b", (0.012, 0.20, 0.002), (cx, cy, 0.004), "stage_tmp", bevel=0.0), "mark")


def build_links(u: Unit, themed: Themed, ends: dict[str, Vector], hub: Vector) -> None:
    """A dashed line of light from each unit's mast to the core's mast, a small ring at each end."""
    for bay, tip in ends.items():
        span = hub - tip
        n = int(span.length / 0.13)
        for i in range(n):
            a = tip + span * ((i + 0.18) / n)
            b = tip + span * ((i + 0.72) / n)
            obj = between(u, f"Link_{bay}_{i}", tuple(a), tuple(b), 0.009, "stage_tmp", verts=8)
            ghost(obj)
            themed.add(obj, "line")
        node = ring(u, f"LinkNode_{bay}", 0.085, 0.068, 0.008, tuple(tip), "stage_tmp")
        ghost(node)
        themed.add(node, "line")
    node = ring(u, "LinkHub", 0.13, 0.108, 0.008, tuple(hub), "stage_tmp")
    ghost(node)
    themed.add(node, "line")


def build_holo(u: Unit, themed: Themed, foot: Vector, s: float = 1.0) -> list:
    """Over the core: a beam of light rising from its head, and two tilted rings of arcs around
    its mast, all `s` times this page's size (the hub's core is smaller). Returns the rings'
    pivots (`turn_holo` turns them)."""

    # A dense narrow shaft inside a thin wide one: the light has a core and a body.
    for role, r0, r1 in (("beam", 0.26 * s, 0.06 * s), ("glow", 0.72 * s, 0.36 * s)):
        def cone(bm, r0=r0, r1=r1):
            bmesh.ops.create_cone(bm, cap_ends=False, segments=40, radius1=r0, radius2=r1, depth=BEAM_H)
            bmesh.ops.translate(bm, verts=bm.verts, vec=(0.0, 0.0, BEAM_H * 0.5))

        beam = plain_mesh(f"Holo_Beam_{role}", u.col, cone, loc=tuple(foot))
        beam.parent = u.root
        ghost(beam)
        u.objs.append(beam)
        themed.add(beam, role)
    pivots = []
    for i, (radius, lift, tilt, lean) in enumerate(((0.66 * s, 0.36 * s, 24.0, 10.0), (0.46 * s, 0.78 * s, -20.0, -14.0))):
        with u.group(f"Ring{i}", (foot.x, foot.y, foot.z + lift)) as pivot:
            pivot.rotation_mode = "ZYX"
            pivot.rotation_euler = (math.radians(tilt), math.radians(lean), 0.0)
            for arc in range(8):
                for seg in range(6):
                    a = math.radians(45.0 * arc + 5.0 * seg + 2.5)
                    obj = box(u, f"Ring{i}_{arc}_{seg}", (0.010, radius * math.radians(5.2), 0.010),
                              (radius * math.cos(a), radius * math.sin(a), 0.0), "stage_tmp", bevel=0.0, rot=(0.0, 0.0, a))
                    ghost(obj)
                    themed.add(obj, "ring")
                a = math.radians(45.0 * arc + 37.5)
                dot = box(u, f"Ring{i}_{arc}_dot", (0.034, 0.014, 0.012), (radius * math.cos(a), radius * math.sin(a), 0.0),
                          "stage_tmp", bevel=0.0, rot=(0.0, 0.0, a))
                ghost(dot)
                themed.add(dot, "ring")
        pivots.append(pivot)
    return pivots


def turn_holo(pivots, frame: int, frames: int) -> None:
    """The rings turn one arc pitch (45 degrees) per loop, in opposite senses."""
    for i, pivot in enumerate(pivots):
        pivot.rotation_euler[2] = (1 if i == 0 else -1) * math.radians(45.0) * frame / frames


def build_cage(col, themed: Themed, mats, bay: str, deck_z: float) -> list:
    """The selection cage of a unit: four sheets of light rising from the edge of its pad and
    fading upward, a brighter post at each corner, a line of light around the foot."""
    w, d = (side * BUILDERS[bay][1] + 0.16 for side in PLINTHS[bay])
    x, y = BAYS[bay]
    yaw = math.radians(YAWS[bay])
    hw, hd = w * 0.5, d * 0.5

    def walls(bm):
        corners = ((-hw, -hd), (hw, -hd), (hw, hd), (-hw, hd))
        for i in range(4):
            (x0, y0), (x1, y1) = corners[i], corners[(i + 1) % 4]
            bm.faces.new([bm.verts.new(p) for p in ((x0, y0, 0.0), (x1, y1, 0.0), (x1, y1, CAGE_H), (x0, y0, CAGE_H))])

    def posts(bm):
        for sx in (-1, 1):
            for sy in (-1, 1):
                made = bmesh.ops.create_cube(bm, size=1.0)["verts"]
                bmesh.ops.scale(bm, vec=(0.016, 0.016, CAGE_H), verts=made)
                bmesh.ops.translate(bm, vec=(sx * hw, sy * hd, CAGE_H * 0.5), verts=made)

    objs = [themed.add(plain_mesh(f"Cage_{bay}_Walls", col, walls, (x, y, deck_z), (0.0, 0.0, yaw)), "wall"),
            themed.add(plain_mesh(f"Cage_{bay}_Posts", col, posts, (x, y, deck_z), (0.0, 0.0, yaw)), "post")]
    foot = Unit(f"cage_{bay}", col, mats)
    for s in (-1, 1):
        objs.append(themed.add(box(foot, f"FootX{s}", (w, 0.014, 0.004), (0.0, s * hd, 0.004), "stage_tmp", bevel=0.0), "ring"))
        objs.append(themed.add(box(foot, f"FootY{s}", (0.014, d, 0.004), (s * hw, 0.0, 0.004), "stage_tmp", bevel=0.0), "ring"))
    foot.place((x, y, deck_z), YAWS[bay], 1.0)
    for obj in objs:
        ghost(obj)
    return objs


# ---------------------------------------------------------------------------
# Working motion of the units the hub does not have
# ---------------------------------------------------------------------------


def pose_pwr(u: Unit, frame: int, frames: int, active: bool) -> None:
    """The power cell charges: the light ring of each drum runs up it."""
    u.set_active(active)
    for obj in u.parts["scan"]:
        obj.location = v3._rest(obj) + Vector((0.0, 0.0, 0.40 * frame / frames - 0.06))


def pose_net(u: Unit, frame: int, frames: int, active: bool) -> None:
    """The relay sweeps: three lights run around its ring antenna (a third of a turn per loop)."""
    u.set_active(active)
    radius, z = u.parts["sweep_at"]
    for i, obj in enumerate(u.parts["sweep"]):
        a = math.radians(120.0 * i + 120.0 * frame / frames)
        obj.location = (radius * math.cos(a), radius * math.sin(a), z)
        obj.rotation_euler = (0.0, 0.0, a)
        cs.assign_mat(obj, u.mats["glow_white" if active else "glow_yellow"])


POSE = {
    "cpu": lambda u, f, lit: v3.pose_cpu_tower(u, f, lit),
    "disk": lambda u, f, lit: v3.pose_disk_stash(u, f, lit),
    "mem": lambda u, f, lit: v3.pose_cpu_tower(u, f // 2, lit),
    "pwr": lambda u, f, lit: pose_pwr(u, f, FRAMES["pwr"], lit),
    "gpu": lambda u, f, lit: v3.pose_fans(u, f, FRAMES["gpu"], lit),
    "net": lambda u, f, lit: pose_net(u, f, FRAMES["net"], lit),
}


def rig_units(units: dict[str, Unit]) -> None:
    """Name the parts the poses above move."""
    mem, pwr, net = units["mem"], units["pwr"], units["net"]
    mem.parts["leds"] = [named(mem, f"StickLed{i}") for i in range(4)]
    pwr.parts["scan"] = [named(pwr, f"DrumGlow{s}") for s in (-1, 1)]
    glow = named(net, "DishGlow")
    net.parts["sweep_at"] = (0.441, glow.location.z)
    net.parts["sweep"] = [box(net, f"Sweep{i}", (0.030, 0.085, 0.030), (0.441, 0.0, glow.location.z), "glow_yellow", bevel=0.0)
                          for i in range(3)]


# ---------------------------------------------------------------------------
# The stage
# ---------------------------------------------------------------------------


class Stage:
    pass


def build_stage(scene, cam, mats) -> Stage:
    s = Stage()
    # What the kit's primitives are given before `Themed` hands out the theme's own material.
    mats["stage_tmp"] = mats["glow_white"]
    s.themed = Themed(stage_materials())
    s.ground_col = cs.new_collection("Ground")
    build_ground(s.ground_col, s.themed)

    s.deck_col = cs.new_collection("Deck")
    deck = k.build_octa_deck(mats, s.deck_col, {b: (x, y - DECK[2]) for b, (x, y) in BAYS.items()}, DECK[0], DECK[1], yaws=YAWS,
                             belts=False, core=lambda m, c, loc, name: Unit(name, c, m))
    deck.root.location.y = DECK[2]
    s.deck_z = deck.deck_z
    s.floor_z = floor_z = deck.deck_z - 0.012
    dressing = Unit("stage", s.deck_col, mats)
    build_dais(dressing, floor_z)
    build_projections(dressing, s.themed, floor_z)

    angles = {bay: math.atan2(y, x) for bay, (x, y) in BAYS.items()}
    s.core_col = cs.new_collection("Core")
    s.core_z = floor_z + DAIS_H
    s.core = build_nexus_core(mats, s.core_col, (0.0, 0.0, s.core_z), angles)

    s.ports_col = cs.new_collection("Ports")
    ports = Unit("ports", s.ports_col, mats)
    s.belt_cols, s.belts, s.port_lamps = {}, {}, {}
    depth, width, height = OUT_PORT
    port_floor = s.core_z + CORE_BASE_H * CORE_S
    for bay in ORDER:
        x, y = BAYS[bay]
        dist = math.hypot(x, y)
        ux, uy = x / dist, y / dist
        w, d = (side * BUILDERS[bay][1] for side in PLINTHS[bay])
        toward = math.degrees(math.atan2(-uy, -ux))
        wall = dist - v3.plinth_reach(w, d, toward - YAWS[bay])
        hood = wall + OUT_SUNK - depth * 0.5
        r0, r1 = wall - 0.03, CORE_R * CORE_S + 0.005
        z0 = floor_z + v3.BELT_TOP
        s.belt_cols[bay] = cs.new_collection(f"Belt_{bay}")
        conv = ramp_conveyor(Unit(f"belt_{bay}", s.belt_cols[bay], mats), f"Belt_{bay}", (ux * r0, uy * r0), (ux * r1, uy * r1),
                             z0, port_floor, floor_z)
        with ports.group(f"Out_{bay}", (ux * hood, uy * hood, floor_z), (0.0, 0.0, math.radians(toward))):
            conv["port"] = v3.port_hood(ports, f"Out_{bay}", depth, width, height)
        # A product's path: its centre from the middle of the output port to the middle of the
        # core's intake port, on the belt's own slope. Both ends are hidden under a hood.
        slope = (port_floor - z0) / (r0 - r1)
        r_to = PORT_R * CORE_S
        conv.update(dir=(ux, uy), r_from=hood, r_to=r_to, r0=r0, slope=slope,
                    at=lambda r, ux=ux, uy=uy, r0=r0, z0=z0, slope=slope: (ux * r, uy * r, z0 + (r0 - r) * slope))
        s.belts[bay] = conv
        s.port_lamps[bay] = (ux * (wall - 0.16), uy * (wall - 0.16), floor_z + 0.34)

    s.units, s.cols = {}, {}
    for bay in ORDER:
        builder, scale = BUILDERS[bay]
        s.cols[bay] = cs.new_collection(f"Mod_{bay}")
        s.units[bay] = builder(mats, s.cols[bay], (*BAYS[bay], deck.deck_z), YAWS[bay], scale, name=bay)
    rig_units(s.units)
    bpy.context.view_layer.update()

    # Light without a body.
    def top(unit: Unit) -> Vector:
        tips = [centre(o) for o in unit.parts.get("mast", []) if o.name.endswith("_Tip")]
        if tips:
            return max(tips, key=lambda p: p.z)
        pts = [centre(o) for o in unit.meshes()]
        hi = max(p.z for p in pts)
        return Vector((unit.root.location.x, unit.root.location.y, hi + 0.12))

    s.link_ends = {bay: top(s.units[bay]) for bay in ORDER}
    s.hub = top(s.core) + Vector((0.0, 0.0, 0.10))
    s.links_col = cs.new_collection("Links")
    build_links(Unit("links", s.links_col, mats), s.themed, s.link_ends, s.hub)
    s.holo_col = cs.new_collection("Holo")
    s.holo = Unit("holo", s.holo_col, mats)
    head = centre(named(s.core, "HeadCap"))
    s.holo_pivots = build_holo(s.holo, s.themed, Vector((0.0, 0.0, head.z + 0.03)))
    s.cage_cols, s.cages = {}, {}
    for bay in ORDER:
        s.cage_cols[bay] = cs.new_collection(f"Cage_{bay}")
        s.cages[bay] = build_cage(s.cage_cols[bay], s.themed, mats, bay, deck.deck_z)

    s.item_cols = {}
    for bay, conv in s.belts.items():
        mid = (conv["r_from"] + conv["r_to"]) * 0.5
        s.item_cols[bay] = cs.new_collection(f"Item_{bay}")
        yaw = math.atan2(-conv["dir"][1], -conv["dir"][0])
        build_item(mats, s.item_cols[bay], bay, conv["at"](mid), yaw, conv["pitch"])
        x, y, z = conv["at"](mid)
        add_item_floor(s.item_cols[bay], (x, y, z + 0.001), yaw, conv["pitch"])
    return s


def set_theme(scene, s: Stage, mode: str) -> None:
    s.themed.apply(mode)
    stage_lighting(scene, mode, s.core_z, s.port_lamps)


# ---------------------------------------------------------------------------
# Look: one whole frame per theme
# ---------------------------------------------------------------------------


def look(scene, s: Stage, modes) -> None:
    for bay, unit in s.units.items():
        POSE[bay](unit, 2, bay in ("cpu", "net", "pwr"))
    v3.pose_core(s.core, 3, FRAMES["core"], True)
    turn_holo(s.holo_pivots, 3, FRAMES["holo"])
    for bay, col in s.cage_cols.items():
        k.show(col, bay == "cpu")
    for mode in modes:
        set_theme(scene, s, mode)
        path = render_png(scene, mode, "look", cs.PREVIEW_OUT_DIR)
        print("RENDERED", path)


# ---------------------------------------------------------------------------
# Layers
# ---------------------------------------------------------------------------


def render_layers(scene, cam, s: Stage, mode: str, regions: dict[str, str], meta: dict) -> None:
    set_theme(scene, s, mode)
    m = meta[mode]
    tag = lambda stem: f"perf_{stem}_{mode}"  # noqa: E731
    shot = lambda name: render_png(scene, mode, name)  # noqa: E731
    lights = [s.links_col, s.holo_col, *s.cage_cols.values(), *s.item_cols.values()]

    # Pass 1: ground, deck and dais, with the shadows of everything that stands on them.
    for col in lights:
        k.show(col, False)
    k.show(s.ground_col, True)
    k.show(s.deck_col, True)
    for bay, unit in s.units.items():
        POSE[bay](unit, 0, False)
        k.show(s.cols[bay], True, camera=False)
        k.show(s.belt_cols[bay], True, camera=False)
    v3.pose_core(s.core, 0, FRAMES["core"], False)
    k.show(s.core_col, True, camera=False)
    k.show(s.ports_col, True, camera=False)
    border(scene, None)
    info = sprite(shot("base"), tag("base"))
    m["base"] = {"rect": info["rect"], "bytes": info["bytes"]}

    # Pass 2: the conveyors over one loop of their chevrons, three that do not touch per frame.
    k.show(s.ground_col, True, camera=False)
    k.show(s.deck_col, True, camera=False)
    for group_ix, group in enumerate(BELT_SETS):
        for bay in ORDER:
            k.show(s.belt_cols[bay], True, camera=bay in group)
        border(scene, union(*(regions[f"belt_{bay}"] for bay in group)))
        frames = []
        for f in range(FRAMES["belt"]):
            for bay in group:
                v3.set_belt_phase(s.belts[bay], f / FRAMES["belt"])
            frames.append(shot(f"belts{group_ix}_{f}"))
        for bay in group:
            v3.set_belt_phase(s.belts[bay], 0.0)
            m["belts"][bay].update({
                "rect": sprite(frames[0], tag(f"belt_{bay}"), pad=3, within=regions[f"belt_{bay}"])["rect"],
                "anim": strip(tag(f"belt_{bay}_anim"), 1, regions[f"rubber_{bay}"], frames, LOOP_S["belt"]),
            })
    for bay in ORDER:
        k.show(s.belt_cols[bay], True, camera=False)

    # Pass 3: the output ports. Their backs reach into the plinths, so the units are holdouts:
    # what a plinth hides of its port is cut out of the port.
    k.show(s.ports_col, True)
    unit_objs = [o for col in s.cols.values() for o in col.objects]
    for obj in unit_objs:
        obj.visible_camera = True
        obj.is_holdout = True
    border(scene, union(*(regions[f"port_{bay}"] for bay in ORDER)))
    ports_png = shot("ports")
    for obj in unit_objs:
        obj.is_holdout = False
        obj.visible_camera = False
    for bay in ORDER:
        m["belts"][bay]["port_rect"] = sprite(ports_png, tag(f"port_{bay}"), pad=3, within=regions[f"port_{bay}"])["rect"]
    k.show(s.ports_col, True, camera=False)

    # Pass 4: the core alone; then only its intake hoods that are drawn over entering products.
    k.show(s.core_col, True)
    border(scene, regions["core_all"])
    core_frames = []
    for f in range(FRAMES["core"]):
        v3.pose_core(s.core, f, FRAMES["core"], False)
        core_frames.append(shot(f"core_{f}"))
    v3.pose_core(s.core, 0, FRAMES["core"], True)
    core_lit = shot("core_lit")
    v3.pose_core(s.core, 0, FRAMES["core"], False)
    near = {o for bay in ORDER if bay not in BACK for o in s.core.parts[f"port_{bay}"]}
    for obj in s.core_col.objects:
        obj.visible_camera = obj in near
    m["core"] = {
        "rect": sprite(core_frames[0], tag("core"))["rect"],
        "pulse_rect": tool("diff", core_frames[0], core_lit, cs.MODELS_OUT_DIR / f"{tag('core_pulse')}.webp", 4)["rect"],
        "ports_rect": sprite(shot("core_ports"), tag("core_ports"), pad=3)["rect"],
        "anim": strip(tag("core_anim"), 1, regions["core"], core_frames, LOOP_S["core"]),
    }

    k.show(s.core_col, True, camera=False)

    # Pass 5: every unit alone, idle and active, over one loop of its working motion.
    for bay, unit in s.units.items():
        for other, col in s.cols.items():
            k.show(col, True, camera=other == bay)
        border(scene, regions[f"unit_{bay}"])
        stills, frames = {}, []
        for state in ("idle", "active"):
            row = []
            for f in range(FRAMES[bay]):
                POSE[bay](unit, f, state == "active")
                row.append(shot(f"{bay}_{state}_{f}"))
            stills[state] = sprite(row[0], tag(f"{bay}_{state}"))
            frames += row
        POSE[bay](unit, 0, False)
        m["modules"][bay].update({
            "idle_rect": stills["idle"]["rect"],
            "active_rect": stills["active"]["rect"],
            "idle_bytes": stills["idle"]["bytes"],
            "active_bytes": stills["active"]["bytes"],
            "anim": strip(tag(f"{bay}_anim"), 2, regions[bay], frames, LOOP_S[bay]),
        })

    # Pass 6: the light without a body. It is painted last, over everything, so everything solid is
    # a holdout here: what stands in front of a sheet or a line of light is cut out of it.
    solids = [s.core_col, s.ports_col, *s.cols.values(), *s.belt_cols.values()]
    for col in solids:
        k.show(col, True)
        for obj in col.objects:
            obj.is_holdout = True
    k.show(s.holo_col, True)
    border(scene, regions["holo_all"])
    holo_frames = []
    for f in range(FRAMES["holo"]):
        turn_holo(s.holo_pivots, f, FRAMES["holo"])
        holo_frames.append(shot(f"holo_{f}"))
    turn_holo(s.holo_pivots, 0, FRAMES["holo"])
    m["holo"] = {
        "rect": sprite(holo_frames[0], tag("holo"))["rect"],
        "anim": strip(tag("holo_anim"), 1, regions["holo"], holo_frames, LOOP_S["holo"]),
    }
    k.show(s.holo_col, False)
    k.show(s.links_col, True)
    border(scene, regions["links"])
    m["links"] = {"rect": sprite(shot("links"), tag("links"))["rect"]}
    k.show(s.links_col, False)
    for bay in ORDER:
        k.show(s.cage_cols[bay], True)
        border(scene, regions[f"cage_{bay}"])
        m["cages"][bay] = {"rect": sprite(shot(f"cage_{bay}"), tag(f"cage_{bay}"))["rect"]}
        k.show(s.cage_cols[bay], False)
    for col in solids:
        for obj in col.objects:
            obj.is_holdout = False
        # Hidden for the last pass: a product is lit and shadowed by nothing but itself.
        k.show(col, False)

    # Pass 7: every product alone, half way up its belt, with its own contact shadow.
    for bay in ORDER:
        k.show(s.item_cols[bay], True)
        border(scene, regions[f"item_{bay}"])
        m["belts"][bay]["item_rect"] = sprite(shot(f"item_{bay}"), tag(f"item_{bay}"), pad=3)["rect"]
        k.show(s.item_cols[bay], False)
    border(scene, None)


def composite_preview(mode: str, out_path: Path) -> None:
    helper = r"""
import json, sys
from PIL import Image
models_dir, mode, out_path = sys.argv[1:4]
meta = json.loads(open(models_dir + "/perf_meta.json", encoding="utf-8").read())
W, H = meta["canvas_w"], meta["canvas_h"]
m = meta[mode]
canvas = Image.new("RGBA", (W, H), (25, 25, 25, 255) if mode == "dark" else (242, 242, 242, 255))
def paste(stem, rect):
    im = Image.open(f"{models_dir}/perf_{stem}_{mode}.webp").convert("RGBA")
    canvas.alpha_composite(im, (round(rect[0] * W), round(rect[1] * H)))
def unit(bay, state):
    paste(f"{bay}_{state}", m["modules"][bay][state + "_rect"])
def belts(back):
    todo = [(bay, b) for bay, b in m["belts"].items() if b["back"] == back]
    for bay, b in todo: paste(f"belt_{bay}", b["rect"])
    for bay, b in todo: paste(f"item_{bay}", b["item_rect"])
    for bay, b in todo: paste(f"port_{bay}", b["port_rect"])
paste("base", m["base"]["rect"])
for bay in ("cpu", "disk", "mem", "pwr"): unit(bay, "active" if bay == "cpu" else "idle")
belts(True)
paste("core", m["core"]["rect"])
belts(False)
paste("core_ports", m["core"]["ports_rect"])
for bay in ("gpu", "net"): unit(bay, "active" if bay == "net" else "idle")
paste("cage_cpu", m["cages"]["cpu"]["rect"])
paste("links", m["links"]["rect"])
paste("holo", m["holo"]["rect"])
canvas.convert("RGB").save(out_path, "PNG")
"""
    subprocess.run(["python", "-I", "-c", helper, str(cs.MODELS_OUT_DIR), mode, str(out_path)], check=True)


def main() -> None:
    cs.ensure_dirs()
    FRAME_DIR.mkdir(parents=True, exist_ok=True)
    scene = cs.reset_scene()
    samples = int(ARGS[2]) if len(ARGS) > 2 else SAMPLES
    cs.configure_cycles_optix(scene, CANVAS_W, CANVAS_H, samples=samples)
    k.apply_look(scene)
    mats = k.aic_materials()
    cam = cs.setup_camera(scene, loc=CAM_LOC, target=CAM_TARGET, lens_mm=CAM_LENS)
    s = build_stage(scene, cam, mats)

    if ARGS[:1] == ["look"]:
        look(scene, s, [ARGS[1]] if len(ARGS) > 1 and ARGS[1] in MODES else MODES)
        return

    def body(unit: Unit) -> list:
        masts = set(unit.parts.get("mast", []))
        return [o for o in unit.meshes() if o not in masts]

    proj = lambda p: cs.project_world_point(scene, cam, p)  # noqa: E731
    hitboxes = {bay: k.screen_bbox(scene, cam, body(unit)) for bay, unit in s.units.items()}
    # A unit that stands in front covers the foot of the one behind it: the back one's box ends
    # where the front one's begins, so no two boxes share a pixel.
    for i, back in enumerate(ORDER):
        for front in ORDER[i + 1:]:
            a, b = hitboxes[back], hitboxes[front]
            if a[0] < b[2] and b[0] < a[2] and a[1] < b[3] and b[1] < a[3]:
                a[3] = b[1] - 0.0005

    # Where everything is on the canvas (measured while everything is still shown).
    trays = [o for i in range(4) for o in s.units["disk"].parts[f"tray{i}"]]
    over = lambda bay: [lambda f=f: POSE[bay](s.units[bay], f, False) for f in range(FRAMES[bay])]  # noqa: E731
    regions = {
        "cpu": region(scene, cam, s.units["cpu"].parts["leds"]),
        "mem": region(scene, cam, s.units["mem"].parts["leds"]),
        "gpu": region(scene, cam, [o for o, _ in s.units["gpu"].spins]),
        "disk": region(scene, cam, trays, over("disk")),
        "pwr": region(scene, cam, s.units["pwr"].parts["scan"], over("pwr")),
        "net": region(scene, cam, s.units["net"].parts["sweep"], over("net")),
        "core": region(scene, cam, s.core.parts["scan"],
                       [lambda f=f: v3.pose_core(s.core, f, FRAMES["core"], False) for f in (0, FRAMES["core"] - 1)]),
        "core_all": region(scene, cam, s.core.meshes()),
        "holo": region(scene, cam, [o for o in s.holo.meshes() if not o.name.startswith("Holo_Beam")],
                       [lambda f=f: turn_holo(s.holo_pivots, f, FRAMES["holo"]) for f in range(FRAMES["holo"])]),
        "holo_all": region(scene, cam, s.holo.meshes()),
        "links": region(scene, cam, [o for o in s.links_col.objects if o.type == "MESH"]),
    }
    for bay in ORDER:
        POSE[bay](s.units[bay], 0, False)
        conv = s.belts[bay]
        regions[f"unit_{bay}"] = region(scene, cam, s.units[bay].meshes())
        regions[f"belt_{bay}"] = region(scene, cam, conv["objs"], margin=3)
        regions[f"rubber_{bay}"] = region(scene, cam, [conv["belt"]], margin=3)
        regions[f"port_{bay}"] = region(scene, cam, conv["port"], margin=3)
        regions[f"cage_{bay}"] = region(scene, cam, s.cages[bay])
        regions[f"item_{bay}"] = region(scene, cam, [o for o in s.item_cols[bay].objects if o.type == "MESH"], margin=8)
    turn_holo(s.holo_pivots, 0, FRAMES["holo"])
    for group in BELT_SETS:
        for a in group:
            for b in group:
                assert a >= b or not overlap(regions[f"belt_{a}"], regions[f"belt_{b}"]), f"belts {a} and {b} touch on the canvas"

    pad_u, pad_v = PAD_PX / CANVAS_W * 0.5, PAD_PX / CANVAS_H * 0.5
    # One whole manifest per theme, in the shape of the hub's (`orbital_meta.json`), so the page
    # reads both with the same types; what does not depend on the theme is repeated in each.
    modules = {bay: {
        "hitbox": [round(hitboxes[bay][0] + pad_u, 5), round(hitboxes[bay][1] + pad_v, 5),
                   round(hitboxes[bay][2] - pad_u, 5), round(hitboxes[bay][3] - pad_v, 5)],
        "anchor": proj((*BAYS[bay], s.deck_z + ANCHOR_Z[bay])),
    } for bay in ORDER}
    belts = {bay: {
        "from": proj(conv["at"](conv["r_from"])),
        "to": proj(conv["at"](conv["r_to"])),
        "travel_s": round(math.hypot(conv["r_from"] - conv["r_to"], (conv["r_from"] - conv["r_to"]) * conv["slope"]) / BELT_SPEED, 3),
        "slots": SLOTS,
        "back": bay in BACK,
    } for bay, conv in s.belts.items()}
    meta: dict = {
        "canvas_w": CANVAS_W, "canvas_h": CANVAS_H,
        # The two ends of each relay link: the unit's mast and the ring over the core.
        "link_from": {bay: proj(s.link_ends[bay]) for bay in ORDER},
        "link_to": proj(s.hub),
        **{mode: {"modules": {bay: dict(v) for bay, v in modules.items()}, "belts": {bay: dict(v) for bay, v in belts.items()},
                  "cages": {}} for mode in MODES},
    }
    for mode in MODES:
        render_layers(scene, cam, s, mode, regions, meta)
    cs.write_manifest("perf_meta", meta)

    for col in (s.ground_col, s.deck_col, s.core_col, s.ports_col, s.links_col, s.holo_col):
        k.show(col, True)
    for bay in ORDER:
        k.show(s.cols[bay], True)
        k.show(s.belt_cols[bay], True)
        k.show(s.item_cols[bay], True)
        k.show(s.cage_cols[bay], bay == "cpu")
        s.units[bay].set_active(bay == "cpu")
    set_theme(scene, s, "dark")
    cs.save_blend("perf_diorama")
    for mode in MODES:
        composite_preview(mode, cs.PREVIEW_OUT_DIR / f"perf_preview_{mode}.png")
    print("[Perf] done")


if __name__ == "__main__":
    main()
