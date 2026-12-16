"""CorePilot AIC kit: original PC-hardware units built in the visual grammar of Endfield's AIC
facilities (studied from the public facility renders, not copied from them).

Grammar:
  - every unit stands on a dark slate foundation: skirt, louvred body, inset deck, stacked corner posts
  - housings are a dark structural core clad with white ceramic armour panels (shadow gaps between
    panels, bolts in the corners, 45 degree cuts), never a bare box
  - windows are black gloss glass with a thin cream light line
  - one yellow paint band per unit; orange is reserved for moving / serviceable parts (levers,
    latches, pistons, cable heads)
  - logistics are orange light belts with white arrows, running in channels between rails
  - small truths everywhere: fasteners, vents, hoses, hazard marks, name plates

Palette (sRGB, converted to linear for Cycles): yellow #FFF100, orange #FF7600, cream glow #FFFBC1,
warn #FD4145, ceramic #E4E4E6, slate #4A5159, frame #33373C, glass #0A0A0C.
"""

from __future__ import annotations

import math
from dataclasses import dataclass

import bmesh
import bpy
from mathutils import Euler, Matrix, Vector

import common_studio as cs

R90 = math.radians(90.0)


def lin(hex_rgb: int, alpha: float = 1.0) -> tuple[float, float, float, float]:
    """sRGB hex -> linear RGBA."""

    def ch(v: int) -> float:
        s = v / 255.0
        return s / 12.92 if s <= 0.04045 else ((s + 0.055) / 1.055) ** 2.4

    return (ch(hex_rgb >> 16 & 255), ch(hex_rgb >> 8 & 255), ch(hex_rgb & 255), alpha)


# ---------------------------------------------------------------------------
# Materials
# ---------------------------------------------------------------------------


def _pbr(
    name: str,
    color: int,
    metallic: float = 0.0,
    rough: float = 0.4,
    coat: float = 0.0,
    dirt: float = 0.0,
    wear: float = 0.0,
    wear_color: int = 0xFFFFFF,
    bevel: float = 0.008,
    grain: float = 0.0,
    emit: int | None = None,
    strength: float = 0.0,
    alpha: float = 1.0,
    smudge_amp: float = 0.07,
) -> bpy.types.Material:
    """Principled material with render-time rounded edges, crevice dirt (AO) and edge wear (pointiness)."""
    existing = bpy.data.materials.get(name)
    if existing is not None:
        return existing
    mat = bpy.data.materials.new(name)
    mat.use_nodes = True
    nt = mat.node_tree
    nodes, links = nt.nodes, nt.links
    bsdf = nodes["Principled BSDF"]
    bsdf.inputs["Metallic"].default_value = metallic
    bsdf.inputs["Coat Weight"].default_value = coat
    bsdf.inputs["Coat Roughness"].default_value = 0.15
    bsdf.inputs["Alpha"].default_value = alpha
    if emit is not None and strength > 0.0:
        bsdf.inputs["Emission Color"].default_value = lin(emit)
        bsdf.inputs["Emission Strength"].default_value = strength

    def rgb(value):
        node = nodes.new("ShaderNodeRGB")
        node.outputs[0].default_value = value
        return node.outputs[0]

    def remap(src, lo, hi, out_lo, out_hi):
        node = nodes.new("ShaderNodeMapRange")
        node.inputs["From Min"].default_value = lo
        node.inputs["From Max"].default_value = hi
        node.inputs["To Min"].default_value = out_lo
        node.inputs["To Max"].default_value = out_hi
        links.new(src, node.inputs["Value"])
        return node.outputs["Result"]

    def mix(fac, a, b):
        node = nodes.new("ShaderNodeMix")
        node.data_type = "RGBA"
        links.new(fac, node.inputs[0])
        links.new(a, node.inputs[6])
        links.new(b, node.inputs[7])
        return node.outputs[2]

    base = lin(color)
    cur = rgb(base)
    if dirt > 0.0:
        ao = nodes.new("ShaderNodeAmbientOcclusion")
        ao.samples = 8
        ao.inputs["Distance"].default_value = 0.16
        cur = mix(remap(ao.outputs["AO"], 0.35, 0.92, dirt, 0.0), cur, rgb((base[0] * 0.22, base[1] * 0.22, base[2] * 0.25, 1.0)))
    if wear > 0.0:
        geo = nodes.new("ShaderNodeNewGeometry")
        cur = mix(remap(geo.outputs["Pointiness"], 0.515, 0.60, 0.0, wear), cur, rgb(lin(wear_color)))
    links.new(cur, bsdf.inputs["Base Color"])

    coord = nodes.new("ShaderNodeTexCoord")
    smudge = nodes.new("ShaderNodeTexNoise")
    smudge.inputs["Scale"].default_value = 3.2
    smudge.inputs["Detail"].default_value = 3.0
    links.new(coord.outputs["Object"], smudge.inputs["Vector"])
    links.new(remap(smudge.outputs["Fac"], 0.3, 0.7, max(0.03, rough - smudge_amp), min(0.95, rough + smudge_amp)), bsdf.inputs["Roughness"])

    normal = None
    if bevel > 0.0:
        bev = nodes.new("ShaderNodeBevel")
        bev.samples = 6
        bev.inputs["Radius"].default_value = bevel
        normal = bev.outputs["Normal"]
    if grain > 0.0:
        fine = nodes.new("ShaderNodeTexNoise")
        fine.inputs["Scale"].default_value = 180.0
        fine.inputs["Detail"].default_value = 4.0
        links.new(coord.outputs["Object"], fine.inputs["Vector"])
        bump = nodes.new("ShaderNodeBump")
        bump.inputs["Strength"].default_value = grain
        bump.inputs["Distance"].default_value = 0.002
        links.new(fine.outputs["Fac"], bump.inputs["Height"])
        if normal is not None:
            links.new(normal, bump.inputs["Normal"])
        normal = bump.outputs["Normal"]
    if normal is not None:
        links.new(normal, bsdf.inputs["Normal"])
    return mat


def aic_materials() -> dict[str, bpy.types.Material]:
    return {
        "slate": _pbr("AIC_Slate", 0x2B2F34, metallic=0.35, rough=0.5, dirt=0.5, wear=0.5, wear_color=0x8A929B, grain=0.05, smudge_amp=0.025),
        "slate_top": _pbr("AIC_SlateTop", 0x363B41, metallic=0.3, rough=0.46, dirt=0.45, wear=0.45, wear_color=0x9AA2AA, grain=0.05, smudge_amp=0.025),
        "recess": _pbr("AIC_Recess", 0x15171A, metallic=0.3, rough=0.62, bevel=0.0),
        "frame": _pbr("AIC_Frame", 0x33373C, metallic=0.6, rough=0.42, dirt=0.4, wear=0.5, wear_color=0x8A9097, grain=0.04),
        "steel": _pbr("AIC_Steel", 0x9A9FA5, metallic=0.92, rough=0.26, dirt=0.3, bevel=0.004),
        "ceramic": _pbr("AIC_Ceramic", 0xE4E4E6, rough=0.38, coat=0.25, dirt=0.75, bevel=0.01, grain=0.012),
        "ceramic_grey": _pbr("AIC_CeramicGrey", 0xA9ACB0, rough=0.4, coat=0.2, dirt=0.7, bevel=0.008, grain=0.012),
        "glass": _pbr("AIC_Glass", 0x0A0A0C, rough=0.05, coat=1.0, bevel=0.004),
        "die": _pbr("AIC_Die", 0x1B2430, metallic=0.7, rough=0.16, coat=0.6, bevel=0.003),
        "pcb": _pbr("AIC_Pcb", 0x1F2428, metallic=0.2, rough=0.5, dirt=0.4, bevel=0.003),
        "fan": _pbr("AIC_Fan", 0x1A1C1F, rough=0.34, coat=0.3, dirt=0.3, bevel=0.004),
        "rubber": _pbr("AIC_Rubber", 0x131416, rough=0.72, bevel=0.0),
        "yellow": _pbr("AIC_Yellow", 0xFFF100, rough=0.42, coat=0.2, dirt=0.4, bevel=0.006),
        "orange": _pbr("AIC_Orange", 0xFF7600, rough=0.42, coat=0.2, dirt=0.4, bevel=0.006),
        "hazard_black": _pbr("AIC_HazardBlack", 0x141516, rough=0.5, bevel=0.0),
        "line_off": _pbr("AIC_LineOff", 0x6B6E62, rough=0.5, bevel=0.0),
        "glow_yellow": _pbr("AIC_GlowYellow", 0xFFFBC1, rough=0.3, bevel=0.0, emit=0xFFF58A, strength=4.5),
        "glow_hot": _pbr("AIC_GlowHot", 0xFFF100, rough=0.3, bevel=0.003, emit=0xFFF100, strength=2.6),
        "glow_white": _pbr("AIC_GlowWhite", 0xFFFFFF, rough=0.3, bevel=0.0, emit=0xFFFFFF, strength=5.0),
        "glow_warn": _pbr("AIC_GlowWarn", 0xFD4145, rough=0.3, bevel=0.0, emit=0xFD4145, strength=4.0),
        "belt": _pbr("AIC_Belt", 0xFF7A00, rough=0.5, bevel=0.0, emit=0xFF7A00, strength=0.7, alpha=0.9),
        "belt_edge": _pbr("AIC_BeltEdge", 0xFFFFFF, rough=0.3, bevel=0.0, emit=0xFFF4D6, strength=1.8),
        "belt_rubber": _pbr("AIC_BeltRubber", 0x17191C, rough=0.74, bevel=0.0),
    }


# ---------------------------------------------------------------------------
# Unit: one placeable assembly
# ---------------------------------------------------------------------------


@dataclass
class Face:
    """An outward-facing rectangle of a housing: local XY is the face plane, +Z points outward."""

    origin: tuple[float, float, float]
    rot: tuple[float, float, float]
    w: float
    h: float


FACE_ROT = {
    "t": (0.0, 0.0, 0.0),
    "s": (R90, 0.0, 0.0),
    "n": (R90, 0.0, math.pi),
    "e": (R90, 0.0, R90),
    "w": (R90, 0.0, -R90),
}


