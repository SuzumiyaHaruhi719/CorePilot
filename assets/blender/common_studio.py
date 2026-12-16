"""Shared Blender 5.3.0 Cycles OptiX Industrial CAD Studio Rig & Geometry Primitives.

Produces museum-grade Arknights: Endfield industrial hardware renders (machined titanium,
bead-blasted dark anodized aluminum, sintered copper heatpipes, electroplated gold contacts,
iridescent monocrystalline silicon, smoked bevel glass, and restrained Protocol Yellow #F5D800
accents) with soft raytraced floor contact shadows on transparent RGBA WebP/PNG outputs, plus
sub-pixel camera-projected (u, v) anchors & tight alpha bounding boxes for GPUI integration.
"""

from __future__ import annotations

import json
import math
import os
import subprocess
import sys
from pathlib import Path
from typing import Iterable, Sequence

import bmesh
import bpy
from bpy_extras.object_utils import world_to_camera_view
from mathutils import Euler, Matrix, Vector

REPO_ROOT = Path(__file__).resolve().parents[2]
# COREPILOT_MODELS_OUT renders into another folder (a trial run, or while the crate's sprites must
# not change under a running build); unset, the sprites go straight into the crate.
MODELS_OUT_DIR = Path(os.environ.get("COREPILOT_MODELS_OUT") or REPO_ROOT / "crates" / "corepilot-ui" / "assets" / "models")
BLENDS_OUT_DIR = REPO_ROOT / "assets" / "blender" / "blends"
PREVIEW_OUT_DIR = REPO_ROOT / ".tmp" / "blender" / "previews"


def ensure_dirs() -> None:
    MODELS_OUT_DIR.mkdir(parents=True, exist_ok=True)
    BLENDS_OUT_DIR.mkdir(parents=True, exist_ok=True)
    PREVIEW_OUT_DIR.mkdir(parents=True, exist_ok=True)


def reset_scene() -> bpy.types.Scene:
    bpy.ops.wm.read_factory_settings(use_empty=True)
    scene = bpy.context.scene
    scene.unit_settings.system = "METRIC"
    scene.unit_settings.scale_length = 1.0
    return scene


def configure_cycles_optix(
    scene: bpy.types.Scene,
    res_x: int,
    res_y: int,
    samples: int = 96,
    exposure: float = 0.0,
) -> None:
    scene.render.engine = "CYCLES"
    prefs = bpy.context.preferences.addons["cycles"].preferences
    prefs.compute_device_type = "OPTIX"
    prefs.get_devices()
    has_optix = False
    for dev in prefs.devices:
        use = dev.type == "OPTIX"
        dev.use = use
        if use:
            has_optix = True
    if not has_optix:
        prefs.compute_device_type = "CUDA"
        prefs.get_devices()
        for dev in prefs.devices:
            dev.use = dev.type == "CUDA"

    scene.cycles.device = "GPU"
    scene.cycles.samples = samples
    scene.cycles.use_adaptive_sampling = True
    scene.cycles.adaptive_threshold = 0.012
    scene.cycles.use_denoising = True
    scene.cycles.denoiser = "OPTIX" if has_optix else "OPENIMAGEDENOISE"
    scene.cycles.max_bounces = 8
    scene.cycles.diffuse_bounces = 4
    scene.cycles.glossy_bounces = 5
    scene.cycles.transmission_bounces = 6
    scene.cycles.transparent_max_bounces = 8
    scene.cycles.sample_clamp_direct = 10.0
    scene.cycles.sample_clamp_indirect = 5.0

    scene.render.resolution_x = res_x
    scene.render.resolution_y = res_y
    scene.render.resolution_percentage = 100
    scene.render.film_transparent = True
    scene.render.filter_size = 1.15
    scene.render.image_settings.file_format = "PNG"
    scene.render.image_settings.color_mode = "RGBA"
    scene.render.image_settings.color_depth = "8"
    scene.render.image_settings.compression = 15

    # Clean AgX color management so metals & Endfield yellow never clip harshly
    try:
        scene.view_settings.view_transform = "AgX"
        try:
            scene.view_settings.look = "AgX - Medium High Contrast"
        except Exception:
            scene.view_settings.look = "None"
    except Exception:
        scene.view_settings.view_transform = "Standard"
    scene.view_settings.exposure = exposure
    scene.view_settings.gamma = 1.0


def new_collection(name: str, parent: bpy.types.Collection | None = None) -> bpy.types.Collection:
    col = bpy.data.collections.new(name)
    if parent is None:
        bpy.context.scene.collection.children.link(col)
    else:
        parent.children.link(col)
    return col


def link_obj(obj: bpy.types.Object, col: bpy.types.Collection | None = None) -> bpy.types.Object:
    target = col if col is not None else bpy.context.scene.collection
    if obj.name not in target.objects:
        target.objects.link(obj)
    return obj


# ---------------------------------------------------------------------------
# Endfield Industrial PBR Material Library
# ---------------------------------------------------------------------------


