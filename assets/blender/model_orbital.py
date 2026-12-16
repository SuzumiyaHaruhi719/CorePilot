"""CorePilot Orbital Hub diorama (Blender 5.3 Cycles), third generation, with its production line:
four units in the form language of the game's facilities (`aic_units_v3.py`) on a charcoal deck,
each feeding its own product over a conveyor to the protocol core in the middle.

Written to `crates/corepilot-ui/assets/models/` (all on one 960 x 960 canvas):
  - `orbital_base.webp`: the deck, with the contact shadows of the conveyors, the core and every
    unit baked in
  - `orbital_core.webp`: the protocol core alone; `orbital_core_pulse.webp`: what lights up on it
    when a product arrives (drawn over the core); `orbital_core_anim.webp`: its working motion
  - `orbital_{cpu,gpu,disk,thermal}_{idle,active}.webp`: each unit alone, tightly cropped;
    `orbital_{id}_anim.webp`: its working motion (row 0 idle, row 1 active)
  - `orbital_belt_{id}.webp`: that unit's conveyor alone; `orbital_belt_{id}_anim.webp`: its
    moving chevrons
  - `orbital_port_{id}.webp`: that unit's output port, the hood its products come out of (drawn
    over them); `orbital_core_ports.webp`: the core's two intake hoods that face the viewer (drawn
    over the products that enter them)
  - `orbital_item_{id}.webp`: that unit's product, as it looks half way down its conveyor
  - `orbital_links.webp`: the four relay links, mast to core mast; `orbital_holo.webp`: the beam
    and the two rings over the core; `orbital_holo_anim.webp`: the rings turning (light without a
    body, drawn over everything)
  - `orbital_meta.json`: rects, hit boxes, callout anchors, belt paths, link ends and timings
    (schema: `model_assets.rs`; behaviour: `design-system/pages/52-hub-line.md`)

The deck is lit as the performance page's stage (`model_perf.py`): one hard spot pools on it and
dies toward its rim, a cold rim light draws the silhouettes, almost no ambient; emitters bloom, and
lines of light lie on the deck around the core.

An animation atlas has `frames` cells per row, each `cell` px, `gutter` transparent px around
every cell; drawn at its `rect` over the still it replaces exactly the pixels that move.

A product is never seen appearing or vanishing: its path starts inside its unit's output port and
ends inside an intake port of the core, and both hoods are drawn over it.

Tall units stand in the back row (cpu, thermal), low ones in front (disk, gpu). The hub paints
strictly back to front: base, cpu, thermal, the two back conveyors, their products, their output
ports, core, the two front conveyors, their products, their output ports and the core's two near
intake ports, disk, gpu. Only the output ports are cut out for what stands in front of them (they
reach into their unit's plinth).

Run:
    blender --background --python assets/blender/model_orbital.py
    blender --background --python assets/blender/model_orbital.py -- look [samples]
                                       (one whole frame into .tmp/blender/previews/orbital_look.png)
"""

from __future__ import annotations

import json
import math
import subprocess
import sys
from pathlib import Path

import bmesh
import bpy
from mathutils import Vector

SCRIPT_DIR = Path(__file__).resolve().parent
if str(SCRIPT_DIR) not in sys.path:
    sys.path.insert(0, str(SCRIPT_DIR))

import aic_kit as k  # noqa: E402
import aic_units_v3 as v3  # noqa: E402
import model_perf as perf  # noqa: E402  (the stage: its lamps and its light without a body)
from common_studio import (  # noqa: E402
    MODELS_OUT_DIR,
    PREVIEW_OUT_DIR,
    add_shadow_catcher_floor,
    configure_cycles_optix,
    ensure_dirs,
    link_obj,
    new_collection,
    project_world_point,
    reset_scene,
    save_blend,
    setup_camera,
    write_manifest,
)

ARGS = sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else []
CANVAS_W = 960
CANVAS_H = 960
SAMPLES = 96
PAD_PX = 8
GUTTER = 2
FRAME_DIR = PREVIEW_OUT_DIR / "orbital_frames"
TOOLS = SCRIPT_DIR / "sprite_tools.py"

