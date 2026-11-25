import bpy
import math
import mathutils
import os

OUT_DIR = "/Volumes/Hyeonssd/Developer/FreeDNS/macos/Resources/Assets"
os.makedirs(OUT_DIR, exist_ok=True)


def clear_scene():
    bpy.ops.wm.read_factory_settings(use_empty=True)


def configure_cycles(scene, samples=96, res=640):
    scene.render.engine = "CYCLES"
    prefs = bpy.context.preferences.addons["cycles"].preferences
    prefs.refresh_devices()
    metal_used = False
    try:
        prefs.compute_device_type = "METAL"
        for d in prefs.devices:
            if d.type == "METAL":
                d.use = True
                metal_used = True
    except Exception:
        metal_used = False
    scene.cycles.device = "GPU" if metal_used else "CPU"
    scene.cycles.samples = samples
    scene.cycles.use_adaptive_sampling = True
    scene.cycles.use_denoising = True
    scene.cycles.max_bounces = 8
    scene.cycles.glossy_bounces = 6
    scene.cycles.transmission_bounces = 4

    scene.render.resolution_x = res
    scene.render.resolution_y = res
    scene.render.resolution_percentage = 100
    scene.render.film_transparent = True
    scene.render.image_settings.file_format = "PNG"
    scene.render.image_settings.color_mode = "RGBA"
    scene.render.image_settings.color_depth = "8"

    try:
        scene.view_settings.view_transform = "AgX"
        scene.view_settings.look = "AgX - Medium High Contrast"
    except Exception:
        try:
            scene.view_settings.view_transform = "Standard"
        except Exception:
            pass
    scene.view_settings.exposure = -0.35


def setup_studio_world(scene, is_dark_theme):
    world = bpy.data.worlds.new("StudioChromeWorld")
    scene.world = world
    world.use_nodes = True
    nt = world.node_tree
    nt.nodes.clear()

    out = nt.nodes.new("ShaderNodeOutputWorld")
    bg = nt.nodes.new("ShaderNodeBackground")
    bg.inputs["Strength"].default_value = 0.70 if is_dark_theme else 0.78

    tex_coord = nt.nodes.new("ShaderNodeTexCoord")
    sep = nt.nodes.new("ShaderNodeSeparateXYZ")

    # High-contrast studio bands (black flags + razor-thin bright strips + cool/warm glints)
    # so liquid-chrome rims reflect deep liquid mercury bands rather than flat white.
    ramp_v = nt.nodes.new("ShaderNodeValToRGB")
    elems = ramp_v.color_ramp.elements
    elems[0].position = 0.0
    elems[0].color = (0.010, 0.012, 0.018, 1.0)
    elems[1].position = 0.28
    elems[1].color = (0.010, 0.012, 0.016, 1.0)
    e2 = ramp_v.color_ramp.elements.new(0.36)
    e2.color = (0.95, 0.97, 1.0, 1.0)
    e3 = ramp_v.color_ramp.elements.new(0.42)
    e3.color = (0.015, 0.020, 0.030, 1.0)
    e4 = ramp_v.color_ramp.elements.new(0.55)
    e4.color = (0.030, 0.040, 0.065, 1.0)
    e5 = ramp_v.color_ramp.elements.new(0.62)
    e5.color = (1.0, 0.99, 0.97, 1.0)
    e6 = ramp_v.color_ramp.elements.new(0.68)
    e6.color = (0.12, 0.16, 0.24, 1.0)
    e7 = ramp_v.color_ramp.elements.new(0.78)
    e7.color = (0.52, 0.74, 0.98, 1.0)
    e8 = ramp_v.color_ramp.elements.new(0.92)
    e8.color = (0.88, 0.92, 0.98, 1.0)

    math_mul_y = nt.nodes.new("ShaderNodeMath")
    math_mul_y.operation = "MULTIPLY"
    math_mul_y.inputs[1].default_value = 0.38

    math_mul_x = nt.nodes.new("ShaderNodeMath")
    math_mul_x.operation = "MULTIPLY"
    math_mul_x.inputs[1].default_value = 0.22

    add_xy = nt.nodes.new("ShaderNodeMath")
    add_xy.operation = "ADD"

    add_xyz = nt.nodes.new("ShaderNodeMath")
    add_xyz.operation = "ADD"

    map_range = nt.nodes.new("ShaderNodeMapRange")
    map_range.inputs["From Min"].default_value = -0.55
    map_range.inputs["From Max"].default_value = 1.15
    map_range.inputs["To Min"].default_value = 0.0
    map_range.inputs["To Max"].default_value = 1.0

    nt.links.new(tex_coord.outputs["Generated"], sep.inputs["Vector"])
    nt.links.new(sep.outputs["Y"], math_mul_y.inputs[0])
    nt.links.new(sep.outputs["X"], math_mul_x.inputs[0])
    nt.links.new(math_mul_y.outputs["Value"], add_xy.inputs[0])
    nt.links.new(math_mul_x.outputs["Value"], add_xy.inputs[1])
    nt.links.new(sep.outputs["Z"], add_xyz.inputs[0])
    nt.links.new(add_xy.outputs["Value"], add_xyz.inputs[1])
    nt.links.new(add_xyz.outputs["Value"], map_range.inputs["Value"])
    nt.links.new(map_range.outputs["Result"], ramp_v.inputs["Fac"])
    nt.links.new(ramp_v.outputs["Color"], bg.inputs["Color"])
    nt.links.new(bg.outputs["Background"], out.inputs["Surface"])


