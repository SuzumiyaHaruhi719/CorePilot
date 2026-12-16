"""Blender 5.3.0 Cycles OptiX CAD Generator — Industrial NVMe Storage Monolith Kit.

Builds a modular precision CNC server-rack NVMe storage tower system for CorePilot's
Storage Topography (`storage_topo.rs`):
  1. `storage_pedestal_{light,dark}.webp`      — Heavy chamfered drive dock pedestal + soft contact shadow
  2. `storage_blade_{idle,active,warn}_{light,dark}.webp` — Stackable 1U modular NVMe blade slice
  3. `storage_cap_{idle,active,warn}_{light,dark}.webp`   — Machined top bezel crown + optical telemetry plate

Uses a true orthographic architectural camera (30 deg yaw, 24 deg pitch) so vertical edges
have exact 0.000 deg tilt and arbitrary 1..6-tier blade stacks align to sub-pixel precision.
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

from common_studio import (
    MODELS_OUT_DIR,
    PREVIEW_OUT_DIR,
    _apply_smooth_and_bevel,
    _make_bsdf_mat,
    add_chamfer_box,
    add_cylinder,
    add_octa_plate,
    add_ring_tube,
    add_shadow_catcher_floor,
    add_torx_screw,
    assign_mat,
    build_material_library,
    configure_cycles_optix,
    ensure_dirs,
    link_obj,
    new_collection,
    project_world_point,
    render_to_webp,
    reset_scene,
    save_blend,
    set_collection_visibility,
    setup_camera,
    setup_studio_lighting,
    write_manifest,
)

# ---------------------------------------------------------------------------
# Architectural Kit Metric Constants
# ---------------------------------------------------------------------------

RES_X = 512
RES_Y = 640
SAMPLES = 80
ORTHO_SCALE = 4.25  # Generous horizontal span so soft floor shadows fade cleanly inside 512px
CAM_YAW_DEG = 30.0  # Front-right architectural axonometric yaw
CAM_PITCH_DEG = 24.0  # Architectural elevation pitch
CAM_DIST = 18.0
CAM_TARGET_Z = 0.26

PEDESTAL_DECK_Z = 0.520  # World Z where Blade 0 local z=0 seats
BLADE_PITCH_Z = 0.440  # Exact vertical pitch per stacked 1U blade slice
CAP_TOP_Z = 0.215  # Exact top-center world Z of Cap for callout leaders


# ---------------------------------------------------------------------------
# Specialized Storage Monolith Materials & Octagonal Frame Geometry
# ---------------------------------------------------------------------------


def build_storage_materials(mats: dict[str, bpy.types.Material]) -> dict[str, bpy.types.Material]:
    """Extend shared Endfield material library with storage-specific optical/core finishes."""
    extra = {
        # Dark stealth gunmetal-titanium armor for Warm Obsidian Dark studio renders
        "obsidian_titanium": _make_bsdf_mat(
            "EF_StorageObsidianTi",
            (0.165, 0.172, 0.185, 1.0),
            metallic=0.78,
            roughness=0.25,
            coat_weight=0.20,
            coat_roughness=0.14,
            micro_bump_scale=220.0,
            micro_bump_strength=0.03,
        ),
        # Satin silver-graphite architectural core for IDLE blades
        "core_idle": _make_bsdf_mat(
            "EF_StorageCoreIdle",
            (0.22, 0.235, 0.255, 1.0),
            metallic=0.76,
            roughness=0.26,
            coat_weight=0.28,
            coat_roughness=0.14,
            micro_bump_scale=160.0,
            micro_bump_strength=0.025,
            brushed_axis="X",
        ),
        # Rich AgX-calibrated Protocol Yellow (#F5D800) inner core emitter
        "core_active": _make_bsdf_mat(
            "EF_StorageCoreActive",
            (0.98, 0.82, 0.002, 1.0),
            metallic=0.20,
            roughness=0.22,
            coat_weight=0.35,
            emission_color=(1.0, 0.84, 0.001, 1.0),
            emission_strength=1.85,
        ),
        # Rich AgX-calibrated Critical Crimson inner core emitter (deep ruby-red, never pink!)
        "core_warn": _make_bsdf_mat(
            "EF_StorageCoreWarn",
            (0.76, 0.025, 0.032, 1.0),
            metallic=0.25,
            roughness=0.22,
            coat_weight=0.35,
            emission_color=(0.94, 0.028, 0.036, 1.0),
            emission_strength=1.75,
        ),
        # Deep smoked optical glass/acrylic frosted core diffuser (translucent to internal glow)
        "crystal_idle": _make_bsdf_mat(
            "EF_StorageCrystalIdle",
            (0.56, 0.59, 0.63, 1.0),
            metallic=0.06,
            roughness=0.20,
            transmission=0.66,
            ior=1.49,
            coat_weight=0.48,
            coat_roughness=0.05,
        ),
        # Vivid Endfield Protocol Yellow (#F5D800) frosted optical diffuser
        "crystal_active": _make_bsdf_mat(
            "EF_StorageCrystalActive",
            (0.98, 0.84, 0.004, 1.0),
            metallic=0.03,
            roughness=0.18,
            transmission=0.62,
            ior=1.49,
            coat_weight=0.52,
            coat_roughness=0.05,
            emission_color=(1.0, 0.85, 0.002, 1.0),
            emission_strength=0.24,
        ),
        # Deep Critical Crimson frosted optical diffuser (saturated ruby tint under AgX)
        "crystal_warn": _make_bsdf_mat(
            "EF_StorageCrystalWarn",
            (0.74, 0.030, 0.038, 1.0),
            metallic=0.04,
            roughness=0.18,
            transmission=0.62,
            ior=1.49,
            coat_weight=0.52,
            coat_roughness=0.05,
            emission_color=(0.92, 0.030, 0.040, 1.0),
            emission_strength=0.18,
        ),
        # Bright Protocol Yellow LED filament
        "yellow_led_rich": _make_bsdf_mat(
            "EF_StorageYellowLED",
            (1.0, 0.76, 0.004, 1.0),
            metallic=0.0,
            roughness=0.10,
            emission_color=(1.0, 0.76, 0.003, 1.0),
            emission_strength=3.2,
        ),
        # Bright crimson LED telemetry filament
        "crimson_emissive": _make_bsdf_mat(
            "EF_CrimsonLED",
            (0.96, 0.035, 0.045, 1.0),
            metallic=0.0,
            roughness=0.10,
            emission_color=(1.0, 0.035, 0.045, 1.0),
            emission_strength=3.6,
        ),
        # Subtle graphite LED off state
        "led_idle": _make_bsdf_mat(
            "EF_IdleLED",
            (0.32, 0.35, 0.38, 1.0),
            metallic=0.25,
            roughness=0.22,
            emission_color=(0.55, 0.62, 0.70, 1.0),
            emission_strength=0.22,
        ),
        # Dark bead-blasted elastomer foot pads
        "rubber_pad": _make_bsdf_mat(
            "EF_RubberPad",
            (0.022, 0.023, 0.025, 1.0),
            metallic=0.0,
            roughness=0.72,
        ),
    }
    merged = dict(mats)
    merged.update(extra)
    return merged


def add_octa_frame_ring(
    name: str,
    outer_sx: float,
    outer_sy: float,
    inner_sx: float,
    inner_sy: float,
    sz: float,
    outer_cut: float,
    inner_cut: float,
    loc: tuple[float, float, float] = (0.0, 0.0, 0.0),
    bevel: float = 0.012,
    segments: int = 3,
    mat: bpy.types.Material | None = None,
    col: bpy.types.Collection | None = None,
) -> bpy.types.Object:
    """Create a true hollow chamfered octagonal bezel frame (for recessed optical top bays)."""

    def octa_pts(sx: float, sy: float, cut: float) -> list[tuple[float, float]]:
        hx, hy = sx * 0.5, sy * 0.5
        c = min(cut, hx * 0.8, hy * 0.8)
        return [
            (-hx + c, -hy),
            (hx - c, -hy),
            (hx, -hy + c),
            (hx, hy - c),
            (hx - c, hy),
            (-hx + c, hy),
            (-hx, hy - c),
            (-hx, -hy + c),
        ]

    o_pts = octa_pts(outer_sx, outer_sy, outer_cut)
    i_pts = octa_pts(inner_sx, inner_sy, inner_cut)
    hz = sz * 0.5

    mesh = bpy.data.meshes.new(name + "_Mesh")
    bm = bmesh.new()
    o_bot = [bm.verts.new((x, y, -hz)) for x, y in o_pts]
    o_top = [bm.verts.new((x, y, hz)) for x, y in o_pts]
    i_bot = [bm.verts.new((x, y, -hz)) for x, y in i_pts]
    i_top = [bm.verts.new((x, y, hz)) for x, y in i_pts]

    n = len(o_pts)
    for k in range(n):
        kn = (k + 1) % n
        bm.faces.new([o_bot[k], o_bot[kn], o_top[kn], o_top[k]])
        bm.faces.new([i_bot[kn], i_bot[k], i_top[k], i_top[kn]])
        bm.faces.new([o_top[k], o_top[kn], i_top[kn], i_top[k]])
        bm.faces.new([i_bot[k], i_bot[kn], o_bot[kn], o_bot[k]])

    bmesh.ops.recalc_face_normals(bm, faces=bm.faces)
    bm.to_mesh(mesh)
    bm.free()

    obj = bpy.data.objects.new(name, mesh)
    obj.location = Vector(loc)
    link_obj(obj, col)
    assign_mat(obj, mat)
    wall = min((outer_sx - inner_sx) * 0.5, (outer_sy - inner_sy) * 0.5)
    _apply_smooth_and_bevel(obj, bevel=min(bevel, wall * 0.28, sz * 0.30), segments=segments)
    return obj


def add_angled_louvers(
    name: str,
    count: int,
    z_min: float,
    z_max: float,
    span_y: float,
    fin_depth_x: float,
    fin_thick: float,
    loc_x: float,
    tilt_deg: float,
    mat: bpy.types.Material,
    col: bpy.types.Collection,
) -> bpy.types.Object:
    """Create a unified bmesh array of angled precision CNC horizontal cooling louvers on +X/-X."""
    mesh = bpy.data.meshes.new(name + "_Mesh")
    bm = bmesh.new()
    tilt_rad = math.radians(tilt_deg)
    rot_m = Euler((0.0, tilt_rad, 0.0), "XYZ").to_matrix().to_4x4()
    step_z = (z_max - z_min) / max(count - 1, 1)
    for i in range(count):
        fz = z_min + i * step_z
        ret = bmesh.ops.create_cube(bm, size=1.0)
        bmesh.ops.scale(bm, vec=Vector((fin_depth_x, span_y, fin_thick)), verts=ret["verts"])
        bmesh.ops.transform(bm, matrix=rot_m, verts=ret["verts"])
        bmesh.ops.translate(bm, vec=Vector((loc_x, 0.0, fz)), verts=ret["verts"])
    bmesh.ops.recalc_face_normals(bm, faces=bm.faces)
    bm.to_mesh(mesh)
    bm.free()
    obj = bpy.data.objects.new(name, mesh)
    link_obj(obj, col)
    assign_mat(obj, mat)
    _apply_smooth_and_bevel(obj, bevel=min(fin_thick * 0.25, 0.003), segments=2)
    return obj


# ---------------------------------------------------------------------------
# Assembly 1: Heavy Server-Rack NVMe Drive Dock Pedestal (z = 0.00 .. 0.52)
# ---------------------------------------------------------------------------


def build_pedestal(
    mats: dict[str, bpy.types.Material],
) -> tuple[bpy.types.Collection, list[bpy.types.Object]]:
    col = new_collection("Pedestal")
    armor_objs: list[bpy.types.Object] = []

    # 1. Four precision vibration-damping machined feet lifting the plinth for soft floor shadow
    for ix, sx in enumerate((-1.0, 1.0)):
        for iy, sy in enumerate((-1.0, 1.0)):
            fx, fy = sx * 0.72, sy * 0.72
            add_cylinder(
                f"Ped_FootPad_{ix}_{iy}",
                radius=0.150,
                depth=0.032,
                loc=(fx, fy, 0.016),
                vertices=32,
                bevel=0.006,
                mat=mats["rubber_pad"],
                col=col,
            )
            add_cylinder(
                f"Ped_FootCollar_{ix}_{iy}",
                radius=0.130,
                depth=0.026,
                loc=(fx, fy, 0.044),
                vertices=32,
                bevel=0.005,
                mat=mats["brushed_alu"],
                col=col,
            )
            add_cylinder(
                f"Ped_FootBoss_{ix}_{iy}",
                radius=0.116,
                depth=0.030,
                loc=(fx, fy, 0.068),
                vertices=24,
                bevel=0.004,
                mat=mats["anodized_dark"],
                col=col,
            )

    # 2. Heavy chamfered octagonal lower plinth (dark anodized structural dock base)
    add_octa_plate(
        "Ped_LowerPlinth",
        sx=1.96,
        sy=1.96,
        sz=0.205,
        corner_cut=0.28,
        loc=(0.0, 0.0, 0.175),
        bevel=0.018,
        segments=3,
        mat=mats["obsidian_chassis"],
        col=col,
    )

    # Crisp machined brushed-aluminum waist separation ring catching studio key light
    add_octa_plate(
        "Ped_WaistRing",
        sx=1.84,
        sy=1.84,
        sz=0.036,
        corner_cut=0.23,
        loc=(0.0, 0.0, 0.292),
        bevel=0.007,
        segments=2,
        mat=mats["brushed_alu"],
        col=col,
    )

    # 3. Upper dark-anodized drive dock housing
    add_octa_plate(
        "Ped_UpperDock",
        sx=1.78,
        sy=1.78,
        sz=0.212,
        corner_cut=0.21,
        loc=(0.0, 0.0, 0.412),
        bevel=0.016,
        segments=3,
        mat=mats["anodized_dark"],
        col=col,
    )

    # 4. Corner titanium armor clamp cheeks flush-fitted to the 45-deg octagonal chamfers
    for idx, (sx, sy) in enumerate(((-1, -1), (1, -1), (1, 1), (-1, 1))):
        ang = math.atan2(sy, sx) - math.pi * 0.5
        armor_objs.append(
            add_chamfer_box(
                f"Ped_CornerArmor_{idx}",
                size=(0.34, 0.068, 0.175),
                loc=(sx * 0.845, sy * 0.845, 0.180),
                rot=(0.0, 0.0, ang),
                bevel=0.010,
                mat=mats["ceramic_titanium"],
                col=col,
            )
        )
        armor_objs.append(
            add_chamfer_box(
                f"Ped_CornerUpperBrace_{idx}",
                size=(0.25, 0.056, 0.168),
                loc=(sx * 0.785, sy * 0.785, 0.412),
                rot=(0.0, 0.0, ang),
                bevel=0.008,
                mat=mats["ceramic_titanium"],
                col=col,
            )
        )

    # 5. Front (-Y) stainless quick-release NVMe latch bar + recessed bay + Torx hardware
    add_chamfer_box(
        "Ped_FrontRecessPlate",
        size=(1.18, 0.06, 0.145),
        loc=(0.0, -0.880, 0.405),
        bevel=0.008,
        mat=mats["obsidian_chassis"],
        col=col,
    )
    # Twin clevis latch hinges
    for side, tag in ((-1.0, "L"), (1.0, "R")):
        add_chamfer_box(
            f"Ped_LatchClevis_{tag}",
            size=(0.085, 0.095, 0.105),
            loc=(side * 0.44, -0.922, 0.405),
            bevel=0.008,
            mat=mats["brushed_alu"],
            col=col,
        )
        add_cylinder(
            f"Ped_LatchPivotPin_{tag}",
            radius=0.022,
            depth=0.115,
            loc=(side * 0.44, -0.942, 0.405),
            rot=(0.0, 0.0, 0.0),
            vertices=18,
            bevel=0.003,
            mat=mats["stainless"],
            col=col,
        )
    # Main horizontal stainless latch bar
    add_chamfer_box(
        "Ped_LatchBar",
        size=(0.82, 0.056, 0.052),
        loc=(0.0, -0.962, 0.405),
        bevel=0.012,
        mat=mats["stainless"],
        col=col,
    )
    # Tactile knurled grip ribs on center of latch bar
    for gi in range(-2, 3):
        add_chamfer_box(
            f"Ped_LatchGrip_{gi}",
            size=(0.026, 0.064, 0.060),
            loc=(gi * 0.052, -0.965, 0.405),
            bevel=0.004,
            mat=mats["anodized_dark"],
            col=col,
        )
    # Restrained Endfield yellow safety release tab on left side of latch
    add_chamfer_box(
        "Ped_SafetyTab",
        size=(0.075, 0.052, 0.036),
        loc=(-0.555, -0.908, 0.410),
        bevel=0.005,
        mat=mats["endfield_yellow"],
        col=col,
    )
    # Lower front machined titanium kick-plate + micro ventilation slits
    armor_objs.append(
        add_chamfer_box(
            "Ped_FrontKickPlate",
            size=(1.12, 0.058, 0.092),
            loc=(0.0, -0.982, 0.175),
            bevel=0.009,
            mat=mats["ceramic_titanium"],
            col=col,
        )
    )
    for si in range(-3, 4):
        add_chamfer_box(
            f"Ped_FrontSlot_{si}",
            size=(0.068, 0.025, 0.026),
            loc=(si * 0.125, -1.006, 0.175),
            bevel=0.003,
            mat=mats["obsidian_chassis"],
            col=col,
        )
    # Front micro Torx screws (facing -Y)
    rot_front = (math.radians(90.0), 0.0, 0.0)
    for idx, (tx, ty, tz) in enumerate(
        (
            (-0.66, -0.892, 0.445),
            (0.66, -0.892, 0.445),
            (-0.66, -0.892, 0.355),
            (0.66, -0.892, 0.355),
            (-0.66, -0.985, 0.175),
            (0.66, -0.985, 0.175),
        )
    ):
        add_torx_screw(
            f"Ped_FrontTorx_{idx}",
            radius=0.028,
            loc=(tx, ty, tz),
            rot=rot_front,
            mat=mats["stainless"],
            dark_mat=mats["obsidian_chassis"],
            col=col,
        )

    # 6. Right (+X) PCIe/NVMe backplane bus bay with electroplated gold pins + side rail handle
    add_chamfer_box(
        "Ped_SideBusHousing",
        size=(0.065, 0.88, 0.118),
        loc=(0.882, 0.0, 0.405),
        bevel=0.008,
        mat=mats["obsidian_chassis"],
        col=col,
    )
    add_chamfer_box(
        "Ped_SideBusRim",
        size=(0.040, 0.94, 0.145),
        loc=(0.872, 0.0, 0.405),
        bevel=0.006,
        mat=mats["brushed_alu"],
        col=col,
    )
    for pi in range(9):
        py = -0.32 + pi * 0.08
        add_chamfer_box(
            f"Ped_GoldPin_{pi}",
            size=(0.036, 0.034, 0.056),
            loc=(0.908, py, 0.405),
            bevel=0.003,
            mat=mats["gold"],
            col=col,
        )
    # Lower side rack rail bar
    add_chamfer_box(
        "Ped_SideRailBar",
        size=(0.062, 1.08, 0.064),
        loc=(0.985, 0.0, 0.175),
        bevel=0.010,
        mat=mats["brushed_alu"],
        col=col,
    )
    rot_right = (0.0, math.radians(90.0), 0.0)
    for idx, (tx, ty, tz) in enumerate(
        (
            (0.892, -0.58, 0.410),
            (0.892, 0.58, 0.410),
            (0.985, -0.62, 0.175),
            (0.985, 0.62, 0.175),
        )
    ):
        add_torx_screw(
            f"Ped_RightTorx_{idx}",
            radius=0.028,
            loc=(tx, ty, tz),
            rot=rot_right,
            mat=mats["stainless"],
            dark_mat=mats["obsidian_chassis"],
            col=col,
        )

    # 7. Top docking mating deck (z = 0.520) with brushed perimeter lip + corner dowel sockets
    add_octa_plate(
        "Ped_TopRim",
        sx=1.64,
        sy=1.64,
        sz=0.022,
        corner_cut=0.18,
        loc=(0.0, 0.0, PEDESTAL_DECK_Z + 0.002),
        bevel=0.005,
        mat=mats["brushed_alu"],
        col=col,
    )
    add_octa_plate(
        "Ped_TopBed",
        sx=1.48,
        sy=1.48,
        sz=0.026,
        corner_cut=0.15,
        loc=(0.0, 0.0, PEDESTAL_DECK_Z + 0.006),
        bevel=0.004,
        mat=mats["obsidian_chassis"],
        col=col,
    )
    for idx, (sx, sy) in enumerate(((-1, -1), (1, -1), (1, 1), (-1, 1))):
        add_cylinder(
            f"Ped_AlignPin_{idx}",
            radius=0.036,
            depth=0.036,
            loc=(sx * 0.60, sy * 0.60, PEDESTAL_DECK_Z + 0.022),
            vertices=20,
            bevel=0.005,
            mat=mats["stainless"],
            col=col,
        )

    return col, armor_objs


# ---------------------------------------------------------------------------
# Assembly 2: 1U Modular NVMe Storage Blade Slice (z = 0.00 .. BLADE_PITCH_Z)
# ---------------------------------------------------------------------------


def build_blade(
    mats: dict[str, bpy.types.Material],
) -> tuple[bpy.types.Collection, dict[str, list[bpy.types.Object]]]:
    """Build modular 1U blade and return swappable state-material object buckets."""
    col = new_collection("Blade")
    state_buckets: dict[str, list[bpy.types.Object]] = {
        "core": [],
        "crystal": [],
        "led": [],
        "accent": [],
        "armor": [],
    }

    # 1. Lower recessed interlock skirt (seats seamlessly into lower blade or pedestal)
    add_octa_plate(
        "Blade_InterlockSkirt",
        sx=1.52,
        sy=1.52,
        sz=0.050,
        corner_cut=0.16,
        loc=(0.0, 0.0, 0.004),
        bevel=0.006,
        mat=mats["obsidian_chassis"],
        col=col,
    )

    # 2. Bottom & top machined dark-anodized rail frames + bright brushed metal seam trims
    add_octa_plate(
        "Blade_BottomRail",
        sx=1.68,
        sy=1.68,
        sz=0.038,
        corner_cut=0.19,
        loc=(0.0, 0.0, 0.044),
        bevel=0.008,
        mat=mats["anodized_dark"],
        col=col,
    )
    add_octa_plate(
        "Blade_BottomSeamTrim",
        sx=1.705,
        sy=1.705,
        sz=0.015,
        corner_cut=0.195,
        loc=(0.0, 0.0, 0.070),
        bevel=0.004,
        segments=2,
        mat=mats["brushed_alu"],
        col=col,
    )
    add_octa_plate(
        "Blade_TopRail",
        sx=1.68,
        sy=1.68,
        sz=0.038,
        corner_cut=0.19,
        loc=(0.0, 0.0, BLADE_PITCH_Z - 0.022),
        bevel=0.008,
        mat=mats["anodized_dark"],
        col=col,
    )
    add_octa_plate(
        "Blade_TopSeamTrim",
        sx=1.700,
        sy=1.700,
        sz=0.013,
        corner_cut=0.195,
        loc=(0.0, 0.0, BLADE_PITCH_Z - 0.046),
        bevel=0.003,
        segments=2,
        mat=mats["brushed_alu"],
        col=col,
    )
    add_octa_plate(
        "Blade_TopDeck",
        sx=1.54,
        sy=1.54,
        sz=0.018,
        corner_cut=0.16,
        loc=(0.0, 0.0, BLADE_PITCH_Z - 0.004),
        bevel=0.004,
        mat=mats["obsidian_chassis"],
        col=col,
    )

    # 3. Four sculpted CNC satin ceramic-titanium outer corner structural pillars (flush to 45 deg chamfers!)
    pillar_h = BLADE_PITCH_Z - 0.088
    pillar_cz = 0.064 + pillar_h * 0.5
    for idx, (sx, sy) in enumerate(((-1, -1), (1, -1), (1, 1), (-1, 1))):
        # Outer diagonal chamfer cheek flush against the 45-degree corner bevel
        ang = math.atan2(sy, sx) - math.pi * 0.5
        state_buckets["armor"].append(
            add_chamfer_box(
                f"Blade_CornerPillar_{idx}",
                size=(0.27, 0.082, pillar_h),
                loc=(sx * 0.748, sy * 0.748, pillar_cz),
                rot=(0.0, 0.0, ang),
                bevel=0.011,
                mat=mats["ceramic_titanium"],
                col=col,
            )
        )
        # Side clamping flanges flanking the crystal window & louver bay
        add_chamfer_box(
            f"Blade_FrontFlange_{idx}",
            size=(0.145, 0.075, pillar_h * 0.96),
            loc=(sx * 0.625, sy * 0.812, pillar_cz),
            bevel=0.009,
            mat=mats["anodized_dark"],
            col=col,
        )
        add_chamfer_box(
            f"Blade_SideFlange_{idx}",
            size=(0.075, 0.145, pillar_h * 0.96),
            loc=(sx * 0.812, sy * 0.625, pillar_cz),
            bevel=0.009,
            mat=mats["anodized_dark"],
            col=col,
        )

    # 4. Recessed inner optical/capacity core block (swapped per idle/active/warn!)
    core_h = 0.270
    core_cz = 0.236
    core_block = add_octa_plate(
        "Blade_InnerCore",
        sx=1.42,
        sy=1.42,
        sz=core_h,
        corner_cut=0.14,
        loc=(0.0, 0.0, core_cz),
        bevel=0.008,
        mat=mats["core_idle"],
        col=col,
    )
    state_buckets["core"].append(core_block)

    # Centerline illuminated bus filament recessed inside the crystal window (glows in active/warn)
    core_filament = add_octa_plate(
        "Blade_CoreFilament",
        sx=1.46,
        sy=1.46,
        sz=0.044,
        corner_cut=0.145,
        loc=(0.0, 0.0, core_cz),
        bevel=0.005,
        mat=mats["led_idle"],
        col=col,
    )
    state_buckets["led"].append(core_filament)

    # Internal metallic structural data-carrier ribs behind the frosted crystal (for physical depth!)
    for rx in (-0.34, 0.0, 0.34):
        add_chamfer_box(
            f"Blade_InnerRib_{rx:+.2f}",
            size=(0.032, 0.050, core_h * 0.92),
            loc=(rx, -0.735, core_cz),
            bevel=0.004,
            mat=mats["brushed_alu"],
            col=col,
        )

    # 5. Front (-Y) Recessed Frosted Architectural Crystal Capacity Core Window + Mullions
    front_crystal = add_chamfer_box(
        "Blade_FrontCrystal",
        size=(1.04, 0.068, 0.242),
        loc=(0.0, -0.785, core_cz),
        bevel=0.010,
        mat=mats["crystal_idle"],
        col=col,
    )
    state_buckets["crystal"].append(front_crystal)

    # Precision machined front window framing mullions + lower stainless retention rail
    for mx in (-0.21, 0.21):
        add_chamfer_box(
            f"Blade_FrontMullion_{mx:+.2f}",
            size=(0.036, 0.042, 0.265),
            loc=(mx, -0.822, core_cz),
            bevel=0.005,
            mat=mats["anodized_dark"],
            col=col,
        )
    add_chamfer_box(
        "Blade_FrontTensionBar",
        size=(1.10, 0.036, 0.030),
        loc=(0.0, -0.836, 0.132),
        bevel=0.006,
        mat=mats["stainless"],
        col=col,
    )
    # Front-left vertical state telemetry accent strip + status LED pip
    accent_bar = add_chamfer_box(
        "Blade_FrontAccentStrip",
        size=(0.036, 0.042, 0.165),
        loc=(-0.625, -0.848, 0.242),
        bevel=0.005,
        mat=mats["core_idle"],
        col=col,
    )
    state_buckets["accent"].append(accent_bar)
    led_pip = add_chamfer_box(
        "Blade_FrontLedPip",
        size=(0.052, 0.032, 0.024),
        loc=(-0.625, -0.854, 0.352),
        bevel=0.004,
        mat=mats["led_idle"],
        col=col,
    )
    state_buckets["led"].append(led_pip)

    # Front micro Torx screws on right flange
    rot_front = (math.radians(90.0), 0.0, 0.0)
    for idx, tz in enumerate((0.145, 0.335)):
        add_torx_screw(
            f"Blade_FrontTorx_{idx}",
            radius=0.024,
            loc=(0.625, -0.848, tz),
            rot=rot_front,
            mat=mats["stainless"],
            dark_mat=mats["obsidian_chassis"],
            col=col,
        )

    # 6. Right (+X) Precision Angled CNC Cooling Louver Fin Array (backlit by inner core!)
    # Recessed frosted side sight-glass directly behind the brushed cooling fins
    side_crystal = add_chamfer_box(
        "Blade_SideCrystal",
        size=(0.055, 0.96, 0.236),
        loc=(0.768, 0.0, core_cz),
        bevel=0.008,
        mat=mats["crystal_idle"],
        col=col,
    )
    state_buckets["crystal"].append(side_crystal)

    # 7 precision angled brushed aluminum horizontal cooling louver fins on +X
    add_angled_louvers(
        "Blade_SideLouvers_PosX",
        count=7,
        z_min=0.118,
        z_max=0.354,
        span_y=0.98,
        fin_depth_x=0.078,
        fin_thick=0.015,
        loc_x=0.818,
        tilt_deg=-26.0,
        mat=mats["brushed_alu"],
        col=col,
    )
    # Matching louvers on -X for true physical bounce symmetry
    add_angled_louvers(
        "Blade_SideLouvers_NegX",
        count=7,
        z_min=0.118,
        z_max=0.354,
        span_y=0.98,
        fin_depth_x=0.078,
        fin_thick=0.015,
        loc_x=-0.818,
        tilt_deg=26.0,
        mat=mats["brushed_alu"],
        col=col,
    )
    # Vertical center spine across the +X louver bay
    add_chamfer_box(
        "Blade_SideSpine",
        size=(0.042, 0.052, 0.275),
        loc=(0.842, 0.0, core_cz),
        bevel=0.006,
        mat=mats["anodized_dark"],
        col=col,
    )
    # Side micro Torx screws on +X flanges
    rot_right = (0.0, math.radians(90.0), 0.0)
    for idx, (ty, tz) in enumerate(((-0.625, 0.145), (-0.625, 0.335), (0.625, 0.145), (0.625, 0.335))):
        add_torx_screw(
            f"Blade_RightTorx_{idx}",
            radius=0.023,
            loc=(0.848, ty, tz),
            rot=rot_right,
            mat=mats["stainless"],
            dark_mat=mats["obsidian_chassis"],
            col=col,
        )

    return col, state_buckets


# ---------------------------------------------------------------------------
# Assembly 3: Precision Machined Top Bezel Cap (z = 0.00 .. CAP_TOP_Z)
# ---------------------------------------------------------------------------


def build_cap(
    mats: dict[str, bpy.types.Material],
) -> tuple[bpy.types.Collection, dict[str, list[bpy.types.Object]]]:
    """Build top machined bezel cap + recessed optical telemetry diffuser plate."""
    col = new_collection("Cap")
    state_buckets: dict[str, list[bpy.types.Object]] = {
        "core": [],
        "crystal": [],
        "led": [],
        "accent": [],
        "armor": [],
    }

    # 1. Bottom interlock skirt seating into topmost blade
    add_octa_plate(
        "Cap_InterlockSkirt",
        sx=1.52,
        sy=1.52,
        sz=0.044,
        corner_cut=0.16,
        loc=(0.0, 0.0, 0.002),
        bevel=0.005,
        mat=mats["obsidian_chassis"],
        col=col,
    )

    # 2. Lower dark anodized bezel skirt + brushed specular trim collar
    add_octa_plate(
        "Cap_LowerCollar",
        sx=1.70,
        sy=1.70,
        sz=0.046,
        corner_cut=0.19,
        loc=(0.0, 0.0, 0.045),
        bevel=0.009,
        mat=mats["anodized_dark"],
        col=col,
    )
    add_octa_plate(
        "Cap_TrimLine",
        sx=1.715,
        sy=1.715,
        sz=0.015,
        corner_cut=0.195,
        loc=(0.0, 0.0, 0.076),
        bevel=0.004,
        mat=mats["brushed_alu"],
        col=col,
    )

    # 3. True hollow beveled octagonal ceramic-titanium outer bezel crown
    state_buckets["armor"].append(
        add_octa_frame_ring(
            "Cap_OuterBezelCrown",
            outer_sx=1.68,
            outer_sy=1.68,
            inner_sx=1.10,
            inner_sy=1.10,
            sz=0.118,
            outer_cut=0.20,
            inner_cut=0.12,
            loc=(0.0, 0.0, 0.142),
            bevel=0.016,
            segments=3,
            mat=mats["ceramic_titanium"],
            col=col,
        )
    )
    # Recessed inner dark anodized optical well wall
    add_octa_frame_ring(
        "Cap_InnerWellRim",
        outer_sx=1.14,
        outer_sy=1.14,
        inner_sx=1.00,
        inner_sy=1.00,
        sz=0.075,
        outer_cut=0.125,
        inner_cut=0.105,
        loc=(0.0, 0.0, 0.155),
        bevel=0.006,
        segments=2,
        mat=mats["anodized_dark"],
        col=col,
    )

    # 4. Central recessed optical telemetry diffuser plate + internal emitter
    add_octa_plate(
        "Cap_WellFloor",
        sx=1.06,
        sy=1.06,
        sz=0.042,
        corner_cut=0.11,
        loc=(0.0, 0.0, 0.095),
        bevel=0.004,
        mat=mats["obsidian_chassis"],
        col=col,
    )
    # Internal state reflector / emitter slab beneath optical frosted glass
    emitter_plate = add_octa_plate(
        "Cap_TelemetryCore",
        sx=0.94,
        sy=0.94,
        sz=0.026,
        corner_cut=0.095,
        loc=(0.0, 0.0, 0.130),
        bevel=0.005,
        mat=mats["core_idle"],
        col=col,
    )
    state_buckets["core"].append(emitter_plate)

    # Recessed perimeter light-pipe ring inside the optical cavity
    light_ring = add_octa_frame_ring(
        "Cap_OpticalLightRing",
        outer_sx=0.96,
        outer_sy=0.96,
        inner_sx=0.84,
        inner_sy=0.84,
        sz=0.018,
        outer_cut=0.098,
        inner_cut=0.085,
        loc=(0.0, 0.0, 0.146),
        bevel=0.003,
        segments=2,
        mat=mats["led_idle"],
        col=col,
    )
    state_buckets["led"].append(light_ring)

    # Top frosted optical diffuser glass plate
    diffuser = add_octa_plate(
        "Cap_OpticalDiffuser",
        sx=0.98,
        sy=0.98,
        sz=0.024,
        corner_cut=0.10,
        loc=(0.0, 0.0, 0.168),
        bevel=0.006,
        mat=mats["crystal_idle"],
        col=col,
    )
    state_buckets["crystal"].append(diffuser)

    # Precision machined crosshair reticle ribs over the recessed diffuser
    add_chamfer_box(
        "Cap_ReticleX",
        size=(0.94, 0.026, 0.016),
        loc=(0.0, 0.0, 0.184),
        bevel=0.003,
        mat=mats["anodized_dark"],
        col=col,
    )
    add_chamfer_box(
        "Cap_ReticleY",
        size=(0.026, 0.94, 0.016),
        loc=(0.0, 0.0, 0.184),
        bevel=0.003,
        mat=mats["anodized_dark"],
        col=col,
    )
    add_cylinder(
        "Cap_ReticleHub",
        radius=0.115,
        depth=0.022,
        loc=(0.0, 0.0, 0.186),
        vertices=32,
        bevel=0.005,
        mat=mats["brushed_alu"],
        col=col,
    )
    center_dot = add_cylinder(
        "Cap_ReticleCoreDot",
        radius=0.052,
        depth=0.025,
        loc=(0.0, 0.0, 0.188),
        vertices=24,
        bevel=0.004,
        mat=mats["led_idle"],
        col=col,
    )
    state_buckets["led"].append(center_dot)

    # 5. Four corner alignment dowel pins + machined retaining collars + micro Torx screws
    for idx, (sx, sy) in enumerate(((-1, -1), (1, -1), (1, 1), (-1, 1))):
        px_c, py_c = sx * 0.655, sy * 0.655
        add_ring_tube(
            f"Cap_PinCollar_{idx}",
            outer_r=0.072,
            inner_r=0.044,
            depth=0.024,
            loc=(px_c, py_c, 0.204),
            segments=32,
            bevel=0.004,
            mat=mats["anodized_dark"],
            col=col,
        )
        add_cylinder(
            f"Cap_AlignPin_{idx}",
            radius=0.040,
            depth=0.054,
            loc=(px_c, py_c, 0.212),
            vertices=24,
            bevel=0.008,
            mat=mats["stainless"],
            col=col,
        )
        add_torx_screw(
            f"Cap_CornerTorx_{idx}",
            radius=0.024,
            loc=(sx * 0.51, sy * 0.72, 0.202),
            mat=mats["stainless"],
            dark_mat=mats["obsidian_chassis"],
            col=col,
        )

    # 6. Front (-Y) machined bevel badge bar + state indicator strip
    add_chamfer_box(
        "Cap_FrontBadgeBar",
        size=(0.64, 0.040, 0.046),
        loc=(0.0, -0.848, 0.132),
        bevel=0.007,
        mat=mats["anodized_dark"],
        col=col,
    )
    cap_front_accent = add_chamfer_box(
        "Cap_FrontStateStrip",
        size=(0.46, 0.026, 0.022),
        loc=(0.0, -0.865, 0.132),
        bevel=0.004,
        mat=mats["led_idle"],
        col=col,
    )
    state_buckets["led"].append(cap_front_accent)

    return col, state_buckets


def apply_visual_state(
    state: str,
    buckets: dict[str, list[bpy.types.Object]],
    mats: dict[str, bpy.types.Material],
) -> None:
    """Switch blade or cap optical core, frosted crystal, LED filaments, and accents."""
    if state == "idle":
        m_core = mats["core_idle"]
        m_crys = mats["crystal_idle"]
        m_led = mats["led_idle"]
        m_acc = mats["brushed_alu"]
    elif state == "active":
        m_core = mats["core_active"]
        m_crys = mats["crystal_active"]
        m_led = mats["yellow_led_rich"]
        m_acc = mats["endfield_yellow"]
    elif state == "warn":
        m_core = mats["core_warn"]
        m_crys = mats["crystal_warn"]
        m_led = mats["crimson_emissive"]
        m_acc = mats["core_warn"]
    else:
        raise ValueError(f"Unknown storage state: {state}")

    for obj in buckets["core"]:
        assign_mat(obj, m_core)
    for obj in buckets["crystal"]:
        assign_mat(obj, m_crys)
    for obj in buckets["led"]:
        assign_mat(obj, m_led)
    for obj in buckets["accent"]:
        assign_mat(obj, m_acc)


def apply_polarity_armor(
    mode: str,
    armor_objs: list[bpy.types.Object],
    mats: dict[str, bpy.types.Material],
) -> None:
    """Use crisp ceramic-titanium in Light Alabaster studio and stealth obsidian-titanium in Dark."""
    mat = mats["ceramic_titanium"] if mode == "light" else mats["obsidian_titanium"]
    for obj in armor_objs:
        assign_mat(obj, mat)


# ---------------------------------------------------------------------------
# Camera Setup & Projection Math
# ---------------------------------------------------------------------------


def setup_telephoto_ortho_camera(scene: bpy.types.Scene) -> bpy.types.Object:
    yaw = math.radians(CAM_YAW_DEG)
    pitch = math.radians(CAM_PITCH_DEG)
    horiz = CAM_DIST * math.cos(pitch)
    loc = (
        horiz * math.sin(yaw),
        -horiz * math.cos(yaw),
        CAM_TARGET_Z + CAM_DIST * math.sin(pitch),
    )
    target = (0.0, 0.0, CAM_TARGET_Z)
    cam_obj = setup_camera(scene, loc=loc, target=target, ortho_scale=ORTHO_SCALE)
    cam_obj.data.sensor_fit = "HORIZONTAL"
    return cam_obj


def compute_sprite_anchor_meta(
    render_meta: dict[str, object],
    origin_uv: list[float],
) -> dict[str, object]:
    """Attach exact pixel origin of local (0, 0, 0) inside the alpha-cropped sprite."""
    rect = render_meta["rect"]
    full_w = int(render_meta["full_w"])
    full_h = int(render_meta["full_h"])
    crop_x0 = float(rect[0]) * full_w
    crop_y0 = float(rect[1]) * full_h
    orig_full_x = origin_uv[0] * full_w
    orig_full_y = origin_uv[1] * full_h
    return {
        "w": int(render_meta["w"]),
        "h": int(render_meta["h"]),
        "rect": rect,
        "origin_px": [
            round(orig_full_x - crop_x0, 3),
            round(orig_full_y - crop_y0, 3),
        ],
        "bytes": int(render_meta["bytes"]),
    }


# ---------------------------------------------------------------------------
# Pillow Multi-Tower Composite Preview Generator (Integration Test!)
# ---------------------------------------------------------------------------


def generate_tower_previews(meta_path: Path) -> None:
    """Composite 4 stacked towers side-by-side (C: active 5T, D: idle 4T, E: warn 4T, G: idle 3T)."""
    script = r"""