# Back to front: this is also the order the hub paints in.
ORDER = ("cpu", "thermal", "disk", "gpu")
# Bays behind the core: their products pass behind it.
BACK = ("cpu", "thermal")
# The units stand a little further out and a little smaller than in the first third-generation
# scene, and the core is a little smaller: that is what gives each conveyor an open stretch between
# its two ports that a product can be watched on.
BAYS = {"cpu": (-1.72, 1.60), "thermal": (1.72, 1.60), "disk": (-1.68, -1.60), "gpu": (1.74, -1.60)}
YAWS = {"cpu": -14.0, "thermal": 16.0, "disk": 14.0, "gpu": -18.0}
BUILDERS = {
    "cpu": (v3.build_cpu_tower, 0.92),
    "thermal": (v3.build_thermal_stack, 0.92),
    "disk": (v3.build_disk_stash, 0.92),
    "gpu": (v3.build_gpu_array, 0.88),
}
PAD = 1.90
# Plan of each unit's plinth (its builder's `plinth(...)` call).
PLINTHS = {"cpu": (1.70, 1.70), "thermal": (1.70, 1.70), "disk": (1.70, 1.70), "gpu": (2.00, 1.50)}
# Height above the deck of the point a callout's leader ends on.
ANCHOR_Z = {"cpu": 1.02, "thermal": 0.84, "disk": 0.74, "gpu": 0.64}

CORE_SCALE = 0.95
# Along a port axis of the core: where its base ends (the mouth of the intake port), and the
# middle of that port's cavity.
CORE_EDGE = 0.65 * CORE_SCALE
PORT_CENTRE = 0.545 * CORE_SCALE
# The core's intake ports that face the viewer (its ports 2 and 3 at yaw 45: disk and gpu side).
NEAR_PORTS = (2, 3)
# An output port: its hood (depth along the belt, width, cavity height) and how far its back
# reaches into the unit's plinth.
OUT_PORT = (0.24, 0.42, 0.30)
OUT_PORT_SUNK = 0.10

# Working motion: frames of one loop and the loop's length in seconds at full load.
FRAMES = {"cpu": 8, "thermal": 6, "disk": 8, "gpu": 6, "core": 8, "belt": 8, "holo": 12}
LOOP_S = {"cpu": 0.64, "thermal": 0.20, "disk": 1.20, "gpu": 0.20, "core": 1.60, "belt": 0.36, "holo": 2.40}
# A belt moves one chevron pitch per loop; a product rides it at the same speed.
BELT_SPEED = v3.BELT_PITCH / LOOP_S["belt"]
# Products a belt carries at full load (some of them inside the ports).
SLOTS = 3

# The stage (`model_perf.py`, dark theme) at this scene's size: the beam is shorter (the canvas ends
# above the core), the rings are the core's size, emitters spill as there.
BEAM_H = 1.9
HOLO_S = CORE_SCALE / perf.CORE_S
BLOOM = perf.BLOOM["dark"]

POSE = {
    "cpu": lambda u, f, lit: v3.pose_cpu_tower(u, f, lit),
    "thermal": lambda u, f, lit: v3.pose_fans(u, f, FRAMES["thermal"], lit),
    "disk": lambda u, f, lit: v3.pose_disk_stash(u, f, lit),
    "gpu": lambda u, f, lit: v3.pose_fans(u, f, FRAMES["gpu"], lit),
}


def tool(*args) -> dict:
    proc = subprocess.run(["python", "-I", str(TOOLS), *(str(a) for a in args)], check=True, capture_output=True, text=True)
    return json.loads(proc.stdout.strip().splitlines()[-1])


def render_png(scene: bpy.types.Scene, name: str, out_dir: Path = FRAME_DIR) -> Path:
    """One full-canvas RGBA frame, with the light spill of the stage baked in."""
    path = out_dir / f"{name}.png"
    scene.render.image_settings.file_format = "PNG"
    scene.render.image_settings.color_mode = "RGBA"
    scene.render.filepath = str(path)
    bpy.ops.render.render(write_still=True)
    tool("bloom", path, *BLOOM)
    return path