class Unit:
    """Parts are built around the origin (z up from 0), then the root is placed in the scene."""

    def __init__(self, name: str, col: bpy.types.Collection, mats: dict[str, bpy.types.Material]):
        self.name = name
        self.col = col
        self.mats = mats
        self.root = bpy.data.objects.new(f"{name}_Root", None)
        self.root.empty_display_size = 0.2
        cs.link_obj(self.root, col)
        self._parent = self.root
        self.objs: list[bpy.types.Object] = [self.root]
        self.swaps: list[tuple[bpy.types.Object, bpy.types.Material, bpy.types.Material]] = []
        self.parts: dict[str, list[bpy.types.Object]] = {}
        # Fan rotors: (blades object, axis point in the object's parent space).
        self.spins: list[tuple[bpy.types.Object, Vector]] = []

    def add(self, made, part: str | None = None, lit: str | None = None):
        """Adopt object(s). `lit` names the material shown in the active state."""
        items = made if isinstance(made, (list, tuple)) else [made]
        for obj in items:
            if obj.parent is None:
                obj.parent = self._parent
            self.objs.append(obj)
            if part is not None:
                self.parts.setdefault(part, []).append(obj)
            if lit is not None and obj.type == "MESH" and obj.data.materials:
                self.swaps.append((obj, obj.data.materials[0], self.mats[lit]))
        return made

    def group(self, name: str, loc=(0.0, 0.0, 0.0), rot=(0.0, 0.0, 0.0)) -> "_Group":
        empty = bpy.data.objects.new(f"{self.name}_{name}", None)
        empty.empty_display_size = 0.1
        empty.location = Vector(loc)
        empty.rotation_euler = Euler(rot, "XYZ")
        empty.parent = self._parent
        cs.link_obj(empty, self.col)
        self.objs.append(empty)
        return _Group(self, empty)

    def on(self, face: Face, name: str) -> "_Group":
        """Work in a face's own coordinates: (x along the face, y up the face, z outward)."""
        return self.group(name, face.origin, face.rot)

    def place(self, loc, yaw_deg: float = 0.0, scale: float = 1.0) -> "Unit":
        self.root.location = Vector(loc)
        self.root.rotation_euler = Euler((0.0, 0.0, math.radians(yaw_deg)), "XYZ")
        self.root.scale = (scale, scale, scale)
        return self

    def world(self, local) -> tuple[float, float, float]:
        """World position of a point given in the unit's own coordinates (after place())."""
        bpy.context.view_layer.update()
        return tuple(self.root.matrix_world @ Vector(local))

    def meshes(self, part: str | None = None) -> list[bpy.types.Object]:
        src = self.objs if part is None else self.parts.get(part, [])
        return [o for o in src if o.type in ("MESH", "CURVE")]

    def set_active(self, active: bool) -> None:
        for obj, idle, lit in self.swaps:
            cs.assign_mat(obj, lit if active else idle)

    def spin(self, angle: float) -> None:
        """Turn every fan rotor by `angle` (radians) about its own axis."""
        rot = Matrix.Rotation(angle, 4, "Z")
        for obj, axis in self.spins:
            obj.rotation_euler = Euler((0.0, 0.0, angle), "XYZ")
            obj.location = axis - (rot @ axis)


class _Group:
    def __init__(self, unit: Unit, empty: bpy.types.Object):
        self.unit = unit
        self.empty = empty
        self._prev = None

    def __enter__(self):
        self._prev = self.unit._parent
        self.unit._parent = self.empty
        return self.empty

    def __exit__(self, *exc):
        self.unit._parent = self._prev
        return False


# ---------------------------------------------------------------------------
# Primitive parts
# ---------------------------------------------------------------------------


def _flat(obj: bpy.types.Object) -> None:
    obj.modifiers.clear()
    for poly in obj.data.polygons:
        poly.use_smooth = False


def box(u: Unit, name, size, loc, mat: str, bevel=0.012, rot=(0.0, 0.0, 0.0), **kw):
    obj = cs.add_chamfer_box(f"{u.name}_{name}", size, loc=loc, rot=rot, bevel=bevel, segments=2,
                             mat=u.mats[mat], col=u.col)
    if bevel <= 0.0:
        _flat(obj)
    return u.add(obj, **kw)


def octa(u: Unit, name, sx, sy, sz, cut, loc, mat: str, bevel=0.012, rot=(0.0, 0.0, 0.0), **kw):
    return u.add(
        cs.add_octa_plate(f"{u.name}_{name}", sx, sy, sz, cut, loc=loc, rot=rot, bevel=bevel, segments=2,
                          mat=u.mats[mat], col=u.col),
        **kw,
    )


def cyl(u: Unit, name, radius, depth, loc, mat: str, rot=(0.0, 0.0, 0.0), bevel=0.006, verts=40, **kw):
    obj = cs.add_cylinder(f"{u.name}_{name}", radius, depth, loc=loc, rot=rot, vertices=verts,
                          bevel=bevel, mat=u.mats[mat], col=u.col)
    return u.add(obj, **kw)


def ring(u: Unit, name, outer_r, inner_r, depth, loc, mat: str, rot=(0.0, 0.0, 0.0), **kw):
    return u.add(
        cs.add_ring_tube(f"{u.name}_{name}", outer_r, inner_r, depth, loc=loc, rot=rot,
                         mat=u.mats[mat], col=u.col),
        **kw,
    )


def prism(u: Unit, name, pts, height, loc, mat: str, rot=(0.0, 0.0, 0.0), bevel=0.0, **kw):
    """Extrude a convex XY polygon (counter-clockwise) upward by `height`."""
    mesh = bpy.data.meshes.new(f"{u.name}_{name}_Mesh")
    bm = bmesh.new()
    bot = [bm.verts.new((x, y, 0.0)) for x, y in pts]
    top = [bm.verts.new((x, y, height)) for x, y in pts]
    bm.faces.new(list(reversed(bot)))
    bm.faces.new(top)
    n = len(pts)
    for i in range(n):
        j = (i + 1) % n
        bm.faces.new([bot[i], bot[j], top[j], top[i]])
    bmesh.ops.recalc_face_normals(bm, faces=bm.faces)
    bm.to_mesh(mesh)
    bm.free()
    obj = bpy.data.objects.new(f"{u.name}_{name}", mesh)
    obj.location = Vector(loc)
    obj.rotation_euler = Euler(rot, "XYZ")
    cs.link_obj(obj, u.col)
    cs.assign_mat(obj, u.mats[mat])
    if bevel > 0.0:
        cs._apply_smooth_and_bevel(obj, bevel=bevel, segments=2)
    return u.add(obj, **kw)


def profile(u: Unit, name, pts_xz, depth, loc, mat: str, bevel=0.008, **kw):
    """Extrude a side profile (x, z pairs, counter-clockwise seen from -Y) along Y, centred on loc.y."""
    return prism(u, name, pts_xz, depth, (loc[0], loc[1] + depth * 0.5, loc[2]), mat, rot=(R90, 0.0, 0.0), bevel=bevel, **kw)


def between(u: Unit, name, p0, p1, radius, mat: str, verts=14, **kw):
    """Cylinder from p0 to p1."""
    a, b = Vector(p0), Vector(p1)
    axis = b - a
    obj = cs.add_cylinder(f"{u.name}_{name}", radius, axis.length, loc=tuple((a + b) * 0.5), vertices=verts,
                          bevel=min(0.004, radius * 0.3), mat=u.mats[mat], col=u.col)
    obj.rotation_euler = axis.to_track_quat("Z", "Y").to_euler()
    return u.add(obj, **kw)


def arrow(u: Unit, name, size, loc, yaw_deg, mat="belt_edge", **kw):
    """Flat triangle pointing along local +X."""
    pts = [(size * 0.5, 0.0), (-size * 0.38, size * 0.44), (-size * 0.38, -size * 0.44)]
    return prism(u, name, pts, 0.008, loc, mat, rot=(0.0, 0.0, math.radians(yaw_deg)), **kw)


def seam(u: Unit, name, size, loc, rot=(0.0, 0.0, 0.0)):
    """Thin dark panel line."""
    box(u, name, size, loc, "recess", bevel=0.0, rot=rot)


def bolt(u: Unit, name, r, loc):
    """Fastener head with a drive recess, axis along local Z."""
    cyl(u, name, r, r * 0.6, (loc[0], loc[1], loc[2] + r * 0.3), "steel", bevel=r * 0.2, verts=14)
    cyl(u, f"{name}_Drive", r * 0.45, r * 0.2, (loc[0], loc[1], loc[2] + r * 0.56), "recess", bevel=0.0, verts=6)


def bolts(u: Unit, name, w, h, z, r=0.014, inset=0.05):
    """Four fasteners in the corners of a w x h rectangle centred on the local origin."""
    for sx in (-1, 1):
        for sy in (-1, 1):
            bolt(u, f"{name}{'e' if sx > 0 else 'w'}{'n' if sy > 0 else 's'}", r, (sx * (w * 0.5 - inset), sy * (h * 0.5 - inset), z))


def vent(u: Unit, name, w, h, slats, loc=(0.0, 0.0, 0.0)):
    """Louvre in the local XY plane: dark recess with horizontal slats."""
    box(u, f"{name}_Bed", (w, h, 0.006), (loc[0], loc[1], loc[2] + 0.001), "recess", bevel=0.0)
    pitch = h / slats
    for i in range(slats):
        y = loc[1] - h * 0.5 + pitch * (i + 0.5)
        box(u, f"{name}_S{i}", (w * 0.96, pitch * 0.42, 0.014), (loc[0], y, loc[2] + 0.004), "frame", bevel=0.002,
            rot=(math.radians(-24.0), 0.0, 0.0))


def hazard(u: Unit, name, length, width, loc=(0.0, 0.0, 0.0), rot=(0.0, 0.0, 0.0)):
    """Yellow / black 45 degree warning strip in the local XY plane, along X."""
    with u.group(f"{name}_Hz", loc, rot):
        box(u, f"{name}_Base", (length, width, 0.004), (0.0, 0.0, 0.002), "hazard_black", bevel=0.0)
        step = width * 1.6
        count = int((length - width) / step)
        x0 = -(count * step) * 0.5
        for i in range(count):
            x = x0 + i * step
            pts = [(x, -width * 0.5), (x + step * 0.5, -width * 0.5), (x + step * 0.5 + width, width * 0.5), (x + width, width * 0.5)]
            prism(u, f"{name}_Y{i}", pts, 0.006, (0.0, 0.0, 0.0), "yellow")


def label(u: Unit, name, text, size, loc, rot=(0.0, 0.0, 0.0), mat="frame"):
    """Flat text decal lying in the local XY plane, centred on loc."""
    curve = bpy.data.curves.new(f"{u.name}_{name}_Txt", "FONT")
    curve.body = text
    curve.size = size
    curve.align_x = "CENTER"
    curve.align_y = "CENTER"
    curve.extrude = 0.0012
    obj = bpy.data.objects.new(f"{u.name}_{name}", curve)
    obj.location = Vector(loc)
    obj.rotation_euler = Euler(rot, "XYZ")
    cs.link_obj(obj, u.col)
    obj.data.materials.append(u.mats[mat])
    return u.add(obj)


def plaque(u: Unit, name, text, w, h, loc=(0.0, 0.0, 0.0), rot=(0.0, 0.0, 0.0)):
    """Bolted name plate in the local XY plane."""
    with u.group(f"{name}_Pq", loc, rot):
        box(u, name, (w, h, 0.012), (0.0, 0.0, 0.006), "ceramic_grey", bevel=0.003)
        label(u, f"{name}_T", text, h * 0.40, (0.0, 0.0, 0.0135))
        for sx in (-1, 1):
            bolt(u, f"{name}_B{sx}", h * 0.09, (sx * (w * 0.5 - h * 0.2), 0.0, 0.012))


