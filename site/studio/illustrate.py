import build123d as b
import math, json, os
from pathlib import Path
os.chdir(Path(__file__).parent)
part=b.import_step('../public/assets/bearing-mount.step')
assert len(part.solids())==1
print(part.bounding_box(),part.volume)
assert abs(part.volume-198892.12)<0.02
b.export_stl(part,'../public/assets/block.stl',tolerance=0.06,angular_tolerance=0.162)
section=part - b.Pos(45,-45,40)*b.Box(90,90,100)
b.export_stl(section,'section.stl',tolerance=0.008,angular_tolerance=0.07)
camera=json.loads(Path('test.json').read_text())
edges,hidden=part.project_to_viewport(viewport_origin=camera['camera'],look_at=camera['target'])
print('Edge counts',len(edges),len(hidden))
def make(items):
    pts=[]
    paths=[]
    for e in items:
        if e.length < 0.01:continue
        count=1 if e.geom_type==b.GeomType.LINE else max(4,min(160,int(e.length*1.6)))
        xyz=e.positions([i/count for i in range(count+1)])
        locs=[(500+1000*p.X/185,400-1000*p.Y/185) for p in xyz]
        pts.extend(locs)
        paths.append("M"+" ".join(f'{x:.1f},{y:.1f}' for x,y in locs))
    print(min(p[0] for p in pts),max(p[0] for p in pts),min(p[1] for p in pts),max(p[1] for p in pts))
    return ''.join(paths)
svg='<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1000 800" fill="none" stroke-linejoin="round" stroke-linecap="round">'
svg+='<path stroke="#889098" stroke-width="1.15" stroke-dasharray="4 7" opacity=".58" d="'+make(hidden)+'"/>'
svg+='<path stroke="#1e2529" stroke-width="1.95" d="'+make(edges)+'"/></svg>'
Path('../public/assets/drawing.svg').write_text(svg)