def stage_lighting(scene: bpy.types.Scene, core_z: float, ports: dict[str, tuple[float, float, float]]) -> None:
    """The performance page's dark stage (`model_perf.stage_lighting`) moved in to this deck: one
    hard spot from the top left pools on the deck and dies toward its rim, a cold rim from behind,
    a kick and a fill, almost no ambient; the core and each output port are small lamps of their
    own colour. Positions are that stage's at 0.7 of its size, energies scaled by distance²."""
    lcol = k.setup_lighting(scene, "dark")
    for obj in list(lcol.objects):
        bpy.data.objects.remove(obj, do_unlink=True)
    bg = scene.world.node_tree.nodes.get("Background")
    bg.inputs["Color"].default_value = (0.30, 0.40, 0.58, 1.0)
    bg.inputs["Strength"].default_value = 0.10
    aim = (0.0, 0.35, 0.30)
    perf.lamp(lcol, "Key", "SPOT", (-5.0, -5.3, 8.4), aim, 6300.0, (1.0, 0.975, 0.93),
              spot_size=math.radians(32.0), spot_blend=0.90, shadow_soft_size=0.45)
    perf.lamp(lcol, "Rim", "AREA", (1.8, 9.2, 4.0), (0.0, 0.4, 0.7), 300.0, (0.70, 0.86, 1.0), shape="RECTANGLE", size=6.4, size_y=1.2)
    perf.lamp(lcol, "Kick", "AREA", (-7.2, 1.8, 1.8), (0.0, 0.6, 0.6), 210.0, (0.78, 0.90, 1.0), shape="RECTANGLE", size=2.2, size_y=2.2)
    perf.lamp(lcol, "Fill", "AREA", (5.3, -6.4, 3.2), aim, 190.0, (0.90, 0.94, 1.0), shape="RECTANGLE", size=4.3, size_y=2.9)
    perf.lamp(lcol, "CoreLamp", "POINT", (0.0, 0.0, core_z + 0.54), None, 70.0, (1.0, 0.90, 0.30), shadow_soft_size=0.10)
    for bay, at in ports.items():
        perf.lamp(lcol, f"PortLamp_{bay}", "POINT", at, None, 14.0, k.lin(v3.ITEM_GLOW[bay][1])[:3], shadow_soft_size=0.06)


def build_projections(u: k.Unit, themed, deck_z: float) -> None:
    """Thin lines of light lying on the deck, as on the performance page: a ticked ring round the
    core, inside the units' pads, and an arc toward the viewer near the deck's rim."""
    z = deck_z + 0.002

    def lay(obj, role):
        perf.ghost(obj)
        themed.add(obj, role)

    lay(k.ring(u, "ProjRing", 1.185, 1.175, 0.002, (0.0, 0.0, z), "stage_tmp"), "floor")
    for i in range(72):
        a = math.radians(5.0 * i)
        long = i % 6 == 0
        r0, r1 = 1.20, 1.20 + (0.09 if long else 0.04)
        lay(k.box(u, f"ProjTick{i}", (r1 - r0, 0.010 if long else 0.007, 0.002),
                  ((r0 + r1) * 0.5 * math.cos(a), (r0 + r1) * 0.5 * math.sin(a), z), "stage_tmp", bevel=0.0, rot=(0.0, 0.0, a)), "floor")
    for i in range(46):
        a = math.radians(202.0 + 3.0 * i)
        if i % 5 == 4:
            continue
        lay(k.box(u, f"ProjArc{i}", (0.008, 0.10, 0.002), (3.10 * math.cos(a), 3.10 * math.sin(a), z), "stage_tmp", bevel=0.0,
                  rot=(0.0, 0.0, a)), "floor")