def _make_bsdf_mat(
    name: str,
    base_color: tuple[float, float, float, float],
    metallic: float = 0.0,
    roughness: float = 0.35,
    anisotropic: float = 0.0,
    coat_weight: float = 0.0,
    coat_roughness: float = 0.08,
    transmission: float = 0.0,
    ior: float = 1.45,
    emission_color: tuple[float, float, float, float] | None = None,
    emission_strength: float = 0.0,
    thin_film_nm: float = 0.0,
    micro_bump_scale: float = 0.0,
    micro_bump_strength: float = 0.0,
    brushed_axis: str | None = None,
) -> bpy.types.Material:
    if name in bpy.data.materials:
        return bpy.data.materials[name]
    mat = bpy.data.materials.new(name=name)
    if mat.node_tree is None:
        mat.use_nodes = True
    nt = mat.node_tree
    bsdf = nt.nodes.get("Principled BSDF")
    assert bsdf is not None

    bsdf.inputs["Base Color"].default_value = base_color
    bsdf.inputs["Metallic"].default_value = metallic
    bsdf.inputs["Roughness"].default_value = roughness
    if "Anisotropic" in bsdf.inputs:
        bsdf.inputs["Anisotropic"].default_value = anisotropic
    if "Coat Weight" in bsdf.inputs:
        bsdf.inputs["Coat Weight"].default_value = coat_weight
        bsdf.inputs["Coat Roughness"].default_value = coat_roughness
    if "Transmission Weight" in bsdf.inputs and transmission > 0.0:
        bsdf.inputs["Transmission Weight"].default_value = transmission
    if "IOR" in bsdf.inputs:
        bsdf.inputs["IOR"].default_value = ior
    if emission_color is not None and emission_strength > 0.0:
        bsdf.inputs["Emission Color"].default_value = emission_color
        bsdf.inputs["Emission Strength"].default_value = emission_strength
    if thin_film_nm > 0.0 and "Thin Film Thickness" in bsdf.inputs:
        bsdf.inputs["Thin Film Thickness"].default_value = thin_film_nm
        bsdf.inputs["Thin Film IOR"].default_value = 1.65

    if micro_bump_scale > 0.0 and micro_bump_strength > 0.0:
        tex_coord = nt.nodes.new("ShaderNodeTexCoord")
        mapping = nt.nodes.new("ShaderNodeMapping")
        if brushed_axis == "X":
            mapping.inputs["Scale"].default_value = (1.0, 26.0, 26.0)
        elif brushed_axis == "Y":
            mapping.inputs["Scale"].default_value = (26.0, 1.0, 26.0)
        else:
            mapping.inputs["Scale"].default_value = (1.0, 1.0, 1.0)
        noise = nt.nodes.new("ShaderNodeTexNoise")
        noise.inputs["Scale"].default_value = micro_bump_scale
        noise.inputs["Detail"].default_value = 6.0
        noise.inputs["Roughness"].default_value = 0.55

        bump = nt.nodes.new("ShaderNodeBump")
        bump.inputs["Strength"].default_value = micro_bump_strength
        bump.inputs["Distance"].default_value = 0.002

        nt.links.new(tex_coord.outputs["Object"], mapping.inputs["Vector"])
        nt.links.new(mapping.outputs["Vector"], noise.inputs["Vector"])
        nt.links.new(noise.outputs["Fac"], bump.inputs["Height"])
        nt.links.new(bump.outputs["Normal"], bsdf.inputs["Normal"])

        # Subtle roughness variation for genuine physical micro-sheen
        ramp = nt.nodes.new("ShaderNodeMapRange")
        ramp.inputs["From Min"].default_value = 0.25
        ramp.inputs["From Max"].default_value = 0.75
        ramp.inputs["To Min"].default_value = max(0.04, roughness - 0.06)
        ramp.inputs["To Max"].default_value = min(0.95, roughness + 0.06)
        nt.links.new(noise.outputs["Fac"], ramp.inputs["Value"])
        nt.links.new(ramp.outputs["Result"], bsdf.inputs["Roughness"])

    return mat