import json, sys
from pathlib import Path
from PIL import Image, ImageDraw, ImageFont

meta_path = Path(sys.argv[1])
models_dir = Path(sys.argv[2])
preview_dir = Path(sys.argv[3])

meta = json.loads(meta_path.read_text(encoding="utf-8"))
ped_dy = float(meta["stack"]["pedestal_deck_dy_px"])
blade_dy = float(meta["stack"]["blade_pitch_dy_px"])
cap_top_dy = float(meta["stack"]["cap_top_dy_px"])

towers = [
    {"letter": "C:", "label": "SYSTEM NVMe · 78%", "state": "active", "tiers": 5},
    {"letter": "D:", "label": "GAMES ARRAY · 61%", "state": "idle",   "tiers": 4},
    {"letter": "E:", "label": "MEDIA VAULT · 94%", "state": "warn",   "tiers": 4},
    {"letter": "G:", "label": "SCRATCH SSD · 42%", "state": "idle",   "tiers": 3},
]

scale = 1.0
canvas_w, canvas_h = 1520, 780

for mode, bg_rgb, grid_rgba, text_rgb, sub_rgb in (
    ("light", (230, 230, 226, 255), (24, 26, 30, 22), (24, 26, 30, 240), (92, 96, 102, 220)),
    ("dark",  (24, 23, 26, 255),    (240, 242, 245, 22), (236, 238, 242, 245), (156, 160, 168, 220)),
):
    canvas = Image.new("RGBA", (canvas_w, canvas_h), bg_rgb)
    draw = ImageDraw.Draw(canvas, "RGBA")

    # Subtle architectural survey grid lines on floor
    base_y = 605.0
    for gy in range(470, 740, 28):
        draw.line([(40, gy), (canvas_w - 40, gy)], fill=grid_rgba, width=1)
    for gx in range(80, canvas_w - 40, 72):
        draw.line([(gx, 470), (gx, 740)], fill=grid_rgba, width=1)

    # Load sprites for this polarity
    ped_img = Image.open(models_dir / f"storage_pedestal_{mode}.webp").convert("RGBA")
    ped_info = meta["assets"][f"pedestal_{mode}"]

    def blit(img, info, ax, ay):
        sw = max(1, int(round(info["w"] * scale)))
        sh = max(1, int(round(info["h"] * scale)))
        resized = img if abs(scale - 1.0) < 1e-4 else img.resize((sw, sh), Image.Resampling.LANCZOS)
        ox = info["origin_px"][0] * scale
        oy = info["origin_px"][1] * scale
        px0 = int(round(ax - ox))
        py0 = int(round(ay - oy))
        canvas.alpha_composite(resized, (px0, py0))

    # Slight back-to-front architectural stagger mirroring storage_topo.rs
    xs = [255.0, 595.0, 935.0, 1275.0]
    ys = [base_y + 22.0, base_y - 16.0, base_y + 22.0, base_y - 16.0]
    order = sorted(range(len(towers)), key=lambda i: ys[i])

    for i in order:
        t = towers[i]
        ax, ay = xs[i], ys[i]
        st = t["state"]
        tiers = t["tiers"]

        blade_img = Image.open(models_dir / f"storage_blade_{st}_{mode}.webp").convert("RGBA")
        blade_info = meta["assets"][f"blade_{st}_{mode}"]
        cap_img = Image.open(models_dir / f"storage_cap_{st}_{mode}.webp").convert("RGBA")
        cap_info = meta["assets"][f"cap_{st}_{mode}"]

        # Paint bottom-to-top: Pedestal -> Blade 0..tiers-1 -> Cap
        blit(ped_img, ped_info, ax, ay)
        for k in range(tiers):
            by = ay - (ped_dy + k * blade_dy) * scale
            blit(blade_img, blade_info, ax, by)
        cap_y = ay - (ped_dy + tiers * blade_dy) * scale
        blit(cap_img, cap_info, ax, cap_y)

        # Top callout crosshair & leader tag
        top_y = cap_y - cap_top_dy * scale
        accent = (245, 216, 0, 255) if st == "active" else ((220, 48, 56, 255) if st == "warn" else text_rgb)
        draw.line([(ax, top_y - 6), (ax, top_y - 44)], fill=accent, width=2)
        draw.ellipse([(ax - 4, top_y - 10), (ax + 4, top_y - 2)], fill=accent)
        draw.text((ax - 70, top_y - 66), f"{t['letter']}  {t['label']}", fill=accent if st != "idle" else text_rgb)
        draw.text((ax - 70, ay + 64), f"{t['letter']}  [{st.upper()} / {tiers}-TIER]", fill=sub_rgb)

    title = f"COREPILOT STORAGE MONOLITH KIT // {mode.upper()} STUDIO (CYCLES OPTIX, 0.00 DEG ORTHO)"
    draw.text((40, 26), title, fill=text_rgb)
    out_path = preview_dir / f"storage_preview_{mode}.png"
    canvas.save(out_path, "PNG", optimize=True)
    print(f"Saved preview: {out_path}")