def link_end(unit: k.Unit) -> Vector:
    """Where a relay link ends on a unit: the tip of its mast, else just over its top."""
    tips = [perf.centre(o) for o in unit.parts.get("mast", []) if o.name.endswith("_Tip")]
    if tips:
        return max(tips, key=lambda p: p.z)
    top = max(perf.centre(o).z for o in unit.meshes())
    return Vector((unit.root.location.x, unit.root.location.y, top + 0.12))


def sprite(png: Path, stem: str, pad: int = PAD_PX, within: str = "") -> dict:
    """A frame cut to its alpha bounds (inside `within`, if given) as `<stem>.webp`; returns its
    rect and size in bytes."""
    out = MODELS_OUT_DIR / f"{stem}.webp"
    info = tool("crop", png, out, pad, 3, *([within] if within else []))
    info["bytes"] = out.stat().st_size
    return info


def strip(stem: str, rows: int, region: str, frames: list[Path], loop_s: float) -> dict:
    """An animation atlas as `<stem>.webp`; returns its manifest entry."""
    info = tool("strip", MODELS_OUT_DIR / f"{stem}.webp", rows, GUTTER, region, *frames)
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


def add_item_floor(col, loc, yaw: float) -> None:
    """Shadow catcher under a product: as long as its belt, narrower than the gap between the rails."""
    mesh = bpy.data.meshes.new("ItemFloorMesh")
    bm = bmesh.new()
    bm.faces.new([bm.verts.new(p) for p in ((-0.30, -0.10, 0.0), (0.30, -0.10, 0.0), (0.30, 0.10, 0.0), (-0.30, 0.10, 0.0))])
    bm.to_mesh(mesh)
    bm.free()
    obj = bpy.data.objects.new("ItemFloor", mesh)
    obj.location = loc
    obj.rotation_euler = (0.0, 0.0, yaw)
    obj.is_shadow_catcher = True
    link_obj(obj, col)


def composite_preview(out_path: Path) -> None:
    helper = r"""
import json, sys
from PIL import Image
models_dir, out_path = sys.argv[1], sys.argv[2]
meta = json.loads(open(models_dir + "/orbital_meta.json", encoding="utf-8").read())
W, H = meta["canvas_w"], meta["canvas_h"]
canvas = Image.new("RGBA", (W, H), (5, 5, 5, 255))
def paste(fname, rect):
    im = Image.open(models_dir + "/" + fname).convert("RGBA")
    canvas.alpha_composite(im, (round(rect[0] * W), round(rect[1] * H)))
def unit(mod_id, state):
    paste(f"orbital_{mod_id}_{state}.webp", meta["modules"][mod_id][state + "_rect"])
def belts(back):
    for mod_id, b in meta["belts"].items():
        if b["back"] == back:
            paste(f"orbital_belt_{mod_id}.webp", b["rect"])
    for mod_id, b in meta["belts"].items():
        if b["back"] == back:
            paste(f"orbital_item_{mod_id}.webp", b["item_rect"])
    for mod_id, b in meta["belts"].items():
        if b["back"] == back:
            paste(f"orbital_port_{mod_id}.webp", b["port_rect"])
paste("orbital_base.webp", meta["base"]["rect"])
unit("cpu", "active"); unit("thermal", "idle")
belts(True)
paste("orbital_core.webp", meta["core"]["rect"])
belts(False)
paste("orbital_core_ports.webp", meta["core"]["ports_rect"])
unit("disk", "idle"); unit("gpu", "idle")
paste("orbital_links.webp", meta["links"]["rect"])
paste("orbital_holo.webp", meta["holo"]["rect"])
canvas.convert("RGB").save(out_path, "PNG")
"""
    subprocess.run(["python", "-I", "-c", helper, str(MODELS_OUT_DIR), str(out_path)], check=True)