def build_material_library() -> dict[str, bpy.types.Material]:
    return {
        # Satin bead-blasted gunmetal aluminum shroud / chassis
        "anodized_dark": _make_bsdf_mat(
            "EF_AnodizedDark",
            (0.065, 0.067, 0.072, 1.0),
            metallic=0.88,
            roughness=0.28,
            coat_weight=0.10,
            coat_roughness=0.18,
            micro_bump_scale=180.0,
            micro_bump_strength=0.04,
        ),
        # Deeper anodized obsidian structural frame
        "obsidian_chassis": _make_bsdf_mat(
            "EF_ObsidianChassis",
            (0.032, 0.033, 0.036, 1.0),
            metallic=0.72,
            roughness=0.34,
            micro_bump_scale=220.0,
            micro_bump_strength=0.05,
        ),
        # Warm ceramic-titanium matte architectural casing (signature Endfield light metal)
        "ceramic_titanium": _make_bsdf_mat(
            "EF_CeramicTitanium",
            (0.62, 0.615, 0.59, 1.0),
            metallic=0.28,
            roughness=0.30,
            coat_weight=0.22,
            coat_roughness=0.14,
            micro_bump_scale=240.0,
            micro_bump_strength=0.025,
        ),
        # Crisp bright ceramic alabaster accent plate
        "ceramic_white": _make_bsdf_mat(
            "EF_CeramicWhite",
            (0.78, 0.775, 0.75, 1.0),
            metallic=0.08,
            roughness=0.26,
            coat_weight=0.30,
            coat_roughness=0.12,
        ),
        # Brushed billet natural aluminum (finstack, IHS, VRM heatsink)
        "brushed_alu": _make_bsdf_mat(
            "EF_BrushedAlu",
            (0.58, 0.60, 0.63, 1.0),
            metallic=0.95,
            roughness=0.22,
            anisotropic=0.55,
            micro_bump_scale=90.0,
            micro_bump_strength=0.04,
            brushed_axis="X",
        ),
        # Satin nickel-plated copper IHS (AM5 heatspreader)
        "nickel_ihs": _make_bsdf_mat(
            "EF_NickelIHS",
            (0.64, 0.65, 0.64, 1.0),
            metallic=0.96,
            roughness=0.19,
            anisotropic=0.35,
            coat_weight=0.08,
            micro_bump_scale=120.0,
            micro_bump_strength=0.03,
            brushed_axis="X",
        ),
        # Brushed stainless steel I/O bracket & Torx hardware
        "stainless": _make_bsdf_mat(
            "EF_Stainless",
            (0.54, 0.56, 0.59, 1.0),
            metallic=0.97,
            roughness=0.18,
            anisotropic=0.4,
        ),
        # Sintered pure copper heatpipes
        "copper": _make_bsdf_mat(
            "EF_Copper",
            (0.76, 0.34, 0.17, 1.0),
            metallic=0.98,
            roughness=0.22,
            anisotropic=0.45,
            micro_bump_scale=110.0,
            micro_bump_strength=0.03,
            brushed_axis="X",
        ),
        # 24k electroplated PCB gold fingers & pins
        "gold": _make_bsdf_mat(
            "EF_Gold",
            (0.88, 0.62, 0.15, 1.0),
            metallic=0.99,
            roughness=0.16,
        ),
        # Matte charcoal fiberglass PCB
        "pcb_matte": _make_bsdf_mat(
            "EF_PcbMatte",
            (0.028, 0.034, 0.038, 1.0),
            metallic=0.08,
            roughness=0.52,
            coat_weight=0.18,
            coat_roughness=0.28,
            micro_bump_scale=320.0,
            micro_bump_strength=0.03,
        ),
        # AM5 deep slate-teal organic substrate
        "pcb_am5": _make_bsdf_mat(
            "EF_PcbAM5",
            (0.038, 0.072, 0.068, 1.0),
            metallic=0.12,
            roughness=0.38,
            coat_weight=0.35,
            coat_roughness=0.18,
            micro_bump_scale=280.0,
            micro_bump_strength=0.025,
        ),
        # Mirror iridescent dark monocrystalline silicon die
        "silicon_die": _make_bsdf_mat(
            "EF_SiliconDie",
            (0.045, 0.055, 0.075, 1.0),
            metallic=0.88,
            roughness=0.06,
            coat_weight=0.85,
            coat_roughness=0.04,
            thin_film_nm=420.0,
        ),
        # Warm 3D V-Cache stacked silicon die (CCD0 signature)
        "silicon_vcache": _make_bsdf_mat(
            "EF_SiliconVCache",
            (0.24, 0.19, 0.06, 1.0),
            metallic=0.90,
            roughness=0.08,
            coat_weight=0.80,
            coat_roughness=0.05,
            thin_film_nm=540.0,
            emission_color=(0.95, 0.76, 0.05, 1.0),
            emission_strength=0.18,
        ),
        # Molded matte ferrite VRM inductors / VRAM IC packages
        "ic_package": _make_bsdf_mat(
            "EF_IcPackage",
            (0.042, 0.044, 0.048, 1.0),
            metallic=0.14,
            roughness=0.58,
            micro_bump_scale=300.0,
            micro_bump_strength=0.04,
        ),
        # Matte composite fiber fan blades (high contrast dark polymer)
        "fan_blade": _make_bsdf_mat(
            "EF_FanBlade",
            (0.050, 0.052, 0.056, 1.0),
            metallic=0.18,
            roughness=0.32,
            coat_weight=0.12,
        ),
        # Architectural beveled optical smoked glass cutaway window
        "smoked_glass": _make_bsdf_mat(
            "EF_SmokedGlass",
            (0.42, 0.45, 0.48, 1.0),
            metallic=0.0,
            roughness=0.05,
            transmission=0.86,
            ior=1.52,
            coat_weight=0.4,
            coat_roughness=0.03,
        ),
        # Signature Endfield Protocol Yellow satin anodized accent
        "endfield_yellow": _make_bsdf_mat(
            "EF_Yellow",
            (0.96, 0.76, 0.01, 1.0),
            metallic=0.22,
            roughness=0.24,
            coat_weight=0.35,
            coat_roughness=0.12,
        ),
        # Illuminated Endfield Yellow active/focused hardware state
        "endfield_yellow_active": _make_bsdf_mat(
            "EF_YellowActive",
            (0.98, 0.80, 0.02, 1.0),
            metallic=0.35,
            roughness=0.20,
            coat_weight=0.45,
            coat_roughness=0.10,
            emission_color=(1.0, 0.82, 0.02, 1.0),
            emission_strength=0.85,
        ),
        # Crisp bright yellow LED telemetry strip
        "yellow_emissive": _make_bsdf_mat(
            "EF_YellowLED",
            (1.0, 0.88, 0.04, 1.0),
            metallic=0.0,
            roughness=0.12,
            emission_color=(1.0, 0.85, 0.02, 1.0),
            emission_strength=3.6,
        ),
        # Critical crimson warning strip (for >90% storage warning monolith)
        "crimson_active": _make_bsdf_mat(
            "EF_CrimsonActive",
            (0.82, 0.11, 0.13, 1.0),
            metallic=0.30,
            roughness=0.22,
            coat_weight=0.35,
            emission_color=(0.95, 0.14, 0.16, 1.0),
            emission_strength=0.75,
        ),
        # Frosted acrylic crystal body (storage core & lightbars)
        "frosted_crystal": _make_bsdf_mat(
            "EF_FrostedCrystal",
            (0.68, 0.70, 0.72, 1.0),
            metallic=0.05,
            roughness=0.24,
            transmission=0.58,
            ior=1.49,
            coat_weight=0.35,
        ),
    }


# ---------------------------------------------------------------------------
# Studio Lighting Rigs (Alabaster Light & Warm Obsidian Dark)
# ---------------------------------------------------------------------------


