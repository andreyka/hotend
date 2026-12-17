"""Native editing source for a single model process.

The host stages one fixed file in the job root. Import it before any model
code can run, including on sweeps. Store only a frozen, unmeshed B-rep so
every call gets its own topology and reads nothing from the job folder.
"""

from __future__ import annotations

import io
import math
import os
import stat
from pathlib import Path
from typing import Any

from .errors import ModelError


def load_source_step(job_dir: Path) -> bytes | None:
    """Snapshot the optional input once, inside the model process."""
    path = job_dir / "source.step"
    try:
        info = path.lstat()
    except FileNotFoundError:
        return None
    except OSError as exc:
        raise ModelError("SourceStepError", "Cannot inspect the starting STEP.") from exc

    from .reference_io import MAX_STEP_BYTES

    if not stat.S_ISREG(info.st_mode) or info.st_nlink != 1:
        raise ModelError("SourceStepError", "The starting STEP must be a regular, unlinked file.")
    if not 0 < info.st_size <= MAX_STEP_BYTES:
        raise ModelError("SourceStepError", "The starting STEP must be nonempty and at most 64 MiB.")
    try:
        with path.open("rb") as handle:
            if not os.path.samestat(info, os.fstat(handle.fileno())):
                raise ModelError("SourceStepError", "The starting STEP changed while opening.")
            raw = handle.read(MAX_STEP_BYTES + 1)
        if len(raw) != info.st_size:
            raise ModelError("SourceStepError", "The starting STEP changed while reading.")
        return _to_brep(raw)
    except ModelError:
        raise
    except Exception as exc:  # OCCT raises several unrelated types for malformed geometry.
        raise ModelError("SourceStepError", "Cannot read the starting STEP as solid geometry.") from exc


def _closed_solids(root: Any) -> list[Any]:
    """Visit direct assembly children with cumulative locations. A recursive
    search for solids alone would silently drop separate sheets and curves."""
    from build123d import Solid
    from OCP.BRep import BRep_Tool
    from OCP.TopAbs import TopAbs_COMPOUND, TopAbs_COMPSOLID, TopAbs_SOLID
    from OCP.TopoDS import TopoDS, TopoDS_Iterator

    from .reference_io import MAX_OBJECTS

    required = ("The starting STEP must contain only closed solids. "
                "Remove separate surfaces, curves or points before importing.")
    pending, solids = [root], []
    while pending:
        shape = pending.pop()
        if shape.IsNull():
            raise ModelError("SourceStepError", required)
        if shape.ShapeType() in (TopAbs_COMPOUND, TopAbs_COMPSOLID):
            iterator = TopoDS_Iterator(shape)
            children = []
            while iterator.More():
                children.append(iterator.Value())
                iterator.Next()
            if not children:
                raise ModelError("SourceStepError", required)
            pending.extend(reversed(children))
            continue
        if shape.ShapeType() != TopAbs_SOLID:
            raise ModelError("SourceStepError", required)
        if len(solids) >= MAX_OBJECTS:
            raise ModelError("SourceStepError", f"The starting STEP exceeds {MAX_OBJECTS} solids.")
        solid = Solid(TopoDS.Solid(shape))
        shells = solid.shells()
        if not shells or not all(BRep_Tool.IsClosed_s(shell.wrapped) for shell in shells):
            raise ModelError("SourceStepError", required)
        volume = solid.volume
        if not solid.is_valid or not math.isfinite(volume) or volume <= 0:
            raise ModelError("SourceStepError", "The starting STEP contains an invalid solid.")
        solids.append(solid)
    return solids


def _to_brep(raw: bytes) -> bytes:
    from build123d import Compound
    from OCP.BinTools import BinTools, BinTools_FormatVersion
    from OCP.IFSelect import IFSelect_RetDone
    from OCP.STEPControl import STEPControl_Reader

    from .reference_io import MAX_COORDINATE_MM

    # Read only this stream. No external assembly files or mesh approximation.
    reader = STEPControl_Reader()
    if reader.ReadStream("source.step", io.BytesIO(raw)) != IFSelect_RetDone:
        raise ModelError("SourceStepError", "Cannot parse the starting STEP.")
    roots = reader.NbRootsForTransfer()
    if not roots or reader.TransferRoots() != roots:
        raise ModelError("SourceStepError", "Cannot transfer every root of the starting STEP.")
    solids = _closed_solids(reader.OneShape())
    # Flatten nested assemblies to their solids at world placements, without fusing.
    body = solids[0] if len(solids) == 1 else Compound(solids)
    box = body.bounding_box()
    if any(not math.isfinite(v) or abs(v) > MAX_COORDINATE_MM for v in (*box.min, *box.max)):
        raise ModelError("SourceStepError", "The starting STEP lies outside the coordinate limits.")
    snapshot = io.BytesIO()
    BinTools.Write_s(body.wrapped, snapshot, False, False,
                     BinTools_FormatVersion.BinTools_FormatVersion_CURRENT)
    return snapshot.getvalue()


def fresh_shape(snapshot: bytes) -> Any:
    from build123d import Compound
    from OCP.BinTools import BinTools
    from OCP.TopoDS import TopoDS_Shape

    shape = TopoDS_Shape()
    BinTools.Read_s(shape, io.BytesIO(snapshot))
    return Compound.cast(shape)
