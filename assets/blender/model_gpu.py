"""CorePilot hardware-bay hero (Blender 5.3 Cycles), AIC style: the render unit.

Written to `crates/corepilot-ui/assets/models/`:
  - `gpu_{light,dark}.webp`
  - `gpu_rotor_{light,dark}.webp`: the two rotors turning one blade pitch (one atlas row; cell 0
    is the still under it)
  - `gpu_meta.json`: anchors (die, fans, memory, power head, slot edge, I/O plate), hit boxes and
    the rotor atlases (schema: `GpuModelMeta` in `model_assets.rs`)

Run:
    blender --background --python assets/blender/model_gpu.py              (everything)
    blender --background --python assets/blender/model_gpu.py -- rotor     (only the rotor atlases,
                                                     merged into the existing gpu_meta.json)
"""

from __future__ import annotations

import json
import subprocess
import sys
from pathlib import Path

import bpy

SCRIPT_DIR = Path(__file__).resolve().parent
if str(SCRIPT_DIR) not in sys.path:
    sys.path.insert(0, str(SCRIPT_DIR))

import aic_kit as k  # noqa: E402
import aic_units_v3 as v3  # noqa: E402
import common_studio as cs  # noqa: E402

ARGS = sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else []
LIGHT_SCALE = 1.15
LIGHT_CENTER = (0.0, 0.0, 0.35)
# One blade pitch (40 deg, nine blades) in 8 frames; that pitch takes ROTOR_LOOP_S at 100 % duty.
ROTOR_FRAMES = 8
ROTOR_LOOP_S = 0.20
FRAME_DIR = cs.PREVIEW_OUT_DIR / "gpu_frames"


def tool(*args) -> dict:
    proc = subprocess.run(["python", "-I", str(SCRIPT_DIR / "sprite_tools.py"), *(str(a) for a in args)],
                          check=True, capture_output=True, text=True)
    return json.loads(proc.stdout.strip().splitlines()[-1])


def render_rotor(scene, cam, unit, res_x: int, res_y: int) -> dict:
    """Each theme's rotor frames, rendered only around the two fans, cut into an atlas."""
    u0, v0, u1, v1 = k.screen_bbox(scene, cam, unit.meshes("fan_left") + unit.meshes("fan_right"))
    m = 4
    region = f"{int(u0 * res_x) - m},{int(v0 * res_y) - m},{int(u1 * res_x) + 1 + m},{int(v1 * res_y) + 1 + m}"
    r = scene.render
    r.use_border, r.use_crop_to_border = True, False
    # Blender's border runs from the bottom; 30 px more on every side keeps the denoiser's edge away.
    r.border_min_x, r.border_max_x = max(0.0, u0 - 30 / res_x), min(1.0, u1 + 30 / res_x)
    r.border_min_y, r.border_max_y = max(0.0, 1.0 - v1 - 30 / res_y), min(1.0, 1.0 - v0 + 30 / res_y)
    r.image_settings.file_format = "PNG"
    r.image_settings.color_mode = "RGBA"
    FRAME_DIR.mkdir(parents=True, exist_ok=True)
    out = {}
    for mode in ("light", "dark"):
        k.setup_lighting(scene, mode, scale=LIGHT_SCALE, center=LIGHT_CENTER)
        frames = []
        for f in range(ROTOR_FRAMES):
            v3.pose_fans(unit, f, ROTOR_FRAMES, True)
            r.filepath = str(FRAME_DIR / f"{mode}_{f}.png")
            bpy.ops.render.render(write_still=True)
            frames.append(r.filepath)
        info = tool("strip", cs.MODELS_OUT_DIR / f"gpu_rotor_{mode}.webp", 1, 2, region, *frames)
        info["loop_s"] = ROTOR_LOOP_S
        out[mode] = info
    unit.spin(0.0)
    r.use_border = False
    return out


def main() -> None:
    cs.ensure_dirs()
    scene = cs.reset_scene()
    res_x, res_y = 1440, 860
    cs.configure_cycles_optix(scene, res_x=res_x, res_y=res_y, samples=128)
    k.apply_look(scene)
    mats = k.aic_materials()
    cs.add_shadow_catcher_floor(z=0.0, size=48.0, col=cs.new_collection("StudioFloor"))
    col = cs.new_collection("GPU_Hero")
    unit = k.build_gpu_unit(mats, col, (0.0, 0.0, 0.0), yaw_deg=0.0, scale=1.72, name="gpu", hero=True)
    # The facility frame of the third generation: a gantry behind the card. Its west end stops short
    # of the corner: the page prints BOARD PWR above it.
    v3.dress_hero(unit, 2.30, 1.50, unit.z, "GPU-02", span=(-0.72, 1.0))
    unit.set_active(True)
    cam = cs.setup_camera(scene, loc=(3.45, -7.25, 5.25), target=(0.06, -0.02, 0.34), lens_mm=65.0)

    if "rotor" in ARGS:
        path = cs.MODELS_OUT_DIR / "gpu_meta.json"
        meta = json.loads(path.read_text(encoding="utf-8"))
        meta["rotor"] = render_rotor(scene, cam, unit, res_x, res_y)
        cs.write_manifest("gpu_meta", meta)
        print("[GPU] rotor done")
        return

    def uv(local):
        return cs.project_world_point(scene, cam, unit.world(local))

    def box(*parts):
        return cs.project_objects_bbox(scene, cam, [o for part in parts for o in unit.meshes(part)])

    anchors = {
        "die": uv((0.0, 0.0, unit.top + 0.03)),
        "fan_left": uv((-0.50, 0.0, unit.top + 0.03)),
        "fan_right": uv((0.50, 0.0, unit.top + 0.03)),
        "vram": uv((0.0, -0.52, unit.zs + 0.15)),
        "power_header": uv((1.06, 0.22, unit.zs + 0.19)),
        "pcie_edge": uv((0.10, -0.56, unit.z + 0.05)),
        "io_bracket": uv((-1.04, 0.0, unit.zs + 0.18)),
    }
    hitboxes = {
        "die": box("die"),
        "fans": box("fan_left", "fan_right"),
        "vram": box("vram"),
        "power": box("power"),
    }

    k.render_hero(scene, "gpu", light_scale=LIGHT_SCALE, center=LIGHT_CENTER)
    cs.save_blend("gpu_assembly")
    cs.write_manifest("gpu_meta", {
        "width": res_x,
        "height": res_y,
        "bbox": cs.project_objects_bbox(scene, cam, unit.meshes()),
        "anchors": anchors,
        "hitboxes": hitboxes,
        "rotor": render_rotor(scene, cam, unit, res_x, res_y),
    })
    print("[GPU] done")


if __name__ == "__main__":
    main()