def setup_studio_lighting(
    scene: bpy.types.Scene,
    mode: str = "light",
    scale: float = 1.0,
    center: tuple[float, float, float] = (0.0, 0.0, 0.0),
) -> bpy.types.Collection:
    """Create crisp architectural softbox lighting for either 'light' or 'dark' polarity."""
    # Remove any previous lighting collection
    old = bpy.data.collections.get("StudioLighting")
    if old is not None:
        for obj in list(old.objects):
            bpy.data.objects.remove(obj, do_unlink=True)
        bpy.data.collections.remove(old)

    lcol = new_collection("StudioLighting")
    cx, cy, cz = center

    # World ambient environment (subtle studio soft-dome)
    world = bpy.data.worlds.get("StudioWorld") or bpy.data.worlds.new("StudioWorld")
    scene.world = world
    if world.node_tree is None:
        world.use_nodes = True
    wnt = world.node_tree
    bg = wnt.nodes.get("Background")
    if bg is not None:
        if mode == "light":
            bg.inputs["Color"].default_value = (0.78, 0.78, 0.76, 1.0)
            bg.inputs["Strength"].default_value = 0.58
        else:
            bg.inputs["Color"].default_value = (0.14, 0.14, 0.145, 1.0)
            bg.inputs["Strength"].default_value = 0.28

    def add_area(
        name: str,
        loc: tuple[float, float, float],
        target: tuple[float, float, float],
        energy: float,
        color: tuple[float, float, float],
        sx: float,
        sy: float,
        spread_deg: float = 105.0,
    ) -> None:
        ldata = bpy.data.lights.new(name=name, type="AREA")
        ldata.shape = "RECTANGLE"
        ldata.size = sx * scale
        ldata.size_y = sy * scale
        ldata.energy = energy * (scale * scale)
        ldata.color = color
        if hasattr(ldata, "spread"):
            ldata.spread = math.radians(spread_deg)
        lobj = bpy.data.objects.new(name=name, object_data=ldata)
        lobj.location = (cx + loc[0] * scale, cy + loc[1] * scale, cz + loc[2] * scale)
        direction = Vector(target) - lobj.location
        lobj.rotation_euler = direction.to_track_quat("-Z", "Y").to_euler()
        link_obj(lobj, lcol)

    if mode == "light":
        # High-key warm architectural studio softbox (sculpts titanium & dark anodized crisp edges)
        add_area("KeySoftbox", (-4.8, -5.2, 6.2), center, 440.0, (1.0, 0.985, 0.95), 5.5, 4.0, 95.0)
        add_area("TopStrip", (0.2, 0.5, 7.6), center, 260.0, (0.98, 0.99, 1.0), 6.5, 2.2, 110.0)
        add_area("RimRight", (6.2, 3.8, 3.6), center, 340.0, (0.94, 0.97, 1.0), 3.4, 4.5, 85.0)
        add_area("FillFront", (3.5, -5.6, 2.6), center, 130.0, (1.0, 0.99, 0.97), 4.5, 3.0, 120.0)
        scene.view_settings.exposure = 0.15
    else:
        # Warm Obsidian dramatic studio rim-lit rig (bright metallic edge catchlights + warm yellow kick)
        add_area("KeySoftbox", (-5.0, -5.0, 5.8), center, 520.0, (0.98, 0.98, 0.99), 4.8, 3.2, 82.0)
        add_area("TopStrip", (0.0, 1.2, 7.4), center, 320.0, (1.0, 0.99, 0.96), 6.8, 1.6, 90.0)
        add_area("RimGold", (6.0, 4.2, 3.4), center, 420.0, (1.0, 0.92, 0.68), 2.8, 4.2, 75.0)
        add_area("RimCool", (-5.8, 4.0, 3.2), center, 240.0, (0.86, 0.92, 1.0), 3.2, 3.6, 80.0)
        scene.view_settings.exposure = 0.25

    return lcol


def add_shadow_catcher_floor(
    z: float = 0.0,
    size: float = 36.0,
    col: bpy.types.Collection | None = None,
) -> bpy.types.Object:
    mesh = bpy.data.meshes.new("ShadowCatcherMesh")
    bm = bmesh.new()
    bmesh.ops.create_grid(bm, x_segments=1, y_segments=1, size=size * 0.5)
    bm.to_mesh(mesh)
    bm.free()
    obj = bpy.data.objects.new("ShadowCatcherFloor", mesh)
    obj.location = (0.0, 0.0, z)
    obj.is_shadow_catcher = True
    link_obj(obj, col)
    return obj


def setup_camera(
    scene: bpy.types.Scene,
    loc: tuple[float, float, float],
    target: tuple[float, float, float],
    lens_mm: float = 65.0,
    ortho_scale: float | None = None,
) -> bpy.types.Object:
    cam_data = bpy.data.cameras.new("StudioCam")
    if ortho_scale is not None:
        cam_data.type = "ORTHO"
        cam_data.ortho_scale = ortho_scale
    else:
        cam_data.type = "PERSP"
        cam_data.lens = lens_mm
    cam_data.clip_start = 0.05
    cam_data.clip_end = 200.0
    cam_obj = bpy.data.objects.new("StudioCam", cam_data)
    cam_obj.location = Vector(loc)
    direction = Vector(target) - Vector(loc)
    cam_obj.rotation_euler = direction.to_track_quat("-Z", "Y").to_euler()
    link_obj(cam_obj)
    scene.camera = cam_obj
    return cam_obj


# ---------------------------------------------------------------------------
# Precision CAD Mesh Primitives (Beveled, Weighted Normals, Clean Topology)
# ---------------------------------------------------------------------------


def _apply_smooth_and_bevel(
    obj: bpy.types.Object,
    bevel: float = 0.0,
    segments: int = 3,
    angle_limit_deg: float = 30.0,
) -> None:
    if bevel > 0.0:
        mod = obj.modifiers.new(name="Bevel", type="BEVEL")
        mod.width = bevel
        mod.segments = segments
        mod.limit_method = "ANGLE"
        mod.angle_limit = math.radians(angle_limit_deg)
        mod.harden_normals = False
    # Smooth shading on curved/beveled faces while keeping flat faces crisp via weighted normal
    mesh = obj.data
    if isinstance(mesh, bpy.types.Mesh):
        for poly in mesh.polygons:
            poly.use_smooth = True
        try:
            wn = obj.modifiers.new(name="WeightedNormal", type="WEIGHTED_NORMAL")
            wn.keep_sharp = True
        except Exception:
            pass


def assign_mat(obj: bpy.types.Object, mat: bpy.types.Material | None) -> None:
    if mat is None:
        return
    if len(obj.data.materials) == 0:
        obj.data.materials.append(mat)
    else:
        obj.data.materials[0] = mat