def set_bsdf(bsdf, **kwargs):
    for key, val in kwargs.items():
        if key in bsdf.inputs:
            bsdf.inputs[key].default_value = val


def make_material(name, **bsdf_params):
    mat = bpy.data.materials.new(name=name)
    mat.use_nodes = True
    nt = mat.node_tree
    bsdf = next(n for n in nt.nodes if n.type == "BSDF_PRINCIPLED")
    set_bsdf(bsdf, **bsdf_params)
    return mat


def make_chrome_material(name, is_on, is_dark):
    mat = bpy.data.materials.new(name=name)
    mat.use_nodes = True
    nt = mat.node_tree
    bsdf = next(n for n in nt.nodes if n.type == "BSDF_PRINCIPLED")

    # Chroma Glass / Liquid Metal grazing prismatic highlight
    lw = nt.nodes.new("ShaderNodeLayerWeight")
    lw.inputs["Blend"].default_value = 0.36
    ramp = nt.nodes.new("ShaderNodeValToRGB")
    elems = ramp.color_ramp.elements
    if is_on:
        elems[0].position = 0.0
        elems[0].color = (0.76, 0.80, 0.86, 1.0)
        elems[1].position = 0.56
        elems[1].color = (0.48, 0.70, 0.98, 1.0)
        e2 = ramp.color_ramp.elements.new(0.86)
        e2.color = (0.14, 0.45, 0.98, 1.0)
    else:
        elems[0].position = 0.0
        elems[0].color = (0.78, 0.80, 0.84, 1.0) if not is_dark else (0.58, 0.62, 0.68, 1.0)
        elems[1].position = 0.58
        elems[1].color = (0.66, 0.78, 0.94, 1.0) if not is_dark else (0.48, 0.56, 0.68, 1.0)
        e2 = ramp.color_ramp.elements.new(0.88)
        e2.color = (0.90, 0.74, 0.84, 1.0) if not is_dark else (0.72, 0.66, 0.82, 1.0)

    nt.links.new(lw.outputs["Facing"], ramp.inputs["Fac"])
    nt.links.new(ramp.outputs["Color"], bsdf.inputs["Base Color"])

    set_bsdf(
        bsdf,
        Metallic=1.0,
        Roughness=0.055,
        **{"Coat Weight": 0.9, "Coat Roughness": 0.02, "Anisotropic": 0.12},
    )
    return mat


def create_lathe_object(name, profile_rz, segments=160):
    verts = []
    faces = []
    n_prof = len(profile_rz)
    for s in range(segments):
        ang = 2.0 * math.pi * s / segments
        ca, sa = math.cos(ang), math.sin(ang)
        for r, z in profile_rz:
            verts.append((r * ca, r * sa, z))

    for s in range(segments):
        s_next = (s + 1) % segments
        base0 = s * n_prof
        base1 = s_next * n_prof
        for p in range(n_prof - 1):
            v0 = base0 + p
            v1 = base0 + p + 1
            v2 = base1 + p + 1
            v3 = base1 + p
            faces.append((v0, v1, v2, v3))

    mesh = bpy.data.meshes.new(name + "_Mesh")
    mesh.from_pydata(verts, [], faces)
    mesh.update()
    for poly in mesh.polygons:
        poly.use_smooth = True

    obj = bpy.data.objects.new(name, mesh)
    bpy.context.collection.objects.link(obj)
    return obj


def add_area_light(name, loc, target, energy, size, size_y=None, color=(1.0, 1.0, 1.0)):
    ld = bpy.data.lights.new(name=name, type="AREA")
    ld.energy = energy
    ld.color = color
    if size_y is not None:
        ld.shape = "RECTANGLE"
        ld.size = size
        ld.size_y = size_y
    else:
        ld.shape = "DISK"
        ld.size = size
    obj = bpy.data.objects.new(name, ld)
    bpy.context.collection.objects.link(obj)
    obj.location = loc
    direction = (target[0] - loc[0], target[1] - loc[1], target[2] - loc[2])
    rot = mathutils.Vector(direction).to_track_quat("-Z", "Y").to_euler()
    obj.rotation_euler = rot
    return obj


