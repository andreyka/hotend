"""Build display meshes for the saved v0.1.2 designs without modifying the STEP files."""

from hashlib import sha256
import json
from pathlib import Path
import re

from build123d import import_step
import numpy as np

ROOT = Path(__file__).resolve().parent / "public/benchmarks"
FILES = ROOT / "latest-step"
MAX_BYTES = 25 * 1024 * 1024


def convert(path: Path) -> dict:
    raw = path.read_bytes()
    if not 0 < len(raw) < MAX_BYTES:
        raise ValueError(f"Check file size before publishing {path.name}")
    if re.search(rb"(?i)sk-ant-|/home/|[a-z]:[\\/]|/mnt/[a-z]/|[a-z0-9_.]+@[a-z0-9_.]+[.]", raw):
        raise ValueError(f"Review metadata for sensitive material in {path.name}")

    shape = import_step(path)
    bounds = shape.bounding_box()
    center = np.array(tuple(bounds.center()))
    solids = list(shape.solids())
    if not solids:
        raise ValueError(f"Expected solid bodies in {path.name}")

    # Store display triangles as little-endian float32 XYZ triples. A single
    # translation puts the orbit center at zero and preserves all body offsets.
    # The original STEP remains the source for dimension and volume metadata.
    triangles = []
    for solid in solids:
        vertices, faces = solid.tessellate(0.035, 0.13)
        xyz = np.array([tuple(v) for v in vertices]) - center
        triangles.append(xyz[faces].astype("<f4"))
    mesh = np.concatenate(triangles)
    if not mesh.size or mesh.nbytes >= MAX_BYTES or not np.isfinite(mesh).all():
        raise ValueError(f"Check display mesh for {path.name}")
    data = mesh.tobytes()
    path.with_suffix(".bin").write_bytes(data)
    return {
        "suite": path.parent.name,
        "id": path.stem,
        "sha256": sha256(raw).hexdigest(),
        "mesh_sha256": sha256(data).hexdigest(),
        "bounds_mm": [round(x, 4) for x in bounds.size],
        "volume_mm3": round(sum(s.volume for s in solids), 4),
        "solid_triangles": [len(t) for t in triangles],
    }


def main():
    data = json.loads((ROOT / "latest.json").read_text(encoding="utf8"))
    manifest = []
    for suite in ("internal", "cad_bench"):
        for case in data[suite]["cases"]:
            name = case["id"]
            if not re.fullmatch("[a-z0-9_]+", name):
                raise ValueError("Unexpected task identifier")
            path = FILES / suite / f"{name}.step"
            if path.is_file():
                print(f"Meshing {suite}/{name}", flush=True)
                manifest.append(convert(path))
    FILES.mkdir(exist_ok=True)
    (FILES / "index.json").write_text(
        json.dumps(manifest, allow_nan=False, indent=2) + "\n", encoding="utf8"
    )
    print(f"{len(manifest)} models ready")


if __name__ == "__main__":
    main()