def add_chamfer_box(
    name: str,
    size: tuple[float, float, float],
    loc: tuple[float, float, float] = (0.0, 0.0, 0.0),
    rot: tuple[float, float, float] = (0.0, 0.0, 0.0),
    bevel: float = 0.015,
    segments: int = 3,
    mat: bpy.types.Material | None = None,
    col: bpy.types.Collection | None = None,
) -> bpy.types.Object:
    mesh = bpy.data.meshes.new(name + "_Mesh")
    bm = bmesh.new()
    bmesh.ops.create_cube(bm, size=1.0)
    bmesh.ops.scale(bm, vec=Vector(size), verts=bm.verts)
    bm.to_mesh(mesh)
    bm.free()

    obj = bpy.data.objects.new(name, mesh)
    obj.location = Vector(loc)
    obj.rotation_euler = Euler(rot, "XYZ")
    link_obj(obj, col)
    assign_mat(obj, mat)
    max_safe = min(size) * 0.38
    _apply_smooth_and_bevel(obj, bevel=min(bevel, max_safe), segments=segments)
    return obj


def add_octa_plate(
    name: str,
    sx: float,
    sy: float,
    sz: float,
    corner_cut: float,
    loc: tuple[float, float, float] = (0.0, 0.0, 0.0),
    rot: tuple[float, float, float] = (0.0, 0.0, 0.0),
    bevel: float = 0.012,
    segments: int = 3,
    mat: bpy.types.Material | None = None,
    col: bpy.types.Collection | None = None,
) -> bpy.types.Object:
    """Create a 45-degree chamfered octagonal industrial slab extruded along Z."""
    hx, hy, hz = sx * 0.5, sy * 0.5, sz * 0.5
    c = min(corner_cut, hx * 0.8, hy * 0.8)
    pts_2d = [
        (-hx + c, -hy),
        (hx - c, -hy),
        (hx, -hy + c),
        (hx, hy - c),
        (hx - c, hy),
        (-hx + c, hy),
        (-hx, hy - c),
        (-hx, -hy + c),
    ]
    mesh = bpy.data.meshes.new(name + "_Mesh")
    bm = bmesh.new()
    bot_verts = [bm.verts.new((x, y, -hz)) for x, y in pts_2d]
    top_verts = [bm.verts.new((x, y, hz)) for x, y in pts_2d]
    bm.faces.new(list(reversed(bot_verts)))
    bm.faces.new(top_verts)
    n = len(pts_2d)
    for i in range(n):
        j = (i + 1) % n
        bm.faces.new([bot_verts[i], bot_verts[j], top_verts[j], top_verts[i]])
    bmesh.ops.recalc_face_normals(bm, faces=bm.faces)
    bm.to_mesh(mesh)
    bm.free()

    obj = bpy.data.objects.new(name, mesh)
    obj.location = Vector(loc)
    obj.rotation_euler = Euler(rot, "XYZ")
    link_obj(obj, col)
    assign_mat(obj, mat)
    _apply_smooth_and_bevel(obj, bevel=min(bevel, sz * 0.35), segments=segments)
    return obj


def add_cylinder(
    name: str,
    radius: float,
    depth: float,
    loc: tuple[float, float, float] = (0.0, 0.0, 0.0),
    rot: tuple[float, float, float] = (0.0, 0.0, 0.0),
    vertices: int = 48,
    bevel: float = 0.008,
    mat: bpy.types.Material | None = None,
    col: bpy.types.Collection | None = None,
) -> bpy.types.Object:
    mesh = bpy.data.meshes.new(name + "_Mesh")
    bm = bmesh.new()
    bmesh.ops.create_cone(
        bm,
        cap_ends=True,
        cap_tris=False,
        segments=vertices,
        radius1=radius,
        radius2=radius,
        depth=depth,
    )
    bm.to_mesh(mesh)
    bm.free()

    obj = bpy.data.objects.new(name, mesh)
    obj.location = Vector(loc)
    obj.rotation_euler = Euler(rot, "XYZ")
    link_obj(obj, col)
    assign_mat(obj, mat)
    _apply_smooth_and_bevel(obj, bevel=min(bevel, depth * 0.35, radius * 0.35), segments=2)
    return obj


def add_ring_tube(
    name: str,
    outer_r: float,
    inner_r: float,
    depth: float,
    loc: tuple[float, float, float] = (0.0, 0.0, 0.0),
    rot: tuple[float, float, float] = (0.0, 0.0, 0.0),
    segments: int = 64,
    bevel: float = 0.006,
    mat: bpy.types.Material | None = None,
    col: bpy.types.Collection | None = None,
) -> bpy.types.Object:
    """Machined hollow cylindrical ring (for fan shrouds, optical bezels, bus rings)."""
    mesh = bpy.data.meshes.new(name + "_Mesh")
    bm = bmesh.new()
    hz = depth * 0.5
    o_bot, o_top, i_bot, i_top = [], [], [], []
    for k in range(segments):
        a = (2.0 * math.pi * k) / segments
        ca, sa = math.cos(a), math.sin(a)
        o_bot.append(bm.verts.new((outer_r * ca, outer_r * sa, -hz)))
        o_top.append(bm.verts.new((outer_r * ca, outer_r * sa, hz)))
        i_bot.append(bm.verts.new((inner_r * ca, inner_r * sa, -hz)))
        i_top.append(bm.verts.new((inner_r * ca, inner_r * sa, hz)))
    for k in range(segments):
        kn = (k + 1) % segments
        bm.faces.new([o_bot[k], o_bot[kn], o_top[kn], o_top[k]])
        bm.faces.new([i_bot[kn], i_bot[k], i_top[k], i_top[kn]])
        bm.faces.new([o_top[k], o_top[kn], i_top[kn], i_top[k]])
        bm.faces.new([i_bot[k], i_bot[kn], o_bot[kn], o_bot[k]])
    bmesh.ops.recalc_face_normals(bm, faces=bm.faces)
    bm.to_mesh(mesh)
    bm.free()

    obj = bpy.data.objects.new(name, mesh)
    obj.location = Vector(loc)
    obj.rotation_euler = Euler(rot, "XYZ")
    link_obj(obj, col)
    assign_mat(obj, mat)
    _apply_smooth_and_bevel(obj, bevel=min(bevel, (outer_r - inner_r) * 0.25, depth * 0.25), segments=2)
    return obj