def main() -> None:
    ensure_dirs()
    FRAME_DIR.mkdir(parents=True, exist_ok=True)
    scene = reset_scene()
    look = ARGS[:1] == ["look"]
    configure_cycles_optix(scene, CANVAS_W, CANVAS_H, samples=int(ARGS[1]) if look and len(ARGS) > 1 else SAMPLES)
    k.apply_look(scene)
    mats = k.aic_materials()
    # What the kit's primitives are given before `Themed` hands out the stage's own material.
    mats["stage_tmp"] = mats["glow_white"]
    perf.BEAM_H = BEAM_H
    themed = perf.Themed(perf.stage_materials())
    # The game's foundations are charcoal, darker than the second-generation slate.
    mats["slate"] = k._pbr("AIC_SlateV3", 0x2B2F34, metallic=0.35, rough=0.5, dirt=0.5, wear=0.5, wear_color=0x8A929B,
                           grain=0.05, smudge_amp=0.025)
    mats["slate_top"] = k._pbr("AIC_SlateTopV3", 0x363B41, metallic=0.3, rough=0.46, dirt=0.45, wear=0.45, wear_color=0x9AA2AA,
                               grain=0.05, smudge_amp=0.025)
    cam = setup_camera(scene, loc=(-2.4, -13.6, 8.0), target=(0.0, 0.25, 0.62), lens_mm=66.0)

    shadow_col = new_collection("ShadowFloor")
    add_shadow_catcher_floor(z=0.0, size=28.0, col=shadow_col)

    deck_col = new_collection("Deck")
    core_col = new_collection("Core")
    cores: list[k.Unit] = []

    def make_core(m, _col, loc, name):
        # The centre piece is the protocol core, in a collection of its own: it is a layer.
        cores.append(v3.build_protocol_core(m, core_col, loc, scale=CORE_SCALE, name=name))
        return cores[0]

    deck = k.build_round_deck(mats, deck_col, BAYS, yaws=YAWS, pad=PAD, core=make_core, belts=False)
    core = cores[0]
    floor_z = deck.deck_z - 0.012
    build_projections(k.Unit("stage", deck_col, mats), themed, deck.deck_z)

    # Per bay: an output port whose back reaches into the wall of the unit's plinth, and a conveyor
    # from inside that port to the core's base, where an intake port takes over.
    line_col = new_collection("Line")
    line = k.Unit("line", line_col, mats)
    ports_col = new_collection("Ports")
    ports = k.Unit("ports", ports_col, mats)
    belts: dict[str, dict] = {}
    port_lamps: dict[str, tuple[float, float, float]] = {}
    depth, width, height = OUT_PORT
    for bay in ORDER:
        x, y = BAYS[bay]
        dist = math.hypot(x, y)
        ux, uy = x / dist, y / dist
        w, d = (side * BUILDERS[bay][1] for side in PLINTHS[bay])
        toward_core = math.degrees(math.atan2(-uy, -ux))
        wall = dist - v3.plinth_reach(w, d, toward_core - YAWS[bay])
        hood = wall + OUT_PORT_SUNK - depth * 0.5
        conv = v3.conveyor(line, f"Belt_{bay}", (ux * (wall - 0.03), uy * (wall - 0.03)),
                           (ux * (CORE_EDGE + 0.005), uy * (CORE_EDGE + 0.005)), floor_z)
        with ports.group(f"Out_{bay}", (ux * hood, uy * hood, floor_z), (0.0, 0.0, math.radians(toward_core))):
            conv["port"] = v3.port_hood(ports, f"Out_{bay}", depth, width, height)
        # A product's path: its centre from the middle of the output port to the middle of the
        # core's intake port. Both ends are hidden under a hood.
        conv.update(dir=(ux, uy), yaw=math.radians(toward_core), r_from=hood, r_to=PORT_CENTRE)
        belts[bay] = conv
        port_lamps[bay] = (ux * (wall - 0.16), uy * (wall - 0.16), floor_z + 0.34)
    stage_lighting(scene, deck.deck_z, port_lamps)

    units: dict[str, k.Unit] = {}
    cols: dict[str, bpy.types.Collection] = {}
    for mod_id in ORDER:
        builder, scale = BUILDERS[mod_id]
        cols[mod_id] = new_collection(f"Mod_{mod_id}")
        units[mod_id] = builder(mats, cols[mod_id], (*BAYS[mod_id], deck.deck_z), YAWS[mod_id], scale, name=mod_id)
    bpy.context.view_layer.update()

    # Light without a body, as on the performance page: a dashed relay link from every unit's
    # mast to the core's, and over the core a beam with two turning rings.
    link_from = {mod_id: link_end(unit) for mod_id, unit in units.items()}
    link_to = link_end(core) + Vector((0.0, 0.0, 0.10))
    links_col = new_collection("Links")
    perf.build_links(k.Unit("links", links_col, mats), themed, link_from, link_to)
    holo_col = new_collection("Holo")
    holo = k.Unit("holo", holo_col, mats)
    foot = perf.centre(perf.named(core, "HeadCap")).z + 0.03
    pivots = perf.build_holo(holo, themed, Vector((0.0, 0.0, foot)), HOLO_S)
    themed.apply("dark")
    top_v = project_world_point(scene, cam, (0.0, 0.0, foot + BEAM_H))[1]
    assert top_v > 0.02, f"the beam leaves the canvas (top at v = {top_v:.3f})"

    def body(unit: k.Unit) -> list[bpy.types.Object]:
        masts = set(unit.parts.get("mast", []))
        return [o for o in unit.meshes() if o not in masts]

    hitboxes = {mod_id: k.screen_bbox(scene, cam, body(unit)) for mod_id, unit in units.items()}
    anchors = {
        mod_id: project_world_point(scene, cam, (*BAYS[mod_id], deck.deck_z + ANCHOR_Z[mod_id]))
        for mod_id in units
    }

    # Where each working motion happens on the canvas (measured while everything is still shown).
    trays = [o for i in range(4) for o in units["disk"].parts[f"tray{i}"]]
    regions = {
        "cpu": region(scene, cam, units["cpu"].parts["leds"]),
        "thermal": region(scene, cam, [o for o, _ in units["thermal"].spins]),
        "gpu": region(scene, cam, [o for o, _ in units["gpu"].spins]),
        "disk": region(scene, cam, trays, [lambda f=f: v3.pose_disk_stash(units["disk"], f, False) for f in range(FRAMES["disk"])]),
        "core": region(scene, cam, core.parts["scan"],
                       [lambda f=f: v3.pose_core(core, f, FRAMES["core"], False) for f in (0, FRAMES["core"] - 1)]),
        "holo": region(scene, cam, [o for o in holo.meshes() if not o.name.startswith("Holo_Beam")],
                       [lambda f=f: perf.turn_holo(pivots, f, FRAMES["holo"]) for f in range(FRAMES["holo"])]),
    }
    perf.turn_holo(pivots, 0, FRAMES["holo"])
    for bay, conv in belts.items():
        regions[f"belt_{bay}"] = region(scene, cam, conv["objs"], margin=3)
        regions[f"rubber_{bay}"] = region(scene, cam, [conv["belt"]], margin=3)
        regions[f"port_{bay}"] = region(scene, cam, conv["port"], margin=3)

    if look:
        # Everything at once, the CPU unit working, the core lit (as the hub shows it running).
        for mod_id, unit in units.items():
            POSE[mod_id](unit, 2, mod_id == "cpu")
        v3.pose_core(core, 3, FRAMES["core"], True)
        perf.turn_holo(pivots, 3, FRAMES["holo"])
        k.show(shadow_col, True)
        print("RENDERED", render_png(scene, "orbital_look", PREVIEW_OUT_DIR), f"beam top v = {top_v:.3f}")
        return
    k.show(links_col, False)
    k.show(holo_col, False)

    # Pass 1: the deck, with the shadows of the (camera-invisible) conveyors, ports, core and units.
    for mod_id, unit in units.items():
        POSE[mod_id](unit, 0, False)
        k.show(cols[mod_id], True, camera=False)
    v3.pose_core(core, 0, FRAMES["core"], False)
    k.show(core_col, True, camera=False)
    k.show(line_col, True, camera=False)
    k.show(ports_col, True, camera=False)
    base_meta = sprite(render_png(scene, "base"), "orbital_base")

    # Pass 2: the four conveyors over one loop of their chevrons, shadowed by the core and the
    # units (the deck still reflects, but is hidden). They do not overlap on the canvas, so one
    # frame holds all four.
    k.show(shadow_col, False)
    k.show(deck_col, True, camera=False)
    k.show(line_col, True)
    line_frames = []
    for f in range(FRAMES["belt"]):
        for conv in belts.values():
            v3.set_belt_phase(conv, f / FRAMES["belt"])
        line_frames.append(render_png(scene, f"line_{f}"))
    for conv in belts.values():
        v3.set_belt_phase(conv, 0.0)
    belt_meta = {
        bay: {
            "rect": sprite(line_frames[0], f"orbital_belt_{bay}", pad=3, within=regions[f"belt_{bay}"])["rect"],
            "anim": strip(f"orbital_belt_{bay}_anim", 1, regions[f"rubber_{bay}"], line_frames, LOOP_S["belt"]),
        }
        for bay in ORDER
    }

    # Pass 3: the four output ports. Their backs reach into the plinths, so the units are rendered
    # as holdouts: what a plinth hides of its port is cut out of the port.
    k.show(line_col, True, camera=False)
    k.show(ports_col, True)
    unit_objs = [o for col in cols.values() for o in col.objects]
    for obj in unit_objs:
        obj.visible_camera = True
        obj.is_holdout = True
    ports_png = render_png(scene, "ports")
    for obj in unit_objs:
        obj.is_holdout = False
    for bay in ORDER:
        belt_meta[bay]["port_rect"] = sprite(ports_png, f"orbital_port_{bay}", pad=3, within=regions[f"port_{bay}"])["rect"]
    k.show(ports_col, True, camera=False)

    # Pass 4: the core alone; then only its two intake ports that face the viewer.
    for col in cols.values():
        k.show(col, False)
    k.show(core_col, True)
    core_frames = []
    for f in range(FRAMES["core"]):
        v3.pose_core(core, f, FRAMES["core"], False)
        core_frames.append(render_png(scene, f"core_{f}"))
    v3.pose_core(core, 0, FRAMES["core"], True)
    core_lit = render_png(scene, "core_lit")
    v3.pose_core(core, 0, FRAMES["core"], False)
    near = {o for i in NEAR_PORTS for o in core.parts[f"port{i}"]}
    for obj in core_col.objects:
        obj.visible_camera = obj in near
    core_meta = {
        "rect": sprite(core_frames[0], "orbital_core")["rect"],
        "pulse_rect": tool("diff", core_frames[0], core_lit, MODELS_OUT_DIR / "orbital_core_pulse.webp", 4)["rect"],
        "ports_rect": sprite(render_png(scene, "core_ports"), "orbital_core_ports", pad=3)["rect"],
        "anim": strip("orbital_core_anim", 1, regions["core"], core_frames, LOOP_S["core"]),
    }
    k.show(core_col, False)

    # Pass 5: every unit alone, idle and active, over one loop of its working motion.
    modules: dict[str, dict] = {}
    for mod_id, unit in units.items():
        for other, col in cols.items():
            k.show(col, other == mod_id)
        stills, frames = {}, []
        for state in ("idle", "active"):
            row = []
            for f in range(FRAMES[mod_id]):
                POSE[mod_id](unit, f, state == "active")
                row.append(render_png(scene, f"{mod_id}_{state}_{f}"))
            stills[state] = sprite(row[0], f"orbital_{mod_id}_{state}")
            frames += row
        POSE[mod_id](unit, 0, False)
        rect = stills["idle"]["rect"]
        pad_u, pad_v = PAD_PX / CANVAS_W * 0.5, PAD_PX / CANVAS_H * 0.5
        box = hitboxes[mod_id]
        modules[mod_id] = {
            "idle_rect": rect,
            "active_rect": stills["active"]["rect"],
            "hitbox": [
                round(min(max(box[0], rect[0] + pad_u), rect[2]), 5),
                round(min(max(box[1], rect[1] + pad_v), rect[3]), 5),
                round(max(min(box[2], rect[2] - pad_u), rect[0]), 5),
                round(max(min(box[3], rect[3] - pad_v), rect[1]), 5),
            ],
            "anchor": anchors[mod_id],
            "idle_bytes": stills["idle"]["bytes"],
            "active_bytes": stills["active"]["bytes"],
            "anim": strip(f"orbital_{mod_id}_anim", 2, regions[mod_id], frames, LOOP_S[mod_id]),
        }

    # Pass 6: the light without a body. It is painted over everything, so everything solid is a
    # holdout here: what stands in front of a line or a sheet of light is cut out of it.
    solids = [core_col, ports_col, line_col, *cols.values()]
    for col in solids:
        k.show(col, True)
        for obj in col.objects:
            obj.is_holdout = True
    k.show(holo_col, True)
    holo_frames = []
    for f in range(FRAMES["holo"]):
        perf.turn_holo(pivots, f, FRAMES["holo"])
        holo_frames.append(render_png(scene, f"holo_{f}"))
    perf.turn_holo(pivots, 0, FRAMES["holo"])
    holo_meta = {
        "rect": sprite(holo_frames[0], "orbital_holo")["rect"],
        "anim": strip("orbital_holo_anim", 1, regions["holo"], holo_frames, LOOP_S["holo"]),
    }
    k.show(holo_col, False)
    k.show(links_col, True)
    links_meta = {"rect": sprite(render_png(scene, "links"), "orbital_links")["rect"]}
    k.show(links_col, False)
    for col in solids:
        for obj in col.objects:
            obj.is_holdout = False
    k.show(core_col, False)
    k.show(line_col, True, camera=False)
    k.show(ports_col, True, camera=False)

    # Pass 7: every product alone, half way down its belt, with its own contact shadow.
    for col in cols.values():
        k.show(col, False)
    item_cols = {}
    for bay, conv in belts.items():
        ux, uy = conv["dir"]
        at = lambda r, z=conv["top"]: (ux * r, uy * r, z)  # noqa: E731
        mid = (conv["r_from"] + conv["r_to"]) * 0.5
        item_cols[bay] = new_collection(f"Item_{bay}")
        v3.build_item(mats, item_cols[bay], bay, at(mid), yaw_deg=math.degrees(conv["yaw"]))
        add_item_floor(item_cols[bay], at(mid, conv["top"] + 0.001), conv["yaw"])
        belt_meta[bay].update({
            "item_rect": sprite(render_png(scene, f"item_{bay}"), f"orbital_item_{bay}", pad=3)["rect"],
            "from": project_world_point(scene, cam, at(conv["r_from"])),
            "to": project_world_point(scene, cam, at(conv["r_to"])),
            "travel_s": round((conv["r_from"] - conv["r_to"]) / BELT_SPEED, 3),
            "slots": SLOTS,
            "back": bay in BACK,
        })
        k.show(item_cols[bay], False)

    write_manifest("orbital_meta", {
        "canvas_w": CANVAS_W,
        "canvas_h": CANVAS_H,
        "base": {"rect": base_meta["rect"], "bytes": base_meta["bytes"]},
        "core": core_meta,
        "modules": modules,
        "belts": belt_meta,
        "links": links_meta,
        "holo": holo_meta,
        # The two ends of each relay link: the unit's mast and the ring over the core's.
        "link_from": {mod_id: project_world_point(scene, cam, tuple(p)) for mod_id, p in link_from.items()},
        "link_to": project_world_point(scene, cam, tuple(link_to)),
    })

    k.show(shadow_col, True)
    k.show(deck_col, True)
    k.show(line_col, True)
    k.show(ports_col, True)
    k.show(core_col, True)
    k.show(links_col, True)
    k.show(holo_col, True)
    for mod_id, col in cols.items():
        k.show(col, True)
        k.show(item_cols[mod_id], True)
        units[mod_id].set_active(mod_id == "cpu")
    save_blend("orbital_diorama")
    composite_preview(PREVIEW_OUT_DIR / "orbital_preview_composite.png")
    print("[Orbital] done")


if __name__ == "__main__":
    main()
