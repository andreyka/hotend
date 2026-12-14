import bpy, math, os, sys, json
from mathutils import Vector
from pathlib import Path
from bpy_extras.object_utils import world_to_camera_view
home=Path(__file__).parent
opts=sys.argv[sys.argv.index('--')+1:] if '--' in sys.argv else []
mode=opts[0] if opts else 'solid'
width=int(opts[1]) if len(opts)>1 else 1080
bpy.ops.wm.read_factory_settings(use_empty=True)
s=bpy.context.scene
s.render.engine='CYCLES'
s.cycles.samples=22 if width<1400 else 54
s.cycles.use_denoising=True
s.cycles.max_bounces=5
s.cycles.transparent_max_bounces=4
s.render.film_transparent=True
try:
    prefs=bpy.context.preferences.addons['cycles'].preferences
    prefs.compute_device_type='OPTIX'
    prefs.get_devices()
    for item in prefs.devices:
        item.use=item.type=='OPTIX'
    if any(i.use for i in prefs.devices):s.cycles.device='GPU'
except Exception as e: print(e)
print('device',s.cycles.device)
s.view_settings.view_transform='Khronos PBR Neutral'
s.view_settings.look='None'
s.render.resolution_x=width
s.render.resolution_y=round(width*0.8)
s.render.resolution_percentage=100
s.world=bpy.data.worlds.new('Studio')
s.world.use_nodes=True
background=s.world.node_tree.nodes.get('Background')
background.inputs[0].default_value=(0.88,0.94,1,1)
background.inputs[1].default_value=0.31
bpy.ops.wm.stl_import(filepath=str(home/('section.stl' if mode=='section' else 'block.stl')))
o=bpy.context.object
o.name='Hotend bearing mount'
bpy.ops.object.shade_smooth_by_angle(angle=math.radians(28))
bevel=o.modifiers.new(name='Edge highlight',type='BEVEL')
bevel.width=0.0
bevel.segments=3
bevel.limit_method='ANGLE'
bevel.angle_limit=math.radians(28)
bevel.use_clamp_overlap=False
bevel.harden_normals=True
mat=bpy.data.materials.new('Vermilion PLA')
mat.use_nodes=True
nt=mat.node_tree
nodes=nt.nodes
links=nt.links
shader=nodes.get('Principled BSDF')
shader.inputs['Base Color'].default_value=(0.8,0.088,0.005,1)
shader.inputs['Roughness'].default_value=0.49
shader.inputs['Specular IOR Level'].default_value=0.32
o.data.materials.append(mat)
def node(t):return nodes.new('ShaderNode'+t)
def link(source,target,n=0):links.new(source.outputs[n],target)
def mathnode(op,a,b=0):
    m=node('Math'); m.operation=op
    for i,v in enumerate((a,b)):
        if type(v) in (float,int):m.inputs[i].default_value=v
        else:link(v,m.inputs[i])
    return m
coord=node('TexCoord')
sep=node('SeparateXYZ')
link(coord, sep.inputs[0],'Object')
z=node('Math')
z.operation='MULTIPLY'
link(sep,z.inputs[0],'Z')
z.inputs[1].default_value=2*math.pi/0.29
wave=mathnode('SINE',z)
noise=node('TexNoise')
link(coord,noise.inputs[0],'Object')
noise.inputs['Scale'].default_value=6.5
noise.inputs['Detail'].default_value=2
combined=mathnode('ADD',mathnode('MULTIPLY',wave,0.35),mathnode('MULTIPLY',noise,0.37))
bump=node('Bump')
bump.inputs['Strength'].default_value=0.58
bump.inputs['Distance'].default_value=0.080
link(combined,bump.inputs['Height'])
bevel_shader=node("Bevel")
bevel_shader.samples=5
bevel_shader.inputs["Radius"].default_value=0.28
link(bump,bevel_shader.inputs["Normal"])
link(bevel_shader,shader.inputs["Normal"])
if mode=='section':
    ink=bpy.data.materials.new("Cut face")
    ink.use_nodes=True
    face=ink.node_tree.nodes.get("Principled BSDF")
    face.inputs['Roughness'].default_value=0.74
    o.data.materials.append(ink)
    for poly in o.data.polygons:
        if any(all(abs(o.data.vertices[n].co[ax])<0.0001 for n in poly.vertices) for ax in (0,1)):
            poly.material_index=1
    nodes=ink.node_tree.nodes
    links=ink.node_tree.links
    warp=node('VectorMath')
    warp.operation='DOT_PRODUCT'
    link(node('TexCoord'),warp.inputs[0],'Object')
    warp.inputs[1].default_value=(3.45,3.45,3.45)
    ping=node('Math')
    ping.operation='SINE'
    link(warp,ping.inputs[0],'Value')
    band=mathnode('GREATER_THAN',ping,0.81)
    swatch=node('MixRGB')
    link(band,swatch.inputs[0])
    swatch.inputs[1].default_value=(0.86,0.76,0.61,1)
    swatch.inputs[2].default_value=(0.31,0.053,0.012,1)
    link(swatch,face.inputs['Base Color'])
bpy.ops.mesh.primitive_plane_add(size=2500, location=(0,0,-0.06))
floor=bpy.context.object
floor.is_shadow_catcher=True
def point(obj,at):
    obj.rotation_euler=(Vector(at)-obj.location).to_track_quat('-Z','Y').to_euler()
def light(pos,size,brightness,tint):
    bpy.ops.object.light_add(type='AREA',location=pos)
    a=bpy.context.object
    a.data.shape='DISK'
    a.data.size=size
    a.data.energy=brightness
    a.data.color=tint
    point(a,(0,0,30))
light((-85,-120,225),155,465000,(1,.94,.88))
light((170,-55,105),150,113000,(.88,.93,1))
light((45,120,170),105,317000,(1,.93,.84))
yaw=math.radians(26)
tilt=math.radians(22)
v=Vector([math.sin(yaw)*math.cos(tilt),-math.cos(yaw)*math.cos(tilt),math.sin(tilt)])
target=Vector((0,0,33))
bpy.ops.object.camera_add(location=target+v*400)
cam=bpy.context.object
point(cam,target)
cam.data.type='ORTHO'
cam.data.ortho_scale=185
cam.data.clip_end=1000
s.camera=cam
bpy.context.view_layer.update()
def projected(p):
    v=world_to_camera_view(s,cam,Vector(p))
    return [round(v.x*1000,2),round((1-v.y)*800,2)]
pts=[[0,0,0],[56,-35,0],[-56,-35,0],[56,35,0],[-56,35,0],[0,0,84],[0,-21.5,53],[0,0,53],[-16,-18.5,53],[16,-18.5,53]]
data={'camera':list(cam.location),'scale':cam.data.ortho_scale,'target':list(target),'projection':{str(p):projected(p) for p in pts}}
(home/(mode+'.json')).write_text(json.dumps(data))
s.render.filepath=str(home/(mode+'.png'))
s.render.image_settings.file_format='PNG'
s.render.image_settings.color_mode='RGBA'
bpy.ops.render.render(write_still=True)
if width>=1400:
    s.render.image_settings.file_format='WEBP'
    s.render.image_settings.quality=95
    s.render.image_settings.color_mode='RGBA'
    bpy.data.images['Render Result'].save_render(str(home.parent/'public'/'assets'/(mode+'.webp')),scene=s)