def add_torx_screw(
    name: str,
    radius: float,
    loc: tuple[float, float, float],
    rot: tuple[float, float, float] = (0.0, 0.0, 0.0),
    mat: bpy.types.Material | None = None,
    dark_mat: bpy.types.Material | None = None,
    col: bpy.types.Collection | None = None,
) -> list[bpy.types.Object]:
    head = add_cylinder(
        name + "_Head",
        radius=radius,
        depth=radius * 0.55,
        loc=loc,
        rot=rot,
        vertices=18,
        bevel=radius * 0.16,
        mat=mat,
        col=col,
    )
    socket = add_cylinder(
        name + "_Socket",
        radius=radius * 0.48,
        depth=radius * 0.35,
        loc=(loc[0], loc[1], loc[2] + radius * 0.16),
        rot=rot,
        vertices=6,
        bevel=radius * 0.04,
        mat=dark_mat or mat,
        col=col,
    )
    return [head, socket]


def add_heatpipe(
    name: str,
    points: Sequence[tuple[float, float, float]],
    radius: float,
    mat: bpy.types.Material | None = None,
    col: bpy.types.Collection | None = None,
    resolution: int = 16,
) -> bpy.types.Object:
    curve = bpy.data.curves.new(name=name + "_Curve", type="CURVE")
    curve.dimensions = "3D"
    curve.bevel_depth = radius
    curve.bevel_resolution = 6
    curve.use_fill_caps = True
    spline = curve.splines.new("NURBS")
    spline.points.add(len(points) - 1)
    for idx, pt in enumerate(points):
        spline.points[idx].co = (pt[0], pt[1], pt[2], 1.0)
    spline.use_endpoint_u = True
    spline.order_u = min(4, len(points))
    spline.resolution_u = resolution

    obj = bpy.data.objects.new(name, curve)
    link_obj(obj, col)
    assign_mat(obj, mat)
    return obj


def add_swept_axial_fan(
    name_prefix: str,
    outer_r: float,
    hub_r: float,
    depth: float,
    num_blades: int,
    loc: tuple[float, float, float],
    shroud_mat: bpy.types.Material,
    blade_mat: bpy.types.Material,
    hub_mat: bpy.types.Material,
    accent_mat: bpy.types.Material | None = None,
    col: bpy.types.Collection | None = None,
) -> list[bpy.types.Object]:
    """Sculpt a true 3D aerodynamic 9-blade swept & twisted axial cooling rotor + shroud."""
    objs: list[bpy.types.Object] = []
    lx, ly, lz = loc

    # 1. Outer recessed bevel shroud ring
    objs.append(
        add_ring_tube(
            f"{name_prefix}_Shroud",
            outer_r=outer_r * 1.08,
            inner_r=outer_r * 0.99,
            depth=depth * 1.15,
            loc=(lx, ly, lz),
            segments=64,
            bevel=depth * 0.08,
            mat=shroud_mat,
            col=col,
        )
    )
    # 2. Inner recessed well floor so the rotor sits in real mechanical depth
    objs.append(
        add_cylinder(
            f"{name_prefix}_WellBack",
            radius=outer_r * 0.985,
            depth=depth * 0.14,
            loc=(lx, ly, lz - depth * 0.48),
            vertices=48,
            bevel=0.002,
            mat=blade_mat,
            col=col,
        )
    )
    # 3. Machined impeller outer barrier ring connecting blade tips (modern RTX axial tech!)
    objs.append(
        add_ring_tube(
            f"{name_prefix}_BarrierRing",
            outer_r=outer_r * 0.96,
            inner_r=outer_r * 0.905,
            depth=depth * 0.52,
            loc=(lx, ly, lz + depth * 0.04),
            segments=64,
            bevel=depth * 0.04,
            mat=blade_mat,
            col=col,
        )
    )
    # 4. Central motor hub + metallic brushed hub cap + thin Endfield yellow ring
    objs.append(
        add_cylinder(
            f"{name_prefix}_Hub",
            radius=hub_r,
            depth=depth * 0.80,
            loc=(lx, ly, lz + depth * 0.02),
            vertices=48,
            bevel=depth * 0.10,
            mat=blade_mat,
            col=col,
        )
    )
    objs.append(
        add_cylinder(
            f"{name_prefix}_HubCap",
            radius=hub_r * 0.78,
            depth=depth * 0.18,
            loc=(lx, ly, lz + depth * 0.39),
            vertices=48,
            bevel=depth * 0.04,
            mat=hub_mat,
            col=col,
        )
    )
    if accent_mat is not None:
        objs.append(
            add_ring_tube(
                f"{name_prefix}_AccentRing",
                outer_r=hub_r * 0.93,
                inner_r=hub_r * 0.82,
                depth=depth * 0.08,
                loc=(lx, ly, lz + depth * 0.43),
                segments=48,
                bevel=0.002,
                mat=accent_mat,
                col=col,
            )
        )

    # 5. True 3D swept & twisted airfoil blades (single unified smooth mesh!)
    bm = bmesh.new()
    radial_steps = 8
    chord_steps = 4
    blade_thickness = depth * 0.075
    for b_idx in range(num_blades):
        base_ang = (2.0 * math.pi * b_idx) / num_blades
        rings_top: list[list[bmesh.types.BMVert]] = []
        rings_bot: list[list[bmesh.types.BMVert]] = []
        for rs in range(radial_steps + 1):
            t = rs / radial_steps
            r = hub_r * 0.90 + t * (outer_r * 0.93 - hub_r * 0.90)
            # Aerodynamic forward-swept crescent curve
            sweep = 0.42 * (t**1.45) - 0.10 * t
            # Realistic blade pitch angle decreases smoothly from root to tip
            pitch = math.radians(38.0 - 15.0 * t)
            chord = (outer_r * 0.36) * (0.68 + 0.52 * math.sin(t * math.pi * 0.82))
            camber_h = chord * 0.09
            row_t: list[bmesh.types.BMVert] = []
            row_b: list[bmesh.types.BMVert] = []
            for cs in range(chord_steps + 1):
                u = (cs / chord_steps) - 0.5  # -0.5 .. +0.5 across chord
                local_c = u * chord
                camber = camber_h * (1.0 - 4.0 * u * u)
                # Airfoil local coordinates rotated by pitch
                tangential = local_c * math.cos(pitch) - camber * math.sin(pitch)
                axial_z = local_c * math.sin(pitch) + camber * math.cos(pitch)
                th = blade_thickness * (0.45 + 0.55 * (1.0 - 4.0 * u * u))
                ang = base_ang + sweep + tangential / max(r, 0.05)
                ca, sa = math.cos(ang), math.sin(ang)
                row_t.append(bm.verts.new((lx + r * ca, ly + r * sa, lz + axial_z + th * 0.5)))
                row_b.append(bm.verts.new((lx + r * ca, ly + r * sa, lz + axial_z - th * 0.5)))
            rings_top.append(row_t)
            rings_bot.append(row_b)

        # Skin top, bottom, leading/trailing edges, and tip cap
        for rs in range(radial_steps):
            for cs in range(chord_steps):
                bm.faces.new([
                    rings_top[rs][cs],
                    rings_top[rs + 1][cs],
                    rings_top[rs + 1][cs + 1],
                    rings_top[rs][cs + 1],
                ])
                bm.faces.new([
                    rings_bot[rs][cs + 1],
                    rings_bot[rs + 1][cs + 1],
                    rings_bot[rs + 1][cs],
                    rings_bot[rs][cs],
                ])
            # Leading & trailing edge walls
            bm.faces.new([rings_bot[rs][0], rings_bot[rs + 1][0], rings_top[rs + 1][0], rings_top[rs][0]])
            bm.faces.new([
                rings_top[rs][chord_steps],
                rings_top[rs + 1][chord_steps],
                rings_bot[rs + 1][chord_steps],
                rings_bot[rs][chord_steps],
            ])
        for cs in range(chord_steps):
            bm.faces.new([
                rings_top[radial_steps][cs],
                rings_bot[radial_steps][cs],
                rings_bot[radial_steps][cs + 1],
                rings_top[radial_steps][cs + 1],
            ])

    bmesh.ops.recalc_face_normals(bm, faces=bm.faces)
    bmesh_data = bpy.data.meshes.new(f"{name_prefix}_BladesMesh")
    bm.to_mesh(bmesh_data)
    bm.free()
    blades_obj = bpy.data.objects.new(f"{name_prefix}_Blades", bmesh_data)
    link_obj(blades_obj, col)
    assign_mat(blades_obj, blade_mat)
    for poly in bmesh_data.polygons:
        poly.use_smooth = True
    objs.append(blades_obj)
    return objs