def hose(u: Unit, name, pts, radius, mat="rubber", collar="orange"):
    """Cable / coolant line through the given points with a collar at both ends."""
    u.add(cs.add_heatpipe(f"{u.name}_{name}", pts, radius, mat=u.mats[mat], col=u.col))
    for tag, a, b in (("A", pts[0], pts[1]), ("B", pts[-1], pts[-2])):
        va, vb = Vector(a), Vector(b)
        tip = va + (vb - va).normalized() * radius * 2.2
        between(u, f"{name}_C{tag}", a, tuple(tip), radius * 1.45, collar)


def piston(u: Unit, name, p0, p1, radius):
    """Actuator: steel rod with an orange sleeve on the first half and dark knuckles."""
    a, b = Vector(p0), Vector(p1)
    mid = (a + b) * 0.5
    between(u, f"{name}_Rod", p0, p1, radius * 0.55, "steel")
    between(u, f"{name}_Sleeve", p0, tuple(mid), radius, "orange")
    for tag, p in (("A", p0), ("B", p1)):
        cyl(u, f"{name}_K{tag}", radius * 1.5, radius * 2.2, p, "frame", rot=(R90, 0.0, 0.0), verts=14)


def light_frame(u: Unit, name, w, h, t, loc, rot=(0.0, 0.0, 0.0), lw=None, lit="glow_yellow", always=False):
    """Rectangular light line lying in the local XY plane (4 bars)."""
    lw = lw or max(0.010, min(w, h) * 0.03)
    mat = lit if always else "line_off"
    kw = {} if always else {"lit": lit}
    with u.group(f"{name}_Line", loc, rot):
        box(u, f"{name}_Lt", (w, lw, t), (0.0, h * 0.5 - lw * 0.5, 0.0), mat, bevel=0.0, **kw)
        box(u, f"{name}_Lb", (w, lw, t), (0.0, -h * 0.5 + lw * 0.5, 0.0), mat, bevel=0.0, **kw)
        box(u, f"{name}_Ll", (lw, h - 2 * lw, t), (-w * 0.5 + lw * 0.5, 0.0, 0.0), mat, bevel=0.0, **kw)
        box(u, f"{name}_Lr", (lw, h - 2 * lw, t), (w * 0.5 - lw * 0.5, 0.0, 0.0), mat, bevel=0.0, **kw)


def window(u: Unit, name, w, h, loc=(0.0, 0.0, 0.0), lit="glow_yellow", always=False, part=None):
    """Glass pane with a dark bezel and an inset light line, in the local XY plane (+Z outward)."""
    box(u, f"{name}_Bezel", (w + 0.03, h + 0.03, 0.012), (loc[0], loc[1], loc[2] + 0.004), "frame", bevel=0.003)
    box(u, name, (w, h, 0.012), (loc[0], loc[1], loc[2] + 0.010), "glass", bevel=0.003, part=part)
    ins = min(w, h) * 0.13
    light_frame(u, name, w - 2 * ins, h - 2 * ins, 0.004, (loc[0], loc[1], loc[2] + 0.018), lit=lit, always=always)


def fan(u: Unit, name, r, loc, blades=9, depth=None, lit: str | None = "glow_yellow", part: str | None = None):
    """Upward-facing axial fan in a raised rim, with a hub light."""
    depth = depth or r * 0.30
    n0 = len(u.objs)
    made = cs.add_swept_axial_fan(f"{u.name}_{name}", r, r * 0.26, depth, blades, (loc[0], loc[1], loc[2] + depth * 0.5),
                                  u.mats["frame"], u.mats["fan"], u.mats["frame"], accent_mat=u.mats["line_off"], col=u.col)
    u.add(made)
    for obj in made:
        if lit and obj.type == "MESH" and obj.data.materials and obj.data.materials[0] == u.mats["line_off"]:
            u.swaps.append((obj, u.mats["line_off"], u.mats[lit]))
        if obj.name.endswith("_Blades"):
            # The blade mesh is built around `loc` in its parent's space: that is its axis.
            u.spins.append((obj, Vector((loc[0], loc[1], 0.0))))
    ring(u, f"{name}_Rim", r * 1.16, r * 1.07, depth * 0.5, (loc[0], loc[1], loc[2] + depth * 0.25), "ceramic_grey")
    for i in range(3):
        a = math.radians(30.0 + 120.0 * i)
        box(u, f"{name}_Guard{i}", (r * 2.1, r * 0.05, depth * 0.08), (loc[0], loc[1], loc[2] + depth * 1.02), "steel",
            bevel=0.002, rot=(0.0, 0.0, a))
    cyl(u, f"{name}_Boss", r * 0.20, depth * 0.12, (loc[0], loc[1], loc[2] + depth * 1.05), "frame", verts=20)
    if part is not None:
        u.parts.setdefault(part, []).extend(o for o in u.objs[n0:] if o.type == "MESH")


def post(u: Unit, name, r, h, loc):
    """Stacked corner post: collar, column, groove, cap, fastener."""
    x, y, z = loc
    cyl(u, f"{name}_Collar", r * 1.22, h * 0.22, (x, y, z + h * 0.11), "frame", bevel=0.008, verts=28)
    cyl(u, name, r, h * 1.04, (x, y, z + h * 0.52), "slate", bevel=0.008, verts=28)
    ring(u, f"{name}_Groove", r * 1.02, r * 0.9, h * 0.06, (x, y, z + h * 0.74), "recess")
    cyl(u, f"{name}_Cap", r * 0.74, 0.022, (x, y, z + h * 1.04 + 0.008), "slate_top", bevel=0.005, verts=24)
    bolt(u, f"{name}_Bolt", r * 0.26, (x, y, z + h * 1.04 + 0.019))


def plinth(u: Unit, name, w, d, h, z0=0.0, marks=True) -> float:
    """Foundation: skirt, louvred body, two-step inset deck, corner posts. Returns the deck z."""
    cut = min(w, d) * 0.085
    sk = h * 0.26
    octa(u, f"{name}_Skirt", w, d, sk, cut, (0.0, 0.0, z0 + sk * 0.5), "frame", bevel=0.01)
    bh = h - sk
    octa(u, f"{name}_Body", w - 0.04, d - 0.04, bh, cut * 0.92, (0.0, 0.0, z0 + sk + bh * 0.5), "slate", bevel=0.014)
    gh = bh * 0.56
    gz = z0 + sk + bh * 0.48
    for axis, sign in (("x", 1), ("x", -1), ("y", 1), ("y", -1)):
        length = d if axis == "x" else w
        edge = (w if axis == "x" else d) * 0.5 - 0.02
        face = Face(
            (sign * edge, 0.0, gz) if axis == "x" else (0.0, sign * edge, gz),
            FACE_ROT[("e" if sign > 0 else "w") if axis == "x" else ("n" if sign > 0 else "s")],
            length, gh,
        )
        with u.on(face, f"{name}_F{axis}{sign}"):
            vent(u, f"{name}_V{axis}{sign}", length * 0.44, gh, 5)
            for sx in (-1, 1):
                box(u, f"{name}_Hatch{axis}{sign}{sx}", (length * 0.11, gh * 0.9, 0.008), (sx * length * 0.33, 0.0, 0.004),
                    "slate_top", bevel=0.003)
                bolt(u, f"{name}_HB{axis}{sign}{sx}", 0.009, (sx * length * 0.33, gh * 0.25, 0.008))
                box(u, f"{name}_Cap{axis}{sign}{sx}", (0.022, gh * 1.06, 0.016), (sx * length * 0.232, 0.0, 0.006), "frame", bevel=0.003)
    m = min(w, d)
    d1 = 0.016
    octa(u, f"{name}_Deck", w - m * 0.11, d - m * 0.11, d1, cut * 0.7, (0.0, 0.0, z0 + h + d1 * 0.5 - 0.002), "slate_top", bevel=0.006)
    d2 = 0.010
    zd = z0 + h + d1 - 0.002
    octa(u, f"{name}_Deck2", w - m * 0.30, d - m * 0.30, d2, cut * 0.45, (0.0, 0.0, zd + d2 * 0.5), "slate", bevel=0.004)
    if marks:
        mx, my = (w - m * 0.11) * 0.5 - m * 0.05, (d - m * 0.11) * 0.5 - m * 0.05
        for sx in (-1, 1):
            for sy in (-1, 1):
                tag = f"{name}_M{'e' if sx > 0 else 'w'}{'n' if sy > 0 else 's'}"
                box(u, f"{tag}a", (m * 0.07, 0.012, 0.003), (sx * (mx - m * 0.035), sy * my, zd + 0.001), "yellow", bevel=0.0)
                box(u, f"{tag}b", (0.012, m * 0.07, 0.003), (sx * mx, sy * (my - m * 0.035), zd + 0.001), "yellow", bevel=0.0)
                bolt(u, f"{tag}c", 0.011, (sx * (mx - m * 0.10), sy * (my - m * 0.10), zd))
    pr = cut * 0.56
    for sx in (-1, 1):
        for sy in (-1, 1):
            post(u, f"{name}_P{'e' if sx > 0 else 'w'}{'n' if sy > 0 else 's'}", pr, h,
                 (sx * (w * 0.5 - cut * 0.5), sy * (d * 0.5 - cut * 0.5), z0))
    return zd + d2


def clad_box(u: Unit, name, size, loc, faces="tsnew", core="frame", skin="ceramic", gap=0.03, t=0.022, cut=0.0,
             fasten=True) -> dict[str, Face]:
    """Dark structural core clad with armour panels on the listed faces (t top, s n e w sides).

    `loc` is the centre of the outer envelope. Returns the clad faces for further dressing.
    """
    sx, sy, sz = size
    x, y, z = loc
    box(u, f"{name}_Core", (sx - 2 * t, sy - 2 * t, sz - t), (x, y, z - t * 0.5), core, bevel=0.01)
    spec = {
        "t": ((x, y, z + sz * 0.5), sx - 2 * gap, sy - 2 * gap),
        "s": ((x, y - sy * 0.5, z + gap * 0.25), sx - 2 * gap, sz - 1.5 * gap),
        "n": ((x, y + sy * 0.5, z + gap * 0.25), sx - 2 * gap, sz - 1.5 * gap),
        "e": ((x + sx * 0.5, y, z + gap * 0.25), sy - 2 * gap, sz - 1.5 * gap),
        "w": ((x - sx * 0.5, y, z + gap * 0.25), sy - 2 * gap, sz - 1.5 * gap),
    }
    out: dict[str, Face] = {}
    for f in faces:
        origin, w, h = spec[f]
        face = Face(origin, FACE_ROT[f], w, h)
        with u.on(face, f"{name}_{f}"):
            if cut > 0.0:
                octa(u, f"{name}_{f}_Skin", w, h, t, cut, (0.0, 0.0, -t * 0.5), skin, bevel=0.006)
            else:
                box(u, f"{name}_{f}_Skin", (w, h, t), (0.0, 0.0, -t * 0.5), skin, bevel=0.006)
            if fasten:
                bolts(u, f"{name}_{f}_B", w, h, 0.0, r=0.012, inset=max(0.035, cut * 0.9))
        out[f] = face
    return out