def build_power_symbol(is_on, is_dark):
    r_arc = 0.215
    bevel_r = 0.023
    gap_half_deg = 38.0
    start_deg = 90.0 + gap_half_deg
    end_deg = 90.0 + 360.0 - gap_half_deg

    arc_curve = bpy.data.curves.new("PowerArc", type="CURVE")
    arc_curve.dimensions = "3D"
    arc_curve.bevel_depth = bevel_r
    arc_curve.bevel_resolution = 6
    arc_curve.use_fill_caps = True
    spline = arc_curve.splines.new("POLY")
    steps = 72
    spline.points.add(steps)
    for i in range(steps + 1):
        t = i / steps
        ang = math.radians(start_deg + (end_deg - start_deg) * t)
        x = r_arc * math.cos(ang)
        y = r_arc * math.sin(ang)
        z = 0.132 - 0.032 * (r_arc * r_arc)
        spline.points[i].co = (x, y, z, 1.0)
    arc_obj = bpy.data.objects.new("PowerArcObj", arc_curve)
    bpy.context.collection.objects.link(arc_obj)

    stem_curve = bpy.data.curves.new("PowerStem", type="CURVE")
    stem_curve.dimensions = "3D"
    stem_curve.bevel_depth = bevel_r
    stem_curve.bevel_resolution = 6
    stem_curve.use_fill_caps = True
    s2 = stem_curve.splines.new("POLY")
    s2.points.add(1)
    s2.points[0].co = (0.0, 0.045, 0.133, 1.0)
    s2.points[1].co = (0.0, 0.265, 0.130, 1.0)
    stem_obj = bpy.data.objects.new("PowerStemObj", stem_curve)
    bpy.context.collection.objects.link(stem_obj)

    if is_on:
        col = (0.005, 0.14, 0.92, 1.0) if not is_dark else (0.03, 0.30, 1.0, 1.0)
        mat = make_material(
            "PowerOnMat",
            **{
                "Base Color": col,
                "Metallic": 0.10,
                "Roughness": 0.16,
                "Coat Weight": 0.75,
                "Emission Color": (0.004, 0.18, 1.0, 1.0),
                "Emission Strength": 1.45 if is_dark else 0.55,
            },
        )
    else:
        col = (0.22, 0.25, 0.30, 1.0) if not is_dark else (0.42, 0.46, 0.54, 1.0)
        mat = make_material(
            "PowerOffMat",
            **{
                "Base Color": col,
                "Metallic": 0.80,
                "Roughness": 0.22,
                "Coat Weight": 0.5,
            },
        )

    arc_obj.data.materials.append(mat)
    stem_obj.data.materials.append(mat)