def add_finstack(
    name: str,
    count: int,
    span_x: float,
    fin_t: float,
    fin_y: float,
    fin_z: float,
    loc: tuple[float, float, float],
    mat: bpy.types.Material,
    col: bpy.types.Collection | None = None,
) -> bpy.types.Object:
    """Create a single unified bmesh array of precision stamped cooling fins."""
    mesh = bpy.data.meshes.new(name + "_Mesh")
    bm = bmesh.new()
    lx, ly, lz = loc
    step = span_x / max(count - 1, 1)
    start_x = lx - span_x * 0.5
    for i in range(count):
        fx = start_x + i * step
        ret = bmesh.ops.create_cube(bm, size=1.0)
        bmesh.ops.scale(bm, vec=Vector((fin_t, fin_y, fin_z)), verts=ret["verts"])
        bmesh.ops.translate(bm, vec=Vector((fx, ly, lz)), verts=ret["verts"])
    bm.to_mesh(mesh)
    bm.free()
    obj = bpy.data.objects.new(name, mesh)
    link_obj(obj, col)
    assign_mat(obj, mat)
    return obj


def add_smd_array(
    name: str,
    positions: Sequence[tuple[float, float, float]],
    size: tuple[float, float, float],
    body_mat: bpy.types.Material,
    cap_mat: bpy.types.Material,
    col: bpy.types.Collection | None = None,
) -> list[bpy.types.Object]:
    """Batch-build miniature ceramic SMD decoupling capacitors with silver end-caps."""
    sx, sy, sz = size
    bm_body = bmesh.new()
    bm_caps = bmesh.new()
    cap_x = sx * 0.24
    for px, py, pz in positions:
        r0 = bmesh.ops.create_cube(bm_body, size=1.0)
        bmesh.ops.scale(bm_body, vec=Vector((sx * 0.56, sy, sz)), verts=r0["verts"])
        bmesh.ops.translate(bm_body, vec=Vector((px, py, pz)), verts=r0["verts"])
        for side in (-1.0, 1.0):
            rc = bmesh.ops.create_cube(bm_caps, size=1.0)
            bmesh.ops.scale(bm_caps, vec=Vector((cap_x, sy * 1.04, sz * 1.04)), verts=rc["verts"])
            bmesh.ops.translate(
                bm_caps,
                vec=Vector((px + side * (sx * 0.38), py, pz)),
                verts=rc["verts"],
            )
    out = []
    for suffix, bm, mat in (("_Body", bm_body, body_mat), ("_Caps", bm_caps, cap_mat)):
        m = bpy.data.meshes.new(name + suffix + "_Mesh")
        bm.to_mesh(m)
        bm.free()
        o = bpy.data.objects.new(name + suffix, m)
        link_obj(o, col)
        assign_mat(o, mat)
        out.append(o)
    return out


# ---------------------------------------------------------------------------
# Sub-Pixel Camera Projection & Tight Alpha-Cropped WebP Export
# ---------------------------------------------------------------------------