def belt(u: Unit, name, p0, p1, width, z, arrows=2):
    """Orange light belt from p0 to p1 (XY) in a channel between two rails, arrows pointing to p1."""
    dx, dy = p1[0] - p0[0], p1[1] - p0[1]
    length = math.hypot(dx, dy)
    ang = math.atan2(dy, dx)
    mid = ((p0[0] + p1[0]) * 0.5, (p0[1] + p1[1]) * 0.5, z)
    with u.group(f"{name}_Belt", mid, (0.0, 0.0, ang)):
        box(u, f"{name}_Bed", (length, width + 0.07, 0.008), (0.0, 0.0, 0.004), "recess", bevel=0.0)
        box(u, name, (length, width, 0.010), (0.0, 0.0, 0.012), "belt", bevel=0.0)
        for sign in (-1, 1):
            box(u, f"{name}_E{sign}", (length, 0.014, 0.014), (0.0, sign * width * 0.5, 0.014), "belt_edge", bevel=0.0)
            box(u, f"{name}_Rail{sign}", (length, 0.026, 0.034), (0.0, sign * (width * 0.5 + 0.045), 0.017), "frame", bevel=0.006)
        n_ties = max(2, int(length / 0.22))
        for i in range(n_ties):
            x = -length * 0.5 + length * (i + 0.5) / n_ties
            for sign in (-1, 1):
                bolt(u, f"{name}_T{i}{sign}", 0.008, (x, sign * (width * 0.5 + 0.045), 0.034))
        for k in range(arrows):
            x = -length * 0.5 + length * (k + 0.5) / arrows
            arrow(u, f"{name}_A{k}", width * 0.36, (x, 0.0, 0.020), 0.0)


# ---------------------------------------------------------------------------
# Units
# ---------------------------------------------------------------------------


def build_core_node(mats, col, loc, yaw_deg=0.0, scale=1.0, name="core") -> Unit:
    """Routing node at the centre of a deck: slate block, cream X on top, lit glass on all four sides."""
    u = Unit(name, col, mats)
    s, h = 1.0, 0.60
    cut = 0.11
    octa(u, "Skirt", s * 1.06, s * 1.06, 0.07, cut, (0.0, 0.0, 0.035), "frame", bevel=0.01)
    octa(u, "Body", s, s, h, cut, (0.0, 0.0, h * 0.5), "slate", bevel=0.014)
    octa(u, "Top", s * 0.92, s * 0.92, 0.028, cut * 0.8, (0.0, 0.0, h + 0.012), "slate_top", bevel=0.008)
    zt = h + 0.026
    ring(u, "TopRing", s * 0.37, s * 0.335, 0.016, (0.0, 0.0, zt + 0.006), "frame")
    cyl(u, "TopWell", s * 0.335, 0.006, (0.0, 0.0, zt + 0.002), "recess", bevel=0.0)
    for k in range(4):
        a = math.radians(45.0 + 90.0 * k)
        r = s * 0.185
        box(u, f"X{k}", (s * 0.21, s * 0.09, 0.010), (r * math.cos(a), r * math.sin(a), zt + 0.008), "glow_yellow",
            bevel=0.0, rot=(0.0, 0.0, a))
    cyl(u, "Eye", s * 0.065, 0.022, (0.0, 0.0, zt + 0.011), "frame", bevel=0.004)
    for k in range(8):
        a = math.radians(22.5 + 45.0 * k)
        bolt(u, f"RingBolt{k}", 0.013, (s * 0.415 * math.cos(a), s * 0.415 * math.sin(a), zt))
    half = s * 0.5
    for f in "snew":
        face = Face({"s": (0.0, -half, h * 0.5), "n": (0.0, half, h * 0.5), "e": (half, 0.0, h * 0.5), "w": (-half, 0.0, h * 0.5)}[f],
                    FACE_ROT[f], s, h)
        with u.on(face, f"Side{f}"):
            window(u, f"G{f}", s * 0.66, h * 0.50, (0.0, 0.02, 0.0), always=True)
            box(u, f"Sill{f}", (s * 0.70, 0.03, 0.02), (0.0, -h * 0.34, 0.008), "frame", bevel=0.004)
    for sx in (-1, 1):
        for sy in (-1, 1):
            post(u, f"Post{sx}{sy}", 0.05, h * 0.98, (sx * (half - 0.04), sy * (half - 0.04), 0.0))
    return u.place(loc, yaw_deg, scale)


def build_cpu_unit(mats, col, loc, yaw_deg=0.0, scale=1.0, name="cpu", cores=(4, 2), hero=False) -> Unit:
    """Processing unit: socket with a steel retention frame, a ceramic lid ring around the die bay,
    three dies (CCD0 lights up), an orange retention lever, service lines."""
    u = Unit(name, col, mats)
    w = 1.9
    z = plinth(u, "Pl", w, w, 0.16)
    octa(u, "Board", 1.56, 1.56, 0.03, 0.14, (0.0, 0.0, z + 0.015), "pcb", bevel=0.004)
    zb = z + 0.03
    octa(u, "Socket", 1.30, 1.30, 0.07, 0.10, (0.0, 0.0, zb + 0.035), "frame", bevel=0.01, part="socket")
    zs = zb + 0.07
    # capacitors on the board, outside the socket
    smd = []
    for i in range(10):
        smd.append((-0.54 + 0.12 * i, 0.72, zb + 0.012))
        smd.append((-0.54 + 0.12 * i, -0.72, zb + 0.012))
    u.add(cs.add_smd_array(f"{name}_Smd", smd, (0.07, 0.035, 0.024), u.mats["ceramic_grey"], u.mats["steel"], col=col))
    # steel retention frame with hinge and latch
    for sy in (-1, 1):
        box(u, f"Ret{sy}", (1.02, 0.07, 0.03), (0.0, sy * 0.605, zs + 0.015), "steel", bevel=0.006)
    for sx in (-1, 1):
        box(u, f"RetSide{sx}", (0.07, 0.94, 0.03), (sx * 0.605, 0.0, zs + 0.015), "steel", bevel=0.006)
        box(u, f"Hinge{sx}", (0.10, 0.09, 0.07), (sx * 0.40, 0.66, zs + 0.035), "frame", bevel=0.008)
    between(u, "HingePin", (-0.48, 0.66, zs + 0.045), (0.48, 0.66, zs + 0.045), 0.014, "steel")
    # retention lever: steel rod, orange grip, pivot and hook
    between(u, "LeverRod", (0.75, 0.56, zs + 0.03), (0.75, -0.50, zs + 0.03), 0.016, "steel")
    between(u, "LeverGrip", (0.75, -0.50, zs + 0.03), (0.75, -0.80, zs + 0.03), 0.032, "orange")
    box(u, "LeverPivot", (0.09, 0.10, 0.07), (0.72, 0.60, zs + 0.03), "frame", bevel=0.01)
    box(u, "LeverHook", (0.08, 0.06, 0.05), (0.70, -0.34, zs + 0.025), "frame", bevel=0.008)
    # ceramic lid ring: four bars and four cut corner blocks around the bay
    lid_h = 0.11
    zl = zs + lid_h * 0.5
    for sy in (-1, 1):
        box(u, f"Lid{'N' if sy > 0 else 'S'}", (0.70, 0.17, lid_h), (0.0, sy * 0.445, zl), "ceramic", bevel=0.018)
    for sx in (-1, 1):
        box(u, f"Lid{'E' if sx > 0 else 'W'}", (0.17, 0.70, lid_h), (sx * 0.445, 0.0, zl), "ceramic", bevel=0.018)
        for sy in (-1, 1):
            octa(u, f"LidC{sx}{sy}", 0.19, 0.19, lid_h * 0.82, 0.055, (sx * 0.445, sy * 0.445, zs + lid_h * 0.41), "ceramic_grey", bevel=0.01)
            bolt(u, f"LidCB{sx}{sy}", 0.022, (sx * 0.445, sy * 0.445, zs + lid_h * 0.82))
    top = zs + lid_h
    for x in (-0.18, 0.18):
        seam(u, f"LidSeamN{x}", (0.004, 0.172, 0.003), (x, 0.445, top + 0.001))
    seam(u, "LidSeamS", (0.004, 0.172, 0.003), (-0.075, -0.445, top + 0.001))
    for sx in (-1, 1):
        for y in (-0.18, 0.18):
            seam(u, f"LidSeamV{sx}{y}", (0.172, 0.004, 0.003), (sx * 0.445, y, top + 0.001))
        bolt(u, f"LidB{sx}", 0.014, (sx * 0.445, 0.0, top))
    box(u, "Band", (0.26, 0.172, 0.005), (-0.21, -0.445, top + 0.002), "yellow", bevel=0.0)
    label(u, "Tag", "CPU-01", 0.058, (0.14, -0.445, top + 0.002))
    arrow(u, "Pin1", 0.07, (-0.445, 0.445, zs + lid_h * 0.82 + 0.03), 135.0, mat="yellow")
    # die bay
    for sy in (-1, 1):
        box(u, f"Lip{sy}", (0.72, 0.018, 0.05), (0.0, sy * 0.352, zs + 0.025), "frame", bevel=0.003)
    for sx in (-1, 1):
        box(u, f"LipV{sx}", (0.018, 0.72, 0.05), (sx * 0.352, 0.0, zs + 0.025), "frame", bevel=0.003)
    box(u, "Substrate", (0.69, 0.69, 0.02), (0.0, 0.0, zs + 0.010), "glass", bevel=0.003)
    zd = zs + 0.02
    dies = (("Ccd0", "ccd0", -0.165, 0.125, 0.29, 0.25, "glow_hot"), ("Ccd1", "ccd1", 0.165, 0.125, 0.29, 0.25, None),
            ("Iod", "iod", 0.0, -0.185, 0.44, 0.19, None))
    for dn, part, dx, dy, dw, dh, lit in dies:
        box(u, f"{dn}_Fill", (dw + 0.03, dh + 0.03, 0.010), (dx, dy, zd + 0.005), "frame", bevel=0.003)
        kw = {"lit": lit} if lit else {}
        box(u, dn, (dw, dh, 0.034), (dx, dy, zd + 0.010 + 0.017), "die", bevel=0.005, part=part, **kw)
    cx, cy = cores
    for dn, dx in (("Ccd0", -0.165), ("Ccd1", 0.165)):
        for i in range(1, cx):
            seam(u, f"{dn}_Sx{i}", (0.003, 0.25, 0.002), (dx - 0.145 + 0.29 * i / cx, 0.125, zd + 0.045))
        for j in range(1, cy):
            seam(u, f"{dn}_Sy{j}", (0.29, 0.003, 0.002), (dx, 0.125 - 0.125 + 0.25 * j / cy, zd + 0.045))
    bay_smd = [(-0.29, -0.07 - 0.06 * i, zd + 0.008) for i in range(4)] + [(0.29, -0.07 - 0.06 * i, zd + 0.008) for i in range(4)]
    u.add(cs.add_smd_array(f"{name}_BaySmd", bay_smd, (0.04, 0.022, 0.016), u.mats["ceramic_grey"], u.mats["steel"], col=col))
    light_frame(u, "Bay", 0.67, 0.67, 0.004, (0.0, 0.0, zd + 0.003), lw=0.012)
    # deck dressing
    for i in range(3):
        y = -0.36 + 0.36 * i
        box(u, f"Conduit{i}", (0.09, 0.30, 0.035), (-0.86, y, z + 0.017), "ceramic_grey", bevel=0.008)
        cyl(u, f"ConduitCap{i}", 0.02, 0.02, (-0.86, y, z + 0.045), "orange", verts=12)
    hose(u, "Feed", [(-0.86, 0.60, z + 0.03), (-0.86, 0.74, z + 0.05), (-0.74, 0.80, zb + 0.03), (-0.56, 0.80, zb + 0.03)], 0.02)
    hazard(u, "Haz", 0.50, 0.035, (0.86, 0.0, z + 0.001), rot=(0.0, 0.0, R90))
    plaque(u, "Plate", "PROCESSING UNIT", 0.44, 0.07, (0.0, -0.86, z))
    box(u, "Led", (0.10, 0.025, 0.012), (-0.56, -0.86, z + 0.006), "line_off", bevel=0.0, lit="glow_yellow")
    if hero:
        for sx in (-1, 1):
            for sy in (-1, 1):
                made = cs.add_torx_screw(f"{name}_Stand{sx}{sy}", 0.045, (sx * 0.68, sy * 0.68, zb + 0.01),
                                         mat=u.mats["steel"], dark_mat=u.mats["recess"], col=col)
                u.add(made)
    u.zs, u.zd = zs, zd
    return u.place(loc, yaw_deg, scale)


