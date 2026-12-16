"""CorePilot hardware-bay heroes (Blender 5.3 Cycles), AIC style: the processing unit and the
power-regulation deck.

Written to `crates/corepilot-ui/assets/models/`:
  - `cpu_{light,dark}.webp` + `cpu_meta.json`: processing unit; CCD0 / CCD1 / IOD boxes, 32 core
    slots (4 x 4 per CCD), anchors
  - `smu_{light,dark}.webp` + `smu_meta.json`: power-regulation unit feeding the processing unit
    over a light belt; VRM box, 16 core slots (2 x 4 per CCD), anchors

Schemas: `model_assets.rs` (`CpuModelMeta`, `SmuModelMeta`).

Run:
    blender --background --python assets/blender/model_cpu_smu.py
"""

from __future__ import annotations

import sys
from pathlib import Path

SCRIPT_DIR = Path(__file__).resolve().parent
if str(SCRIPT_DIR) not in sys.path:
    sys.path.insert(0, str(SCRIPT_DIR))

import aic_kit as k  # noqa: E402
import aic_units_v3 as v3  # noqa: E402
import common_studio as cs  # noqa: E402


GANTRY_SPAN = (0.12, 0.80)


def _die_meta(scene, cam, unit: k.Unit) -> dict:
    """Boxes and anchors of the three dies of a processing unit."""
    top = {part: unit.meshes(part)[0] for part in ("ccd0", "ccd1", "iod")}
    return {
        "boxes": {part: cs.project_objects_bbox(scene, cam, [obj]) for part, obj in top.items()},
        "anchors": {part: cs.project_world_point(scene, cam, k.grid_points(obj, 1, 1)[0]) for part, obj in top.items()},
        "objs": top,
    }


def build_and_render_cpu() -> None:
    scene = cs.reset_scene()
    res_x, res_y = 1360, 880
    cs.configure_cycles_optix(scene, res_x=res_x, res_y=res_y, samples=128)
    k.apply_look(scene)
    mats = k.aic_materials()
    cs.add_shadow_catcher_floor(z=0.0, size=48.0, col=cs.new_collection("StudioFloor"))
    col = cs.new_collection("CPU_Hero")
    unit = k.build_cpu_unit(mats, col, (0.0, 0.0, 0.0), yaw_deg=0.0, scale=1.78, name="cpu", cores=(4, 4), hero=True)
    # The facility frame of the third generation: a portal on the east half of the back edge (deck
    # z = socket top - 0.10). The west half stays empty: the page prints CLOCK above it.
    v3.dress_hero(unit, 1.9, 1.9, unit.zs - 0.10, "CPU-01", span=GANTRY_SPAN)
    unit.set_active(True)
    # Pulled back by a tenth so the gantry stays inside the frame.
    cam = cs.setup_camera(scene, loc=(-2.04, -7.83, 8.34), target=(0.04, -0.32, 0.22), lens_mm=62.0)

    dies = _die_meta(scene, cam, unit)
    slots = k.grid_points(dies["objs"]["ccd0"], 4, 4) + k.grid_points(dies["objs"]["ccd1"], 4, 4)
    core_slots = [cs.project_world_point(scene, cam, pt) for pt in slots]
    step_u, step_v = k.slot_steps(core_slots[:16], cols=4, rows=4)
    anchors = dict(dies["anchors"])
    anchors["socket"] = cs.project_world_point(scene, cam, unit.world((0.0, -0.80, unit.zs)))

    k.render_hero(scene, "cpu", light_scale=1.15, center=(0.0, 0.0, 0.30))
    cs.save_blend("cpu_am5")
    cs.write_manifest("cpu_meta", {
        "width": res_x,
        "height": res_y,
        "bbox": cs.project_objects_bbox(scene, cam, unit.meshes()),
        "ccd0_box": dies["boxes"]["ccd0"],
        "ccd1_box": dies["boxes"]["ccd1"],
        "iod_box": dies["boxes"]["iod"],
        "anchors": anchors,
        "core_slots": core_slots,
        "slot_u_step": step_u,
        "slot_v_step": step_v,
    })
    print("[CPU] done")


def build_and_render_smu() -> None:
    scene = cs.reset_scene()
    res_x, res_y = 1280, 740
    cs.configure_cycles_optix(scene, res_x=res_x, res_y=res_y, samples=128)
    k.apply_look(scene)
    mats = k.aic_materials()
    cs.add_shadow_catcher_floor(z=0.0, size=48.0, col=cs.new_collection("StudioFloor"))
    col = cs.new_collection("SMU_Hero")

    vrm = k.build_vrm_unit(mats, col, (-1.95, 0.05, 0.0), yaw_deg=0.0, scale=0.98, name="vrm")
    cpu = k.build_cpu_unit(mats, col, (1.10, -0.35, 0.0), yaw_deg=0.0, scale=1.36, name="cpu", cores=(4, 2), hero=True)
    v3.dress_hero(cpu, 1.9, 1.9, cpu.zs - 0.10, "CPU-01", span=GANTRY_SPAN)
    link = k.Unit("link", col, mats)
    k.belt(link, "Feed", (-1.00, -0.35), (-0.22, -0.35), 0.40, 0.012, arrows=2)
    for unit in (vrm, cpu):
        unit.set_active(True)
    cam = cs.setup_camera(scene, loc=(-3.30, -9.45, 7.90), target=(-0.06, -0.36, 0.30), lens_mm=60.0)

    dies = _die_meta(scene, cam, cpu)
    slots = k.grid_points(dies["objs"]["ccd0"], 2, 4) + k.grid_points(dies["objs"]["ccd1"], 2, 4)
    core_slots = [cs.project_world_point(scene, cam, pt) for pt in slots]
    step_u, step_v = k.slot_steps(core_slots[:8], cols=4, rows=2)
    anchors = dict(dies["anchors"])
    anchors["vrm"] = cs.project_world_point(scene, cam, vrm.world((0.29, 0.0, vrm.zs + 0.22)))
    anchors["eps_power"] = cs.project_world_point(scene, cam, vrm.world((0.34, 1.26, vrm.zs + 0.34)))
    anchors["heatsink"] = cs.project_world_point(scene, cam, vrm.world((-0.46, 0.0, vrm.zs + 0.92)))

    k.render_hero(scene, "smu", light_scale=1.25, center=(0.0, 0.0, 0.35))
    cs.save_blend("smu_vrm")
    cs.write_manifest("smu_meta", {
        "width": res_x,
        "height": res_y,
        "bbox": cs.project_objects_bbox(scene, cam, vrm.meshes() + cpu.meshes() + link.meshes()),
        "ccd0_box": dies["boxes"]["ccd0"],
        "ccd1_box": dies["boxes"]["ccd1"],
        "iod_box": dies["boxes"]["iod"],
        "vrm_box": cs.project_objects_bbox(scene, cam, vrm.meshes("vrm")),
        "anchors": anchors,
        "core_slots_16": core_slots,
        "slot_u_step": step_u,
        "slot_v_step": step_v,
    })
    print("[SMU] done")


def main() -> None:
    cs.ensure_dirs()
    build_and_render_cpu()
    build_and_render_smu()


if __name__ == "__main__":
    main()