def project_world_point(
    scene: bpy.types.Scene,
    cam_obj: bpy.types.Object,
    pt: tuple[float, float, float] | Vector,
) -> list[float]:
    """Return normalized [u, v] in GPUI top-left coordinates (0..1, 0..1)."""
    co = world_to_camera_view(scene, cam_obj, Vector(pt))
    return [round(float(co.x), 5), round(float(1.0 - co.y), 5)]


def project_objects_bbox(
    scene: bpy.types.Scene,
    cam_obj: bpy.types.Object,
    objs: Iterable[bpy.types.Object],
) -> list[float]:
    """Return tight screen-space [u0, v0, u1, v1] of all world-space bounding corners."""
    depsgraph = bpy.context.evaluated_depsgraph_get()
    u_min, v_min = 1.0, 1.0
    u_max, v_max = 0.0, 0.0
    found = False
    for obj in objs:
        if obj.type not in ("MESH", "CURVE"):
            continue
        eval_obj = obj.evaluated_get(depsgraph)
        mw = eval_obj.matrix_world
        for corner in eval_obj.bound_box:
            co = world_to_camera_view(scene, cam_obj, mw @ Vector(corner))
            u = float(co.x)
            v = float(1.0 - co.y)
            u_min = min(u_min, u)
            v_min = min(v_min, v)
            u_max = max(u_max, u)
            v_max = max(v_max, v)
            found = True
    if not found:
        return [0.0, 0.0, 1.0, 1.0]
    return [
        round(max(0.0, u_min), 5),
        round(max(0.0, v_min), 5),
        round(min(1.0, u_max), 5),
        round(min(1.0, v_max), 5),
    ]


def set_collection_visibility(col: bpy.types.Collection, visible: bool) -> None:
    col.hide_render = not visible
    col.hide_viewport = not visible
    for obj in col.objects:
        obj.hide_render = not visible
        obj.hide_viewport = not visible


def render_to_webp(
    scene: bpy.types.Scene,
    webp_path: Path,
    preview_png_path: Path | None = None,
    crop_alpha: bool = False,
    pad_px: int = 8,
    quality: int = 94,
    alpha_threshold: int = 3,
    feather_px: int = 0,
) -> dict[str, object]:
    """Render scene via Cycles OptiX, optionally crop tightly to alpha bounds, and save WebP.

    `feather_px` fades the soft ground shadow (pixels under alpha 96) to nothing over that many px
    toward the sprite's frame. Without it the frame cuts the shadow off along a straight line, which
    shows on a light page."""
    ensure_dirs()
    tmp_png = webp_path.with_suffix(".tmp.png")
    scene.render.image_settings.file_format = "PNG"
    scene.render.image_settings.color_mode = "RGBA"
    scene.render.filepath = str(tmp_png)
    bpy.ops.render.render(write_still=True)

    # Use system Python Pillow for fast lossless alpha-bbox crop + high-quality RGBA WebP export
    helper = (
        "import json, sys\n"
        "from PIL import Image\n"
        "src, dst_webp, dst_prev, crop_flag, pad, qual, thresh, feather = sys.argv[1:9]\n"
        "im = Image.open(src).convert('RGBA')\n"
        "W, H = im.size\n"
        "rect = [0.0, 0.0, 1.0, 1.0]\n"
        "if crop_flag == '1':\n"
        "    alpha = im.getchannel('A')\n"
        "    mask = alpha.point(lambda p: 255 if p > int(thresh) else 0)\n"
        "    bb = mask.getbbox()\n"
        "    if bb:\n"
        "        p = int(pad)\n"
        "        x0 = max(0, bb[0] - p)\n"
        "        y0 = max(0, bb[1] - p)\n"
        "        x1 = min(W, bb[2] + p)\n"
        "        y1 = min(H, bb[3] + p)\n"
        "        im = im.crop((x0, y0, x1, y1))\n"
        "        rect = [round(x0 / W, 5), round(y0 / H, 5), round(x1 / W, 5), round(y1 / H, 5)]\n"
        "if int(feather) > 0:\n"
        "    from PIL import ImageChops, ImageDraw\n"
        "    n = int(feather)\n"
        "    ramp = Image.new('L', im.size, 255)\n"
        "    draw = ImageDraw.Draw(ramp)\n"
        "    for i in range(n):\n"
        "        draw.rectangle([i, i, im.size[0] - 1 - i, im.size[1] - 1 - i], outline=int(255 * i / n))\n"
        "    alpha = im.getchannel('A')\n"
        "    soft = alpha.point(lambda p: 255 if p < 96 else 0)\n"
        "    im.putalpha(Image.composite(ImageChops.multiply(alpha, ramp), alpha, soft))\n"
        "im.save(dst_webp, 'WEBP', quality=int(qual), method=6)\n"
        "if dst_prev:\n"
        "    im.save(dst_prev, 'PNG', optimize=True)\n"
        "print(json.dumps({'w': im.size[0], 'h': im.size[1], 'full_w': W, 'full_h': H, 'rect': rect}))\n"
    )
    proc = subprocess.run(
        [
            "python",
            "-c",
            helper,
            str(tmp_png),
            str(webp_path),
            str(preview_png_path) if preview_png_path else "",
            "1" if crop_alpha else "0",
            str(pad_px),
            str(quality),
            str(alpha_threshold),
            str(feather_px),
        ],
        check=True,
        capture_output=True,
        text=True,
    )
    if tmp_png.exists():
        tmp_png.unlink()
    meta = json.loads(proc.stdout.strip().splitlines()[-1])
    meta["bytes"] = webp_path.stat().st_size
    return meta


def save_blend(name: str) -> Path:
    ensure_dirs()
    out = BLENDS_OUT_DIR / f"{name}.blend"
    bpy.ops.wm.save_as_mainfile(filepath=str(out))
    return out


def write_manifest(name: str, data: dict) -> Path:
    ensure_dirs()
    out = MODELS_OUT_DIR / f"{name}.json"
    out.write_text(json.dumps(data, indent=2), encoding="utf-8")
    return out