def build_gpu_unit(mats, col, loc, yaw_deg=0.0, scale=1.0, name="gpu", hero=False) -> Unit:
    """Render unit: backplate and fin stack under a clad shroud with two fans, sloped end caps,
    a lit glass flank, heat pipes, an orange power head and a steel I/O plate."""
    u = Unit(name, col, mats)
    w, d = 2.30, 1.50
    z = plinth(u, "Pl", w, d, 0.16)
    box(u, "Back", (2.04, 1.08, 0.045), (0.0, 0.0, z + 0.0225), "frame", bevel=0.01, part="pcie")
    box(u, "Pcb", (1.96, 1.00, 0.02), (0.0, 0.0, z + 0.055), "pcb", bevel=0.003)
    zs = z + 0.065
    fin_h = 0.13
    u.add(cs.add_finstack(f"{name}_Fins", 44, 1.74, 0.010, 0.96, fin_h, (0.0, 0.0, zs + fin_h * 0.5), u.mats["steel"], col=col))
    zc = zs + fin_h
    sh = 0.19
    box(u, "Core", (1.90, 1.00, sh), (0.0, 0.0, zc + sh * 0.5), "frame", bevel=0.012)
    top = zc + sh
    t = 0.026
    for tag, x in (("L", -0.52), ("R", 0.52)):
        octa(u, f"Top{tag}", 0.86, 0.94, t, 0.09, (x, 0.0, top + t * 0.5), "ceramic", bevel=0.008)
        for sx in (-1, 1):
            for sy in (-1, 1):
                bolt(u, f"TopB{tag}{sx}{sy}", 0.013, (x + sx * 0.36, sy * 0.40, top + t))
        fan(u, f"Fan{tag}", 0.29, (x, 0.0, top + t), blades=9, depth=0.085, part="fan_left" if x < 0 else "fan_right")
    box(u, "Spine", (0.14, 1.02, t + 0.02), (0.0, 0.0, top + (t + 0.02) * 0.5), "frame", bevel=0.008, part="die")
    box(u, "Band", (0.142, 0.80, 0.006), (0.0, 0.0, top + t + 0.022), "yellow", bevel=0.0)
    for sy in (-1, 1):
        bolt(u, f"SpineB{sy}", 0.016, (0.0, sy * 0.455, top + t + 0.02))
    # sloped ceramic end caps
    for sign in (-1, 1):
        x0 = sign * 0.95
        pts = [(0.0, 0.0), (0.15, 0.0), (0.02, sh + t - 0.01), (0.0, sh + t - 0.01)]
        if sign < 0:
            pts = [(-px, pz) for px, pz in reversed(pts)]
        profile(u, f"End{sign}", pts, 0.90, (x0, 0.0, zc), "ceramic", bevel=0.008)
        for k in range(3):
            seam(u, f"EndSlot{sign}{k}", (0.004, 0.50, 0.05), (sign * (1.03 + 0.022 * k), 0.0, zc + 0.10 - 0.035 * k))
    # flanks: lit glass on the south side, louvres on the north side
    south = Face((0.0, -0.50, zc + sh * 0.5), FACE_ROT["s"], 1.90, sh)
    with u.on(south, "South"):
        window(u, "Flank", 1.56, sh * 0.56, (0.0, 0.0, 0.0), part="vram")
        for sx in (-1, 1):
            bolt(u, f"FlankB{sx}", 0.012, (sx * 0.88, 0.0, 0.0))
    north = Face((0.0, 0.50, zc + sh * 0.5), FACE_ROT["n"], 1.90, sh)
    with u.on(north, "North"):
        vent(u, "NVent", 1.50, sh * 0.6, 4)
    # heat pipes leaving the fin stack on the north side and diving into the shroud
    for k in range(3):
        x = -0.50 + 0.50 * k
        hose(u, f"Pipe{k}", [(x, 0.44, zs + 0.07), (x, 0.60, zs + 0.07), (x, 0.60, zc + 0.10), (x, 0.50, zc + 0.10)], 0.022,
             mat="steel", collar="frame")
    # power head on the east end
    box(u, "Power", (0.20, 0.36, 0.13), (1.02, 0.24, z + 0.045 + 0.065), "frame", bevel=0.01, part="power")
    box(u, "PowerLatch", (0.06, 0.16, 0.03), (1.02, 0.24, z + 0.19), "orange", bevel=0.006)
    for i in range(3):
        y = 0.13 + 0.11 * i
        hose(u, f"Lead{i}", [(1.10, y, z + 0.11), (1.20, y, z + 0.11), (1.24, y, z + 0.05), (1.24, y, z + 0.012)], 0.024)
    # I/O plate on the west end
    box(u, "Io", (0.03, 1.04, sh + fin_h + 0.08), (-1.06, 0.0, z + (sh + fin_h + 0.08) * 0.5 + 0.02), "steel", bevel=0.006, part="io")
    for k in range(3):
        box(u, f"IoPort{k}", (0.034, 0.17, 0.06), (-1.06, -0.30 + 0.30 * k, zc + 0.02), "recess", bevel=0.0)
    for sy in (-1, 1):
        cyl(u, f"IoScrew{sy}", 0.016, 0.036, (-1.06, sy * 0.46, zc + sh * 0.8), "frame", rot=(0.0, R90, 0.0), verts=12)
    # slot edge with contact fingers along the south foot
    box(u, "Edge", (1.30, 0.05, 0.045), (0.10, -0.565, z + 0.0225), "frame", bevel=0.006)
    for i in range(26):
        box(u, f"Finger{i}", (0.026, 0.054, 0.02), (-0.50 + 0.048 * i, -0.565, z + 0.04), "steel", bevel=0.0)
    label(u, "Tag", "GPU-02", 0.06, (0.52, -0.40, top + t + 0.001))
    plaque(u, "Plate", "RENDER UNIT", 0.36, 0.065, (-0.60, -0.67, z))
    hazard(u, "Haz", 0.36, 0.03, (0.72, -0.67, z + 0.001))
    u.z, u.zs, u.top = z, zc, top + t
    return u.place(loc, yaw_deg, scale)


def build_disk_unit(mats, col, loc, yaw_deg=0.0, scale=1.0, name="disk", trays=4) -> Unit:
    """Storage unit: clad cabinet on braced struts, a glass bay with drive trays, top vent and handle."""
    u = Unit(name, col, mats)
    w = 1.70
    z = plinth(u, "Pl", w, w, 0.16)
    for sx in (-1, 1):
        for sy in (-1, 1):
            box(u, f"Foot{sx}{sy}", (0.18, 0.18, 0.03), (sx * 0.38, sy * 0.38, z + 0.015), "frame", bevel=0.008)
            cyl(u, f"Strut{sx}{sy}", 0.04, 0.12, (sx * 0.38, sy * 0.38, z + 0.09), "steel", verts=16)
    for sx in (-1, 1):
        between(u, f"Brace{sx}", (sx * 0.38, -0.38, z + 0.04), (sx * 0.10, -0.38, z + 0.14), 0.014, "steel")
    zc = z + 0.14
    ch = 0.84
    box(u, "Stripe", (0.99, 0.99, 0.035), (0.0, 0.0, zc + 0.03), "orange", bevel=0.004)
    faces = clad_box(u, "Cab", (1.00, 1.00, ch), (0.0, 0.0, zc + ch * 0.5 + 0.03), cut=0.045)
    with u.on(faces["s"], "Front"):
        fw, fh = faces["s"].w, faces["s"].h
        window(u, "Bay", fw * 0.62, fh * 0.66, (-fw * 0.10, -fh * 0.04, 0.0))
        th = fh * 0.66 * 0.74 / trays
        for k in range(trays):
            y = -fh * 0.04 - fh * 0.66 * 0.37 + th * (k + 0.5)
            box(u, f"Tray{k}", (fw * 0.50, th * 0.72, 0.012), (-fw * 0.12, y, 0.022), "ceramic_grey", bevel=0.003)
            box(u, f"TrayGrip{k}", (fw * 0.16, th * 0.20, 0.008), (-fw * 0.18, y, 0.030), "recess", bevel=0.0)
            box(u, f"TrayLed{k}", (fw * 0.045, th * 0.28, 0.006), (fw * 0.09, y, 0.030), "line_off", bevel=0.0, lit="glow_yellow", part="blades")
        box(u, "DoorBar", (0.03, fh * 0.50, 0.03), (fw * 0.36, -fh * 0.04, 0.015), "frame", bevel=0.008)
        for sy in (-1, 1):
            cyl(u, f"Hinge{sy}", 0.018, 0.10, (-fw * 0.46, sy * fh * 0.26, 0.012), "steel", rot=(R90, 0.0, 0.0), verts=12)
        label(u, "Tag", "SSD-03", 0.055, (fw * 0.24, fh * 0.40, 0.002))
    with u.on(faces["e"], "East"):
        ew, eh = faces["e"].w, faces["e"].h
        vent(u, "EVent", ew * 0.56, eh * 0.30, 5, (ew * 0.08, eh * 0.20, 0.0))
        box(u, "Band", (0.07, eh * 0.96, 0.004), (-ew * 0.40, 0.0, 0.002), "yellow", bevel=0.0)
        plaque(u, "Plate", "STORAGE", 0.30, 0.06, (ew * 0.08, -eh * 0.28, 0.0))
    with u.on(faces["w"], "West"):
        vent(u, "WVent", faces["w"].w * 0.56, faces["w"].h * 0.30, 5, (0.0, faces["w"].h * 0.20, 0.0))
    with u.on(faces["t"], "Top"):
        vent(u, "TVent", 0.44, 0.44, 6, (0.10, 0.10, 0.0))
        for sx in (-1, 1):
            cyl(u, f"HandlePost{sx}", 0.02, 0.07, (-0.30, sx * 0.20, 0.035), "frame", verts=12)
        between(u, "Handle", (-0.30, -0.20, 0.07), (-0.30, 0.20, 0.07), 0.02, "frame")
    hose(u, "Trunk", [(0.20, 0.50, zc + 0.30), (0.20, 0.62, zc + 0.30), (0.20, 0.66, z + 0.06), (0.20, 0.66, z + 0.012)], 0.03)
    return u.place(loc, yaw_deg, scale)