def render_variant(filename, is_on, is_dark):
    clear_scene()
    scene = bpy.context.scene
    configure_cycles(scene, samples=96, res=640)
    setup_studio_world(scene, is_dark)

    cam_data = bpy.data.cameras.new("OrthoCam")
    cam_data.type = "ORTHO"
    cam_data.ortho_scale = 2.62
    cam_obj = bpy.data.objects.new("OrthoCam", cam_data)
    bpy.context.collection.objects.link(cam_obj)
    cam_obj.location = (0.0, 0.0, 6.0)
    cam_obj.rotation_euler = (0.0, 0.0, 0.0)
    scene.camera = cam_obj

    bpy.ops.mesh.primitive_plane_add(size=6.0, location=(0.0, 0.0, -0.02))
    floor = bpy.context.active_object
    floor.is_shadow_catcher = True

    # 1. Outer Recessed Track Housing
    track_prof = [
        (0.68, -0.018),
        (0.68, 0.015),
        (0.75, 0.012),
        (0.86, 0.014),
        (0.96, 0.026),
        (1.01, 0.044),
        (1.055, 0.042),
        (1.075, 0.018),
        (1.075, -0.018),
    ]
    track_obj = create_lathe_object("OuterTrack", track_prof)
    track_color = (0.72, 0.75, 0.80, 1.0) if not is_dark else (0.012, 0.014, 0.019, 1.0)
    track_mat = make_material(
        "TrackMat",
        **{
            "Base Color": track_color,
            "Metallic": 0.08 if is_dark else 0.0,
            "Roughness": 0.38 if is_dark else 0.24,
            "Coat Weight": 0.25 if is_dark else 0.45,
            "Coat Roughness": 0.12,
        },
    )
    track_obj.data.materials.append(track_mat)

    # 2. Outer Hairline Liquid-Chrome Perimeter Ring
    outer_chrome_prof = []
    cx, cz, rx, rz = 1.028, 0.043, 0.026, 0.019
    for i in range(25):
        a = 2.0 * math.pi * i / 24
        outer_chrome_prof.append((cx + rx * math.cos(a), cz + rz * math.sin(a)))
    outer_chrome = create_lathe_object("OuterChromeRing", outer_chrome_prof)
    outer_chrome.data.materials.append(make_chrome_material("OuterChromeMat", is_on, is_dark))

    # 3. Inner Sculpted Liquid-Chrome Bezel
    inner_chrome_prof = []
    cx2, cz2, rx2, rz2 = 0.750, 0.078, 0.054, 0.036
    for i in range(33):
        a = 2.0 * math.pi * i / 32
        inner_chrome_prof.append((cx2 + rx2 * math.cos(a), cz2 + rz2 * math.sin(a)))
    inner_chrome = create_lathe_object("InnerChromeBezel", inner_chrome_prof)
    inner_chrome.data.materials.append(make_chrome_material("InnerChromeMat", is_on, is_dark))

    # 4. Luminous Optical Accent Halo Ring
    halo_prof = []
    hx, hz, hr = 0.694, 0.068, 0.021
    for i in range(21):
        a = 2.0 * math.pi * i / 20
        halo_prof.append((hx + hr * math.cos(a), hz + hr * math.sin(a)))
    halo_obj = create_lathe_object("OpticalHaloRing", halo_prof)
    if is_on:
        halo_mat = make_material(
            "HaloOnMat",
            **{
                "Base Color": (0.005, 0.16, 1.0, 1.0),
                "Roughness": 0.12,
                "Emission Color": (0.006, 0.22, 1.0, 1.0),
                "Emission Strength": 2.2 if is_dark else 1.8,
            },
        )
    else:
        halo_col = (0.58, 0.62, 0.68, 1.0) if not is_dark else (0.08, 0.09, 0.12, 1.0)
        halo_mat = make_material(
            "HaloOffMat",
            **{
                "Base Color": halo_col,
                "Metallic": 0.72,
                "Roughness": 0.22,
            },
        )
    halo_obj.data.materials.append(halo_mat)

    # 5. Central Sculpted Ceramic / Obsidian Dome
    dome_prof = [(0.0001, 0.132)]
    steps_d = 28
    for i in range(1, steps_d + 1):
        t = i / steps_d
        r = 0.688 * t
        z = 0.132 - 0.038 * (t * t)
        if t > 0.90:
            edge = (t - 0.90) / 0.10
            z -= 0.028 * (edge * edge)
        dome_prof.append((r, z))
    dome_prof.append((0.688, 0.012))
    dome_prof.append((0.0001, 0.012))
    dome_obj = create_lathe_object("CenterDome", dome_prof)

    if not is_dark:
        dome_mat = make_material(
            "DomeLightMat",
            **{
                "Base Color": (0.85, 0.87, 0.90, 1.0),
                "Metallic": 0.0,
                "Roughness": 0.22,
                "Coat Weight": 0.55,
                "Coat Roughness": 0.08,
            },
        )
    else:
        dome_mat = make_material(
            "DomeDarkMat",
            **{
                "Base Color": (0.018, 0.021, 0.028, 1.0),
                "Metallic": 0.10,
                "Roughness": 0.34,
                "Coat Weight": 0.28,
                "Coat Roughness": 0.12,
            },
        )
    dome_obj.data.materials.append(dome_mat)

    # 6. Power Emblem
    build_power_symbol(is_on, is_dark)

    # Balanced Studio Lighting
    add_area_light(
        "KeyTopLeft",
        loc=(-1.7, 2.0, 3.2),
        target=(0.0, 0.0, 0.05),
        energy=55.0 if not is_dark else 42.0,
        size=2.8,
        color=(0.98, 0.99, 1.0),
    )
    add_area_light(
        "RimTopRightIce",
        loc=(2.2, 1.6, 1.9),
        target=(0.0, 0.0, 0.06),
        energy=36.0 if not is_dark else 44.0,
        size=0.45,
        size_y=2.6,
        color=(0.64, 0.82, 1.0),
    )
    add_area_light(
        "RimBottomWarm",
        loc=(-1.8, -2.1, 1.4),
        target=(0.0, 0.0, 0.04),
        energy=18.0 if not is_dark else 16.0,
        size=0.40,
        size_y=1.8,
        color=(1.0, 0.88, 0.84),
    )

    out_path = os.path.join(OUT_DIR, filename)
    scene.render.filepath = out_path
    bpy.ops.render.render(write_still=True)
    print(f"RENDERED: {out_path}")


if __name__ == "__main__":
    render_variant("dial_light_on.png", is_on=True, is_dark=False)
    render_variant("dial_light_off.png", is_on=False, is_dark=False)
    render_variant("dial_dark_on.png", is_on=True, is_dark=True)
    render_variant("dial_dark_off.png", is_on=False, is_dark=True)
