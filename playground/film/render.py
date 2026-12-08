# The film: recorded frames (or one image) lying on a desk, shot by a long lens with shallow focus that follows
# camera.json (script.py). Writes f-0001.png… into <out-dir>, or one still-NNNN.png when given a frame.
# blender -b -P render.py -- <image> <out-dir> [frame]
import bpy, json, math, sys
from mathutils import Vector

args = sys.argv[sys.argv.index('--') + 1:]
IMAGE, OUT = args[0], args[1]
STILL = int(args[2]) if len(args) > 2 else None

FPS, SECONDS = 30, 7
import os
W, H = map(int, os.environ.get('FILM_SIZE', '2400x1500').split('x'))
# the desk's tone (FILM_DESK, sRGB hex, comp.py's too), in linear for the emission
DESK = tuple((c / 255 / 12.92 if c <= 10 else ((c / 255 + 0.055) / 1.055) ** 2.4) for c in bytes.fromhex(os.environ.get('FILM_DESK', 'fdfdfd'))) + (1,)
FOV = 24  # degrees, horizontal
SEQ = os.path.isdir(IMAGE)
FILES = sorted(f for f in os.listdir(IMAGE) if f.endswith('.png')) if SEQ else []
N = len(FILES) if SEQ else FPS * SECONDS
# (frame, elevation°, azimuth°, distance, focus, aim) — points in plane units, -1..1
KEYS = [(1, 40, -24, 5.8, (0.35, -0.25), (0.35, -0.2)), (N, 31, -9, 4.3, (-0.05, -0.8), (0.0, -0.5))]
FSTOP = 0.9

bpy.ops.wm.read_factory_settings(use_empty=True)
sc = bpy.context.scene
sc.render.engine = 'BLENDER_EEVEE'
sc.eevee.taa_render_samples = 64
sc.render.resolution_x, sc.render.resolution_y = W, H
sc.render.fps = FPS
sc.frame_start, sc.frame_end = 1, N
sc.view_settings.view_transform = 'Standard'
sc.render.image_settings.file_format = 'PNG'

world = bpy.data.worlds.new('w'); sc.world = world
try: world.use_nodes = True
except Exception: pass
world.node_tree.nodes['Background'].inputs[0].default_value = DESK

# the desk
bpy.ops.mesh.primitive_plane_add(size=60)
desk = bpy.context.object
m = bpy.data.materials.new('desk')
try: m.use_nodes = True
except Exception: pass
# flat, unlit: no shadow, no shading, one even tone
nt = m.node_tree
for n in list(nt.nodes): nt.nodes.remove(n)
em = nt.nodes.new('ShaderNodeEmission'); em.inputs['Color'].default_value = DESK
nt.links.new(em.outputs['Emission'], nt.nodes.new('ShaderNodeOutputMaterial').inputs['Surface'])
desk.data.materials.append(m)

# the screen: emission, so the light never shifts the UI's colours
img = bpy.data.images.load(os.path.join(IMAGE, FILES[0]) if SEQ else IMAGE)
aspect = img.size[0] / img.size[1]
if SEQ: img.source = 'SEQUENCE'
PW, PH = 3.0, 3.0 / aspect
bpy.ops.mesh.primitive_plane_add(size=1, location=(0, 0, 0.002))
screen = bpy.context.object
screen.scale = (PW, PH, 1)
m = bpy.data.materials.new('screen')
try: m.use_nodes = True
except Exception: pass
nt = m.node_tree
for n in list(nt.nodes): nt.nodes.remove(n)
tex = nt.nodes.new('ShaderNodeTexImage'); tex.image = img; tex.interpolation = 'Cubic'
if SEQ:
    tex.image_user.frame_duration = N; tex.image_user.frame_start = 1; tex.image_user.frame_offset = 0; tex.image_user.use_auto_refresh = True
em = nt.nodes.new('ShaderNodeEmission'); em.inputs['Strength'].default_value = 1.0
out = nt.nodes.new('ShaderNodeOutputMaterial')
nt.links.new(tex.outputs['Color'], em.inputs['Color'])
nt.links.new(em.outputs['Emission'], out.inputs['Surface'])
screen.data.materials.append(m)


focus = bpy.data.objects.new('focus', None); sc.collection.objects.link(focus)
target = bpy.data.objects.new('target', None); sc.collection.objects.link(target)
cam_data = bpy.data.cameras.new('cam')
cam_data.sensor_fit = 'HORIZONTAL'; cam_data.angle = math.radians(FOV)
cam_data.dof.use_dof = True; cam_data.dof.focus_object = focus; cam_data.dof.aperture_fstop = FSTOP
cam = bpy.data.objects.new('cam', cam_data); sc.collection.objects.link(cam); sc.camera = cam
c = cam.constraints.new('TRACK_TO'); c.target = target; c.track_axis = 'TRACK_NEGATIVE_Z'; c.up_axis = 'UP_Y'

# camera.json (from the scene, film.write) holds a sprung pose per frame; without it, the two KEYS ease.
CAMERA = os.path.join(os.path.dirname(IMAGE.rstrip('/')), 'camera.json') if SEQ else ''
POSES = [(i + 1, *p) for i, p in enumerate(json.load(open(CAMERA)))][:N] if os.path.exists(CAMERA) else \
    [(f, el, az, d, fx, fy, ax, ay) for f, el, az, d, (fx, fy), (ax, ay) in KEYS]
for f, el, az, dist, fx, fy, ax, ay in POSES:
    focus.location = Vector((fx * PW / 2, fy * PH / 2, 0.002))
    p = target.location = Vector((ax * PW / 2, ay * PH / 2, 0.002))
    e, a = math.radians(el), math.radians(az)
    cam.location = p + dist * Vector((math.cos(e) * math.sin(a), -math.cos(e) * math.cos(a), math.sin(e)))
    for o in (focus, target, cam): o.keyframe_insert('location', frame=f)

# ease in and out
for o in (focus, target, cam):
    ad = o.animation_data
    fcs = ad.action.fcurves if hasattr(ad.action, 'fcurves') else [fc for l in ad.action.layers for s in l.strips for cb in s.channelbags for fc in cb.fcurves]
    for fc in fcs:
        for k in fc.keyframe_points: k.interpolation = 'BEZIER'; k.easing = 'AUTO'

if STILL:
    sc.frame_set(STILL)
    sc.render.filepath = f'{OUT}/still-{STILL:04d}.png'
    bpy.ops.render.render(write_still=True)
else:
    sc.render.filepath = f'{OUT}/f-'
    bpy.ops.render.render(animation=True)