def build_thermal_unit(mats, col, loc, yaw_deg=0.0, scale=1.0, name="thermal") -> Unit:
    """Cooling unit: ribbed black drum with a fan on top, held between two clad pylons by orange
    actuators, with coolant lines."""
    u = Unit(name, col, mats)
    w = 1.70
    z = plinth(u, "Pl", w, w, 0.16)
    cyl(u, "Seat", 0.62, 0.05, (0.0, 0.0, z + 0.025), "frame", bevel=0.01, verts=56)
    for k in range(8):
        a = math.radians(22.5 + 45.0 * k)
        bolt(u, f"SeatBolt{k}", 0.016, (0.575 * math.cos(a), 0.575 * math.sin(a), z + 0.05))
    zb = z + 0.05
    dh = 0.52
    cyl(u, "Drum", 0.48, dh, (0.0, 0.0, zb + dh * 0.5), "fan", bevel=0.014, verts=64)
    for k in range(32):
        a = 2.0 * math.pi * k / 32
        box(u, f"Rib{k}", (0.045, 0.014, dh * 0.62), (0.492 * math.cos(a), 0.492 * math.sin(a), zb + dh * 0.56), "frame",
            bevel=0.002, rot=(0.0, 0.0, a))
    ring(u, "Band", 0.505, 0.47, 0.08, (0.0, 0.0, zb + 0.07), "yellow")
    ring(u, "Glow", 0.50, 0.47, 0.018, (0.0, 0.0, zb + dh * 0.20), "line_off", lit="glow_yellow")
    ring(u, "Crown", 0.51, 0.44, 0.03, (0.0, 0.0, zb + dh + 0.005), "ceramic_grey")
    fan(u, "Fan", 0.39, (0.0, 0.0, zb + dh), blades=9, depth=0.11)
    for sign in (-1, 1):
        ph = dh + 0.10
        faces = clad_box(u, f"Pylon{sign}", (0.20, 0.72, ph), (sign * 0.70, 0.0, z + ph * 0.5), faces="tsn" + ("e" if sign > 0 else "w"),
                         gap=0.022, t=0.02, fasten=False)
        outer = faces["e" if sign > 0 else "w"]
        with u.on(outer, f"PylonFace{sign}"):
            vent(u, f"PVent{sign}", outer.w * 0.5, outer.h * 0.22, 3, (0.0, outer.h * 0.22, 0.0))
            bolts(u, f"PB{sign}", outer.w, outer.h, 0.0, r=0.012, inset=0.045)
            box(u, f"PMark{sign}", (outer.w * 0.5, 0.03, 0.004), (0.0, -outer.h * 0.30, 0.002), "yellow", bevel=0.0)
        for sy in (-1, 1):
            piston(u, f"Act{sign}{sy}", (sign * 0.60, sy * 0.30, z + ph * 0.70), (sign * 0.44, sy * 0.24, zb + dh * 0.86), 0.026)
    hose(u, "CoolA", [(0.0, 0.47, zb + dh * 0.42), (0.0, 0.64, zb + dh * 0.42), (0.30, 0.70, zb + dh * 0.42), (0.60, 0.40, zb + dh * 0.30)], 0.026)
    hose(u, "CoolB", [(0.0, -0.47, zb + dh * 0.42), (0.0, -0.64, zb + dh * 0.42), (-0.30, -0.70, zb + dh * 0.42), (-0.60, -0.40, zb + dh * 0.30)], 0.026)
    plaque(u, "Plate", "COOLING", 0.30, 0.06, (0.0, -0.76, z))
    label(u, "Tag", "FAN-04", 0.05, (0.42, -0.76, z + 0.002))
    return u.place(loc, yaw_deg, scale)


def build_mem_unit(mats, col, loc, yaw_deg=0.0, scale=1.0, name="mem", sticks=4) -> Unit:
    """Memory unit: a slotted rack of sticks (board, ceramic spreaders, glass spine) with orange latches."""
    u = Unit(name, col, mats)
    w, d = 1.90, 1.60
    z = plinth(u, "Pl", w, d, 0.16)
    box(u, "Rack", (1.58, 1.18, 0.07), (0.0, 0.0, z + 0.035), "frame", bevel=0.012)
    zs = z + 0.07
    pitch = 1.0 / sticks
    for i in range(sticks):
        y = -0.5 + pitch * (i + 0.5)
        box(u, f"Slot{i}", (1.44, 0.05, 0.05), (0.0, y, zs + 0.025), "recess", bevel=0.004)
        box(u, f"Pcb{i}", (1.34, 0.022, 0.44), (0.0, y, zs + 0.25), "pcb", bevel=0.002)
        for side in (-1, 1):
            pts = [(-0.64, 0.0), (0.64, 0.0), (0.64, 0.30), (0.56, 0.36), (-0.56, 0.36), (-0.64, 0.30)]
            prism(u, f"Shell{i}{side}", pts, 0.026, (0.0, y + side * 0.024 + 0.013, zs + 0.08), "ceramic", rot=(R90, 0.0, 0.0), bevel=0.006)
        box(u, f"Spine{i}", (1.10, 0.07, 0.05), (0.0, y, zs + 0.465), "glass", bevel=0.006)
        box(u, f"Line{i}", (1.00, 0.02, 0.006), (0.0, y, zs + 0.492), "line_off", bevel=0.0, lit="glow_yellow")
        for sx in (-1, 1):
            box(u, f"Latch{i}{sx}", (0.06, 0.10, 0.18), (sx * 0.72, y, zs + 0.11), "orange", bevel=0.01, rot=(0.0, math.radians(sx * 8.0), 0.0))
            bolt(u, f"LatchPin{i}{sx}", 0.012, (sx * 0.72, y, zs + 0.035))
        for k in range(6):
            box(u, f"Chip{i}{k}", (0.12, 0.004, 0.10), (-0.50 + 0.20 * k, y - 0.039, zs + 0.22), "recess", bevel=0.0)
    box(u, "Band", (0.24, 0.004, 0.24), (-0.40, -0.5 + pitch * 0.5 - 0.041, zs + 0.22), "yellow", bevel=0.0)
    smd = [(-0.66 + 0.12 * i, 0.70, z + 0.012) for i in range(12)]
    u.add(cs.add_smd_array(f"{name}_Smd", smd, (0.06, 0.03, 0.022), u.mats["ceramic_grey"], u.mats["steel"], col=col))
    plaque(u, "Plate", "MEMORY", 0.28, 0.06, (0.0, -0.70, z))
    label(u, "Tag", "RAM-05", 0.05, (0.40, -0.70, z + 0.002))
    return u.place(loc, yaw_deg, scale)


def build_net_unit(mats, col, loc, yaw_deg=0.0, scale=1.0, name="net") -> Unit:
    """Network unit: relay mast with a ring head and fins, braced on a seat, fed from a small clad cabinet."""
    u = Unit(name, col, mats)
    w = 1.60
    z = plinth(u, "Pl", w, w, 0.16)
    cyl(u, "Seat", 0.30, 0.06, (0.10, 0.10, z + 0.03), "frame", bevel=0.01)
    for k in range(6):
        a = math.radians(60.0 * k)
        bolt(u, f"SeatBolt{k}", 0.014, (0.10 + 0.25 * math.cos(a), 0.10 + 0.25 * math.sin(a), z + 0.06))
    mh = 1.20
    mx, my = 0.10, 0.10
    for i in range(4):
        a = math.radians(45.0 + 90.0 * i)
        pts = [(0.07, 0.0), (0.26, 0.0), (0.26, 0.04), (0.07, 0.30)]
        with u.group(f"Gus{i}", (mx, my, z + 0.06), (0.0, 0.0, a)):
            profile(u, f"Gusset{i}", pts, 0.035, (0.0, 0.0, 0.0), "ceramic_grey", bevel=0.006)
    octa(u, "Mast", 0.15, 0.15, mh, 0.035, (mx, my, z + 0.06 + mh * 0.5), "ceramic", bevel=0.01)
    box(u, "MastSpine", (0.04, 0.156, mh * 0.82), (mx, my, z + 0.06 + mh * 0.5), "frame", bevel=0.004)
    box(u, "Band", (0.156, 0.156, 0.09), (mx, my, z + 0.06 + mh * 0.30), "yellow", bevel=0.003)
    for k in range(3):
        ring(u, f"Clamp{k}", 0.115, 0.095, 0.03, (mx, my, z + 0.06 + mh * (0.50 + 0.15 * k)), "steel")
    zt = z + 0.06 + mh
    octa(u, "Head", 0.26, 0.26, 0.13, 0.05, (mx, my, zt + 0.065), "ceramic_grey", bevel=0.012)
    ring(u, "Dish", 0.31, 0.275, 0.03, (mx, my, zt + 0.10), "frame")
    ring(u, "DishLine", 0.272, 0.25, 0.012, (mx, my, zt + 0.10), "line_off", lit="glow_yellow")
    for i in range(4):
        a = math.radians(90.0 * i)
        box(u, f"Spoke{i}", (0.16, 0.016, 0.016), (mx + 0.19 * math.cos(a), my + 0.19 * math.sin(a), zt + 0.10), "steel",
            bevel=0.003, rot=(0.0, 0.0, a))
        b = math.radians(45.0 + 90.0 * i)
        box(u, f"Fin{i}", (0.18, 0.018, 0.10), (mx + 0.19 * math.cos(b), my + 0.19 * math.sin(b), zt + 0.20), "steel",
            bevel=0.004, rot=(0.0, 0.0, b))
    cyl(u, "Tip", 0.016, 0.24, (mx, my, zt + 0.25), "steel", verts=10)
    box(u, "TipLed", (0.036, 0.036, 0.036), (mx, my, zt + 0.385), "line_off", bevel=0.004, lit="glow_yellow")
    faces = clad_box(u, "Cab", (0.40, 0.34, 0.30), (-0.42, -0.40, z + 0.15), gap=0.02, t=0.018, cut=0.03, fasten=False)
    with u.on(faces["s"], "CabFront"):
        vent(u, "CabVent", faces["s"].w * 0.6, faces["s"].h * 0.34, 3, (0.0, faces["s"].h * 0.16, 0.0))
        box(u, "CabLed", (0.06, 0.02, 0.006), (0.0, -faces["s"].h * 0.26, 0.003), "line_off", bevel=0.0, lit="glow_yellow")
    hose(u, "Feed", [(-0.24, -0.34, z + 0.20), (-0.12, -0.30, z + 0.20), (0.02, -0.12, z + 0.12), (0.04, 0.0, z + 0.10)], 0.022)
    hose(u, "Riser", [(mx - 0.09, my, z + 0.10), (mx - 0.10, my, z + 0.30), (mx - 0.10, my, zt - 0.10), (mx - 0.09, my, zt + 0.02)], 0.014)
    plaque(u, "Plate", "RELAY", 0.26, 0.055, (0.30, -0.66, z))
    label(u, "Tag", "NET-06", 0.045, (-0.30, -0.66, z + 0.002))
    return u.place(loc, yaw_deg, scale)