"""
    subprocess.run(
        ["python", "-c", script, str(meta_path), str(MODELS_OUT_DIR), str(PREVIEW_OUT_DIR)],
        check=True,
    )


# ---------------------------------------------------------------------------
# Main Render Pipeline
# ---------------------------------------------------------------------------


def main() -> None:
    ensure_dirs()
    scene = reset_scene()
    configure_cycles_optix(scene, res_x=RES_X, res_y=RES_Y, samples=SAMPLES, exposure=0.0)
    cam_obj = setup_telephoto_ortho_camera(scene)

    mats = build_storage_materials(build_material_library())

    # Shadow-catcher floor (ONLY enabled for Pedestal so blades/caps never cast floor smears)
    floor_col = new_collection("ShadowFloor")
    add_shadow_catcher_floor(z=0.0, size=24.0, col=floor_col)

    ped_col, ped_armor = build_pedestal(mats)
    blade_col, blade_buckets = build_blade(mats)
    cap_col, cap_buckets = build_cap(mats)
    all_armor = ped_armor + blade_buckets["armor"] + cap_buckets["armor"]

    # Force depsgraph / camera matrix_world evaluation before projecting world points!
    bpy.context.view_layer.update()

    # Verify razor-vertical projection (<0.5 deg; exact 0.000 deg under ORTHO camera)
    p0 = project_world_point(scene, cam_obj, (0.85, -0.85, 0.0))
    p1 = project_world_point(scene, cam_obj, (0.85, -0.85, 1.0))
    du = (p1[0] - p0[0]) * RES_X
    dv = (p0[1] - p1[1]) * RES_Y
    tilt_deg = math.degrees(math.atan2(abs(du), max(abs(dv), 1e-6)))
    print(f"[storage] Verified vertical edge tilt = {tilt_deg:.4f} deg (du={du:.4f}px, dv={dv:.2f}px)")

    # Exact projected origin & stacking deltas in full-frame (512x640) pixels
    uv_zero = project_world_point(scene, cam_obj, (0.0, 0.0, 0.0))
    uv_ped_deck = project_world_point(scene, cam_obj, (0.0, 0.0, PEDESTAL_DECK_Z))
    uv_blade_top = project_world_point(scene, cam_obj, (0.0, 0.0, BLADE_PITCH_Z))
    uv_cap_top = project_world_point(scene, cam_obj, (0.0, 0.0, CAP_TOP_Z))

    pedestal_deck_dy_px = round((uv_zero[1] - uv_ped_deck[1]) * RES_Y, 3)
    blade_pitch_dy_px = round((uv_zero[1] - uv_blade_top[1]) * RES_Y, 3)
    cap_top_dy_px = round((uv_zero[1] - uv_cap_top[1]) * RES_Y, 3)
    assert blade_pitch_dy_px > 20.0, f"Camera matrix_world did not evaluate! blade_pitch_dy={blade_pitch_dy_px}"
    print(
        f"[storage] Stack metrics: ped_deck_dy={pedestal_deck_dy_px}px, "
        f"blade_pitch_dy={blade_pitch_dy_px}px, cap_top_dy={cap_top_dy_px}px"
    )

    assets_meta: dict[str, dict[str, object]] = {}

    for mode in ("light", "dark"):
        setup_studio_lighting(scene, mode=mode, scale=0.65, center=(0.0, 0.0, CAM_TARGET_Z))
        apply_polarity_armor(mode, all_armor, mats)

        # 1. Render Pedestal (+ soft floor contact shadow)
        set_collection_visibility(floor_col, True)
        set_collection_visibility(ped_col, True)
        set_collection_visibility(blade_col, False)
        set_collection_visibility(cap_col, False)
        r_ped = render_to_webp(
            scene,
            MODELS_OUT_DIR / f"storage_pedestal_{mode}.webp",
            crop_alpha=True,
            pad_px=4,
            quality=94,
        )
        assets_meta[f"pedestal_{mode}"] = compute_sprite_anchor_meta(r_ped, uv_zero)
        print(f"[storage] Rendered pedestal_{mode}: {assets_meta[f'pedestal_{mode}']}")

        # 2. Render 1U Blades (idle, active, warn) — shadow floor hidden for clean alpha stacking!
        set_collection_visibility(floor_col, False)
        set_collection_visibility(ped_col, False)
        set_collection_visibility(blade_col, True)
        set_collection_visibility(cap_col, False)
        for state in ("idle", "active", "warn"):
            apply_visual_state(state, blade_buckets, mats)
            r_blade = render_to_webp(
                scene,
                MODELS_OUT_DIR / f"storage_blade_{state}_{mode}.webp",
                crop_alpha=True,
                pad_px=4,
                quality=94,
            )
            key = f"blade_{state}_{mode}"
            assets_meta[key] = compute_sprite_anchor_meta(r_blade, uv_zero)
            print(f"[storage] Rendered {key}: {assets_meta[key]}")

        # 3. Render Top Bezel Caps (idle, active, warn) — shadow floor hidden!
        set_collection_visibility(floor_col, False)
        set_collection_visibility(ped_col, False)
        set_collection_visibility(blade_col, False)
        set_collection_visibility(cap_col, True)
        for state in ("idle", "active", "warn"):
            apply_visual_state(state, cap_buckets, mats)
            r_cap = render_to_webp(
                scene,
                MODELS_OUT_DIR / f"storage_cap_{state}_{mode}.webp",
                crop_alpha=True,
                pad_px=4,
                quality=94,
            )
            key = f"cap_{state}_{mode}"
            assets_meta[key] = compute_sprite_anchor_meta(r_cap, uv_zero)
            print(f"[storage] Rendered {key}: {assets_meta[key]}")

    # Write storage_meta.json manifest
    manifest = {
        "canvas_w": RES_X,
        "canvas_h": RES_Y,
        "camera": {
            "type": "ORTHO",
            "ortho_scale": ORTHO_SCALE,
            "yaw_deg": CAM_YAW_DEG,
            "pitch_deg": CAM_PITCH_DEG,
            "vertical_tilt_deg": round(tilt_deg, 5),
        },
        "stack": {
            "pedestal_deck_z": PEDESTAL_DECK_Z,
            "blade_pitch_z": BLADE_PITCH_Z,
            "cap_top_z": CAP_TOP_Z,
            "pedestal_deck_dy_px": pedestal_deck_dy_px,
            "blade_pitch_dy_px": blade_pitch_dy_px,
            "cap_top_dy_px": cap_top_dy_px,
            "origin_uv": uv_zero,
        },
        "assets": assets_meta,
    }
    meta_path = write_manifest("storage_meta", manifest)
    print(f"[storage] Wrote manifest: {meta_path}")

    # Arrange assembled showcase tower in scene before saving .blend for inspection
    setup_studio_lighting(scene, mode="light", scale=0.65, center=(0.0, 0.0, 0.65))
    apply_polarity_armor("light", all_armor, mats)
    set_collection_visibility(floor_col, True)
    set_collection_visibility(ped_col, True)
    set_collection_visibility(blade_col, True)
    set_collection_visibility(cap_col, True)
    apply_visual_state("active", blade_buckets, mats)
    apply_visual_state("active", cap_buckets, mats)
    for obj in blade_col.objects:
        obj.location.z += PEDESTAL_DECK_Z
    for obj in cap_col.objects:
        obj.location.z += PEDESTAL_DECK_Z + BLADE_PITCH_Z
    blend_path = save_blend("storage_monolith")
    print(f"[storage] Saved blend: {blend_path}")

    # Generate 4-tower composite previews in Light & Dark studio polarity
    generate_tower_previews(meta_path)


if __name__ == "__main__":
    main()
