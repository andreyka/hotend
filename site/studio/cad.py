from pathlib import Path
import sys,os
import build123d as b
sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "public" / "assets"))
from bearing import build, PARAMS
os.chdir(Path(__file__).parent)
part=build({key:v['default'] for key,v in PARAMS.items()},None)
print('Valid',part.is_valid, 'solids',len(part.solids()), 'volume',part.volume, part.bounding_box())
assert part.is_valid and len(part.solids())==1
b.export_stl(part,'block.stl',tolerance=0.008,angular_tolerance=0.07)
b.export_step(part,'block.step')