def build_pwr_unit(mats, col, loc, yaw_deg=0.0, scale=1.0, name="pwr") -> Unit:
    """Power unit: clad supply block with a top fan, a lit gauge window, a handle and three orange cable heads."""
    u = Unit(name, col, mats)
    w = 1.80
    z = plinth(u, "Pl", w, w, 0.16)
    box(u, "Skid", (1.32, 1.12, 0.05), (0.0, 0.0, z + 0.025), "frame", bevel=0.01)
    for sx in (-1, 1):
        box(u, f"Runner{sx}", (0.10, 1.20, 0.07), (sx * 0.52, 0.0, z + 0.035), "steel", bevel=0.01)
    zs = z + 0.05
    bh = 0.58
    faces = clad_box(u, "Block", (1.20, 1.00, bh), (0.0, 0.0, zs + bh * 0.5), cut=0.05)
    with u.on(faces["t"], "Top"):
        cyl(u, "Well", 0.335, 0.008, (-0.14, 0.0, 0.002), "recess", bevel=0.0)
        fan(u, "Fan", 0.29, (-0.14, 0.0, 0.0), blades=7, depth=0.08)
        box(u, "Band", (0.13, faces["t"].h, 0.004), (0.40, 0.0, 0.002), "yellow", bevel=0.0)
        for sy in (-1, 1):
            cyl(u, f"HandlePost{sy}", 0.018, 0.06, (0.40, sy * 0.22, 0.03), "frame", verts=12)
        between(u, "Handle", (0.40, -0.22, 0.06), (0.40, 0.22, 0.06), 0.018, "frame")
    with u.on(faces["s"], "Front"):
        fw, fh = faces["s"].w, faces["s"].h
        window(u, "Gauge", fw * 0.56, fh * 0.44, (-fw * 0.14, fh * 0.08, 0.0))
        for k in range(5):
            box(u, f"Bar{k}", (fw * 0.07, fh * (0.10 + 0.05 * k), 0.006), (-fw * 0.34 + fw * 0.10 * k, fh * 0.02 + fh * 0.025 * k, 0.019),
                "line_off", bevel=0.0, lit="glow_yellow")
        vent(u, "FVent", fw * 0.22, fh * 0.44, 5, (fw * 0.32, fh * 0.08, 0.0))
        label(u, "Tag", "PSU-07", 0.05, (-fw * 0.14, -fh * 0.32, 0.002))
    with u.on(faces["e"], "East"):
        ew, eh = faces["e"].w, faces["e"].h
        for i in range(3):
            x = -0.28 + 0.28 * i
            cyl(u, f"Socket{i}", 0.085, 0.03, (x, -eh * 0.10, 0.015), "frame", verts=20)
            cyl(u, f"Head{i}", 0.065, 0.10, (x, -eh * 0.10, 0.07), "orange", verts=18)
            hose(u, f"Lead{i}", [(x, -eh * 0.10, 0.10), (x, -eh * 0.10, 0.20), (x, -eh * 0.30, 0.26), (x, -eh * 0.52, 0.26)], 0.03, collar="frame")
    with u.on(faces["w"], "West"):
        vent(u, "WVent", faces["w"].w * 0.6, faces["w"].h * 0.4, 6, (0.0, 0.0, 0.0))
    plaque(u, "Plate", "POWER", 0.26, 0.06, (0.0, -0.76, z))
    hazard(u, "Haz", 0.40, 0.03, (0.52, -0.76, z + 0.001))
    return u.place(loc, yaw_deg, scale)


