"""CorePilot Control Nexus diorama (Blender 5.3 Cycles), third generation: six units in the form
language of the game's facilities (`aic_units_v3.py`) around a protocol core on a charcoal deck.

Layers written to `crates/corepilot-ui/assets/models/`:
  - `nexus_base_{light,dark}.webp`: wide slate deck, central routing node, one light belt per bay
  - `nexus_{cpu,gpu,mem,disk,net,pwr}_{idle,active}_{light,dark}.webp`: each unit alone
  - `nexus_meta.json`: rects, hitboxes and callout anchors (schema: `model_assets.rs`)

Run:
    blender --background --python assets/blender/model_nexus.py
"""

from __future__ import annotations

import subprocess
import sys
from pathlib import Path

import bpy

SCRIPT_DIR = Path(__file__).resolve().parent
if str(SCRIPT_DIR) not in sys.path:
    sys.path.insert(0, str(SCRIPT_DIR))

import aic_kit as k  # noqa: E402
import aic_units_v3 as v3  # noqa: E402
from common_studio import (  # noqa: E402
    MODELS_OUT_DIR,
    PREVIEW_OUT_DIR,
    add_shadow_catcher_floor,
    configure_cycles_optix,
    ensure_dirs,
    new_collection,
    project_world_point,
    render_to_webp,
    reset_scene,
    save_blend,
    setup_camera,
    write_manifest,
)

CANVAS_W = 1200
CANVAS_H = 900
SAMPLES = 96
PAD_PX = 8
ORDER = ("cpu", "gpu", "mem", "disk", "net", "pwr")

BAYS = {
    "cpu": (-1.72, 2.08),
    "disk": (1.78, 2.12),
    "mem": (-3.98, 0.34),
    "pwr": (4.10, 0.52),
    "gpu": (-1.46, -2.20),
    "net": (1.34, -2.26),
}
YAWS = {"cpu": 10.0, "disk": -16.0, "mem": 22.0, "pwr": -20.0, "gpu": -10.0, "net": 14.0}
BUILDERS = {
    "cpu": (v3.build_cpu_tower, 0.98),
    "disk": (v3.build_disk_stash, 0.96),
    "mem": (v3.build_mem_bank, 0.96),
    "pwr": (v3.build_pwr_cell, 0.96),
    "gpu": (v3.build_gpu_array, 0.92),
    "net": (v3.build_net_relay, 0.96),
}


def composite_preview(mode: str, out_path: Path) -> None:
    helper = r"""
import json, sys
from PIL import Image
models_dir, mode, out_path = sys.argv[1:4]
meta = json.loads(open(models_dir + "/nexus_meta.json", encoding="utf-8").read())
W, H = meta["canvas_w"], meta["canvas_h"]
bg = (25, 25, 25, 255) if mode == "dark" else (242, 242, 242, 255)
canvas = Image.new("RGBA", (W, H), bg)
def paste(fname, rect):
    im = Image.open(models_dir + "/" + fname).convert("RGBA")
    canvas.alpha_composite(im, (round(rect[0] * W), round(rect[1] * H)))
paste(f"nexus_base_{mode}.webp", meta["base"][mode + "_rect"])
order = sorted(meta["modules"], key=lambda m: meta["modules"][m]["hitbox"][3])
for mod_id in order:
    m = meta["modules"][mod_id]
    state = "active" if mod_id in ("cpu", "net") else "idle"
    paste(f"nexus_{mod_id}_{state}_{mode}.webp", m[f"{state}_rect_{mode}"])
canvas.convert("RGB").save(out_path, "PNG")
"""
    subprocess.run(["python", "-c", helper, str(MODELS_OUT_DIR), mode, str(out_path)], check=True)


def main() -> None:
    ensure_dirs()
    scene = reset_scene()
    configure_cycles_optix(scene, CANVAS_W, CANVAS_H, samples=SAMPLES)
    k.apply_look(scene)
    mats = k.aic_materials()
    cam_obj = setup_camera(scene, loc=(-1.25, -18.5, 14.5), target=(0.0, -0.02, 0.28), lens_mm=65.0)

    shadow_col = new_collection("ShadowFloor")
    add_shadow_catcher_floor(z=0.0, size=40.0, col=shadow_col)
    deck_col = new_collection("Deck")
    deck = k.build_octa_deck(mats, deck_col, BAYS, 11.1, 7.3, yaws=YAWS,
                             core=lambda m, c, loc, name: v3.build_protocol_core(m, c, loc, yaw_deg=0.0, scale=1.25, name=name))

    units: dict[str, k.Unit] = {}
    cols: dict[str, bpy.types.Collection] = {}
    for mod_id, (builder, scale) in BUILDERS.items():
        cols[mod_id] = new_collection(f"Mod_{mod_id}")
        units[mod_id] = builder(mats, cols[mod_id], (*BAYS[mod_id], deck.deck_z), YAWS[mod_id], scale, name=mod_id)
    bpy.context.view_layer.update()

    def body(unit: k.Unit) -> list[bpy.types.Object]:
        masts = set(unit.parts.get("mast", []))
        return [o for o in unit.meshes() if o not in masts]

    hitboxes = {mod_id: k.screen_bbox(scene, cam_obj, body(unit)) for mod_id, unit in units.items()}
    k.assert_no_overlap(hitboxes)
    modules: dict[str, dict] = {
        mod_id: {
            "hitbox": hitboxes[mod_id],
            "anchor": project_world_point(scene, cam_obj, (*BAYS[mod_id], deck.deck_z + 0.45)),
        }
        for mod_id in ORDER
    }
    base: dict[str, object] = {}

    for mode in ("light", "dark"):
        k.setup_lighting(scene, mode, scale=1.45, center=(0.0, 0.0, 0.35))
        for mod_id, unit in units.items():
            unit.set_active(False)
            k.show(cols[mod_id], True, camera=False)
        k.show(deck_col, True)
        k.show(shadow_col, True)
        info = render_to_webp(scene, MODELS_OUT_DIR / f"nexus_base_{mode}.webp", crop_alpha=True, pad_px=PAD_PX, feather_px=40)
        base[f"{mode}_rect"] = info["rect"]
        base[f"{mode}_bytes"] = info["bytes"]

        k.show(shadow_col, False)
        k.show(deck_col, True, camera=False)
        for mod_id in ORDER:
            for other, col in cols.items():
                k.show(col, other == mod_id)
            for state in ("idle", "active"):
                units[mod_id].set_active(state == "active")
                info = render_to_webp(
                    scene, MODELS_OUT_DIR / f"nexus_{mod_id}_{state}_{mode}.webp", crop_alpha=True, pad_px=PAD_PX
                )
                modules[mod_id][f"{state}_rect_{mode}"] = info["rect"]
                modules[mod_id][f"{state}_bytes_{mode}"] = info["bytes"]

    write_manifest("nexus_meta", {"canvas_w": CANVAS_W, "canvas_h": CANVAS_H, "base": base, "modules": modules})

    k.show(shadow_col, True)
    k.show(deck_col, True)
    for mod_id, col in cols.items():
        k.show(col, True)
        units[mod_id].set_active(mod_id == "cpu")
    save_blend("nexus_diorama")
    composite_preview("light", PREVIEW_OUT_DIR / "nexus_preview_light.png")
    composite_preview("dark", PREVIEW_OUT_DIR / "nexus_preview_dark.png")
    print("[Nexus] done")


if __name__ == "__main__":
    main()