def build_vrm_unit(mats, col, loc, yaw_deg=0.0, scale=1.0, name="vrm", phases=10) -> Unit:
    """Power regulation unit: two columns of power stages with capacitors, a fin tower and an orange supply head."""
    u = Unit(name, col, mats)
    w, d = 1.90, 3.00
    z = plinth(u, "Pl", w, d, 0.16)
    box(u, "Board", (1.52, 2.58, 0.04), (0.0, 0.0, z + 0.02), "pcb", bevel=0.006)
    zs = z + 0.04
    rows = phases // 2
    for i in range(phases):
        cx = 0.10 + 0.34 * (i % 2)
        cy = -0.95 + (1.9 / (rows - 1)) * (i // 2)
        box(u, f"Choke{i}", (0.22, 0.22, 0.19), (cx, cy, zs + 0.095), "ceramic_grey", bevel=0.022, part="vrm")
        seam(u, f"ChokeSeam{i}", (0.224, 0.004, 0.004), (cx, cy, zs + 0.15))
        box(u, f"ChokeLine{i}", (0.12, 0.022, 0.005), (cx, cy, zs + 0.192), "line_off", bevel=0.0, lit="glow_yellow")
        box(u, f"Fet{i}", (0.12, 0.10, 0.04), (cx, cy + 0.19, zs + 0.02), "frame", bevel=0.006)
        box(u, f"FetTab{i}", (0.10, 0.03, 0.012), (cx, cy + 0.25, zs + 0.006), "steel", bevel=0.002)
    for j in range(rows):
        cy = -0.95 + (1.9 / (rows - 1)) * j
        cyl(u, f"Cap{j}", 0.07, 0.24, (0.66, cy, zs + 0.12), "fan", verts=22, part="vrm")
        cyl(u, f"CapTop{j}", 0.06, 0.008, (0.66, cy, zs + 0.243), "yellow", bevel=0.0, verts=22)
        seam(u, f"CapX{j}", (0.10, 0.006, 0.003), (0.66, cy, zs + 0.248))
        seam(u, f"CapY{j}", (0.006, 0.10, 0.003), (0.66, cy, zs + 0.248))
    # fin tower along the west edge
    th = 0.58
    box(u, "TowerBase", (0.42, 2.44, 0.08), (-0.46, 0.0, zs + 0.04), "ceramic", bevel=0.02, part="heatsink")
    fins = cs.add_finstack(f"{name}_Fins", 30, 2.30, 0.022, 0.34, th, (0.0, 0.0, 0.0), u.mats["ceramic"], col=col)
    fins.rotation_euler = Euler((0.0, 0.0, R90), "XYZ")
    fins.location = Vector((-0.46, 0.0, zs + 0.08 + th * 0.5))
    u.add(fins, part="heatsink")
    for sy in (-1, 1):
        box(u, f"TowerEnd{sy}", (0.40, 0.05, th + 0.04), (-0.46, sy * 1.19, zs + 0.08 + (th + 0.04) * 0.5), "ceramic", bevel=0.012, part="heatsink")
    box(u, "TowerRail", (0.07, 2.40, 0.04), (-0.46, 0.0, zs + 0.08 + th + 0.02), "frame", bevel=0.008, part="heatsink")
    box(u, "TowerBand", (0.424, 0.50, 0.012), (-0.46, -0.86, zs + 0.082), "yellow", bevel=0.0)
    for k in range(2):
        x = -0.28
        y = -0.60 + 1.20 * k
        hose(u, f"Pipe{k}", [(x, y, zs + 0.30), (-0.12, y, zs + 0.30), (-0.06, y, zs + 0.10), (0.02, y, zs + 0.03)], 0.03, mat="steel", collar="frame")
    # supply head (serviceable = orange)
    box(u, "Eps", (0.46, 0.30, 0.26), (0.30, 1.26, zs + 0.13), "frame", bevel=0.014, part="eps")
    box(u, "EpsLatch", (0.20, 0.05, 0.06), (0.30, 1.43, zs + 0.20), "orange", bevel=0.006, part="eps")
    for i in range(4):
        for j in range(2):
            box(u, f"EpsPin{i}{j}", (0.05, 0.05, 0.02), (0.15 + 0.10 * i, 1.21 + 0.10 * j, zs + 0.262), "recess", bevel=0.0)
    hose(u, "EpsLead", [(0.30, 1.42, zs + 0.10), (0.30, 1.50, zs + 0.10), (0.30, 1.52, z + 0.04), (0.30, 1.52, z + 0.008)], 0.04)
    plaque(u, "Plate", "REGULATION", 0.40, 0.06, (0.30, -1.40, z))
    label(u, "Tag", "VRM-10", 0.05, (-0.40, -1.40, z + 0.002))
    u.zs = zs
    return u.place(loc, yaw_deg, scale)


# ---------------------------------------------------------------------------
# Decks
# ---------------------------------------------------------------------------


def _bay_pad(u: Unit, bay: str, x, y, yaw_deg, side, z):
    """Raised landing pad for one unit, with yellow corner marks."""
    with u.group(f"Pad_{bay}", (x, y, z), (0.0, 0.0, math.radians(yaw_deg))):
        octa(u, f"Pad_{bay}_Plate", side, side, 0.012, side * 0.09, (0.0, 0.0, 0.006), "slate_top", bevel=0.004)
        m = side * 0.5 - 0.06
        for sx in (-1, 1):
            for sy in (-1, 1):
                tag = f"Pad_{bay}_{'e' if sx > 0 else 'w'}{'n' if sy > 0 else 's'}"
                box(u, f"{tag}a", (0.16, 0.016, 0.003), (sx * (m - 0.08), sy * m, 0.013), "yellow", bevel=0.0)
                box(u, f"{tag}b", (0.016, 0.16, 0.003), (sx * m, sy * (m - 0.08), 0.013), "yellow", bevel=0.0)


def build_round_deck(mats, col, bays, radius=3.72, yaws=None, pad=2.15, name="deck", core=None, belts=True) -> Unit:
    """Circular foundation: skirt, louvred wall, ringed deck, eight posts, a pad per bay, a central
    routing node and a belt from each bay to it. `core(mats, col, loc, name)` builds another centre
    piece instead of the routing node (its ports must meet the belts at radius 0.47). With
    `belts=False` the caller lays its own conveyors (see `aic_units_v3.conveyor`)."""
    u = Unit(name, col, mats)
    h = 0.24
    cyl(u, "Skirt", radius + 0.03, h * 0.26, (0.0, 0.0, h * 0.13), "frame", bevel=0.012, verts=96)
    cyl(u, "Slab", radius, h, (0.0, 0.0, h * 0.5), "slate", bevel=0.02, verts=96)
    ring(u, "Louvre", radius + 0.006, radius - 0.03, h * 0.42, (0.0, 0.0, h * 0.60), "recess")
    for i in range(5):
        ring(u, f"Slat{i}", radius + 0.012, radius - 0.03, h * 0.035, (0.0, 0.0, h * 0.60 + (i - 2) * h * 0.085), "slate")
    cyl(u, "Deck", radius * 0.955, 0.02, (0.0, 0.0, h + 0.008), "slate_top", bevel=0.004, verts=96)
    ring(u, "Rim", radius * 0.992, radius * 0.955, 0.03, (0.0, 0.0, h + 0.012), "frame")
    deck_z = h + 0.018
    ring(u, "GrooveIn", 1.04, 1.02, 0.006, (0.0, 0.0, deck_z + 0.001), "recess")
    ring(u, "GrooveMid", radius * 0.62, radius * 0.615, 0.006, (0.0, 0.0, deck_z + 0.001), "recess")
    ring(u, "GrooveOut", radius * 0.90, radius * 0.895, 0.006, (0.0, 0.0, deck_z + 0.001), "recess")
    for i in range(16):
        a = math.radians(22.5 * i)
        r0, r1 = radius * 0.90, radius * 0.955
        box(u, f"Seam{i}", (r1 - r0, 0.010, 0.006), ((r0 + r1) * 0.5 * math.cos(a), (r0 + r1) * 0.5 * math.sin(a), deck_z + 0.001),
            "recess", bevel=0.0, rot=(0.0, 0.0, a))
        bolt(u, f"RimBolt{i}", 0.016, (radius * 0.974 * math.cos(a + math.radians(11.25)), radius * 0.974 * math.sin(a + math.radians(11.25)), h + 0.027))
    for i in range(8):
        a = math.radians(22.5 + 45.0 * i)
        post(u, f"Post{i}", 0.12, h, (radius * 0.99 * math.cos(a), radius * 0.99 * math.sin(a), 0.0))
    for bay, (x, y) in bays.items():
        _bay_pad(u, bay, x, y, (yaws or {}).get(bay, 0.0), pad, deck_z)
        dist = math.hypot(x, y)
        ux, uy = x / dist, y / dist
        if belts:
            belt(u, f"Belt_{bay}", (ux * (dist - pad * 0.40), uy * (dist - pad * 0.40)), (ux * 0.47, uy * 0.47), 0.28, deck_z + 0.012, arrows=2)
    for i in range(4):
        a = math.radians(90.0 * i)
        hazard(u, f"Haz{i}", 0.60, 0.04, (radius * 0.76 * math.cos(a), radius * 0.76 * math.sin(a), deck_z + 0.001), rot=(0.0, 0.0, a + R90))
    if core is None:
        centre = build_core_node(mats, col, (0.0, 0.0, deck_z), yaw_deg=45.0, scale=0.74, name=f"{name}_core")
    else:
        centre = core(mats, col, (0.0, 0.0, deck_z), f"{name}_core")
    u.objs.extend(centre.objs)
    u.deck_z = deck_z + 0.012
    return u


def build_octa_deck(mats, col, bays, w, d, yaws=None, pad=2.05, name="deck", core=None, belts=True) -> Unit:
    """Wide foundation with a pad per bay, a central routing node and one belt per bay. With
    `belts=False` the caller lays its own conveyors, and `core` may build nothing in the middle
    (return a `Unit` with no parts) when the caller places its own centre piece."""
    u = Unit(name, col, mats)
    deck_z = plinth(u, "Deck", w, d, 0.24, marks=False)
    for bay, (x, y) in bays.items():
        _bay_pad(u, bay, x, y, (yaws or {}).get(bay, 0.0), pad, deck_z)
        if not belts:
            continue
        dist = math.hypot(x, y)
        ux, uy = x / dist, y / dist
        belt(u, f"Belt_{bay}", (ux * (dist - pad * 0.42), uy * (dist - pad * 0.42)), (ux * 0.50, uy * 0.50), 0.28,
             deck_z + 0.012, arrows=max(1, int((dist - 1.3) / 0.8)))
    for sx in (-1, 1):
        hazard(u, f"Haz{sx}", 1.20, 0.05, (sx * (w * 0.5 - 0.90), -(d * 0.5 - 0.55), deck_z + 0.001))
        plaque(u, f"Plate{sx}", "COREPILOT" if sx < 0 else "NEXUS", 0.50, 0.08, (sx * (w * 0.5 - 0.90), d * 0.5 - 0.55, deck_z))
    if core is None:
        centre = build_core_node(mats, col, (0.0, 0.0, deck_z), yaw_deg=0.0, scale=0.80, name=f"{name}_core")
    else:
        centre = core(mats, col, (0.0, 0.0, deck_z), f"{name}_core")
    u.objs.extend(centre.objs)
    u.deck_z = deck_z + 0.012
    return u


# ---------------------------------------------------------------------------
# Lighting, look, layer helpers
# ---------------------------------------------------------------------------


def setup_lighting(scene: bpy.types.Scene, mode: str = "dark", scale: float = 1.0, center=(0.0, 0.0, 0.3)):
    """One key light from the top-left of the frame, soft fill from the right, thin rim from behind."""
    old = bpy.data.collections.get("StudioLighting")
    if old is not None:
        for obj in list(old.objects):
            bpy.data.objects.remove(obj, do_unlink=True)
        bpy.data.collections.remove(old)
    lcol = cs.new_collection("StudioLighting")
    world = bpy.data.worlds.get("StudioWorld") or bpy.data.worlds.new("StudioWorld")
    scene.world = world
    world.use_nodes = True
    bg = world.node_tree.nodes.get("Background")
    if bg is not None:
        bg.inputs["Color"].default_value = (0.62, 0.66, 0.72, 1.0)
        bg.inputs["Strength"].default_value = 0.40 if mode == "dark" else 0.48
    cx, cy, cz = center

    def area(name, loc, energy, color, sx, sy):
        data = bpy.data.lights.new(name=name, type="AREA")
        data.shape = "RECTANGLE"
        data.size = sx * scale
        data.size_y = sy * scale
        data.energy = energy * scale * scale
        data.color = color
        obj = bpy.data.objects.new(name, data)
        obj.location = (cx + loc[0] * scale, cy + loc[1] * scale, cz + loc[2] * scale)
        obj.rotation_euler = (Vector(center) - obj.location).to_track_quat("-Z", "Y").to_euler()
        cs.link_obj(obj, lcol)

    area("Key", (-5.6, -4.2, 7.4), 560.0, (1.0, 0.99, 0.97), 4.0, 3.2)
    area("Fill", (5.4, -5.0, 3.2), 200.0, (0.93, 0.96, 1.0), 5.0, 3.5)
    area("Rim", (2.0, 6.5, 4.5), 420.0, (0.9, 0.95, 1.0), 6.0, 1.6)
    area("Kick", (-6.5, 3.0, 2.2), 160.0, (0.92, 0.96, 1.0), 3.0, 3.0)
    return lcol


def apply_look(scene: bpy.types.Scene, exposure: float = -0.15) -> None:
    """Plain display transform: the palette colors stay the palette colors."""
    scene.view_settings.view_transform = "Standard"
    scene.view_settings.look = "None"
    scene.view_settings.exposure = exposure
    scene.view_settings.gamma = 1.0
    scene.cycles.adaptive_threshold = 0.008


def show(col: bpy.types.Collection, render: bool, camera: bool = True) -> None:
    """`render` = takes part in the frame (shadows, bounce); `camera` = visible to the camera."""
    col.hide_render = not render
    col.hide_viewport = not render
    for obj in col.objects:
        obj.hide_render = not render
        obj.hide_viewport = not render
        obj.visible_camera = camera


def screen_bbox(scene, cam_obj, objs) -> list[float]:
    """Tight screen-space [u0, v0, u1, v1] (top-left origin) from evaluated mesh vertices."""
    from bpy_extras.object_utils import world_to_camera_view

    depsgraph = bpy.context.evaluated_depsgraph_get()
    u_min, v_min, u_max, v_max = 1.0, 1.0, 0.0, 0.0
    for obj in objs:
        if obj.type != "MESH":
            continue
        eval_obj = obj.evaluated_get(depsgraph)
        mesh = eval_obj.to_mesh()
        for vert in mesh.vertices:
            co = world_to_camera_view(scene, cam_obj, eval_obj.matrix_world @ vert.co)
            u_min, u_max = min(u_min, co.x), max(u_max, co.x)
            v_min, v_max = min(v_min, 1.0 - co.y), max(v_max, 1.0 - co.y)
        eval_obj.to_mesh_clear()
    return [round(max(0.0, u_min), 5), round(max(0.0, v_min), 5), round(min(1.0, u_max), 5), round(min(1.0, v_max), 5)]


def assert_no_overlap(boxes: dict[str, list[float]]) -> None:
    keys = list(boxes)
    for i, a in enumerate(keys):
        for b in keys[i + 1:]:
            ox = min(boxes[a][2], boxes[b][2]) - max(boxes[a][0], boxes[b][0])
            oy = min(boxes[a][3], boxes[b][3]) - max(boxes[a][1], boxes[b][1])
            if ox > 0.0 and oy > 0.0:
                raise RuntimeError(f"overlapping hitboxes: {a} / {b} ({ox:.4f} x {oy:.4f})")


def grid_points(obj: bpy.types.Object, rows: int, cols: int, margin: float = 0.02) -> list[tuple[float, float, float]]:
    """World points of a rows x cols grid on the top face of a box (row 0 = far side, col 0 = left)."""
    bpy.context.view_layer.update()
    corners = [Vector(c) for c in obj.bound_box]
    x0, x1 = min(c.x for c in corners), max(c.x for c in corners)
    y0, y1 = min(c.y for c in corners), max(c.y for c in corners)
    z1 = max(c.z for c in corners)
    gw, gh = (x1 - x0) - 2 * margin, (y1 - y0) - 2 * margin
    cx, cy = (x0 + x1) * 0.5, (y0 + y1) * 0.5
    pts = []
    for r in range(rows):
        fy = 0.5 - (r + 0.5) / rows
        for c in range(cols):
            fx = (c + 0.5) / cols - 0.5
            pts.append(tuple(obj.matrix_world @ Vector((cx + fx * gw, cy + fy * gh, z1 + 0.004))))
    return pts


def slot_steps(slots_uv: list[list[float]], cols: int, rows: int) -> tuple[float, float]:
    """Mean screen-space spacing between neighbouring slots (u step, v step)."""
    du = [abs(slots_uv[r * cols + c + 1][0] - slots_uv[r * cols + c][0]) for r in range(rows) for c in range(cols - 1)]
    dv = [abs(slots_uv[(r + 1) * cols + c][1] - slots_uv[r * cols + c][1]) for r in range(rows - 1) for c in range(cols)]
    return (round(sum(du) / max(len(du), 1), 5), round(sum(dv) / max(len(dv), 1), 5))


def render_hero(scene: bpy.types.Scene, stem: str, light_scale: float, center) -> None:
    """Full-frame light and dark renders of the current scene: `<stem>_light.webp`, `<stem>_dark.webp`."""
    for mode in ("light", "dark"):
        setup_lighting(scene, mode, scale=light_scale, center=center)
        cs.render_to_webp(
            scene,
            webp_path=cs.MODELS_OUT_DIR / f"{stem}_{mode}.webp",
            preview_png_path=cs.PREVIEW_OUT_DIR / f"{stem}_{mode}.png",
            crop_alpha=False,
            feather_px=40,
        )
