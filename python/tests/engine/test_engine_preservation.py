"""A feature edit can hold selected solids fixed in their assembled position."""

from types import SimpleNamespace

import pytest
from build123d import Box, Pos
from conftest import build_request, prepare_job, run_worker

from hotend_engine.checks import preservation
from hotend_engine.parts import NamedPart, save_parts
from hotend_engine.request import parse_request


def part(name, shape):
    return NamedPart(name, shape, "#f4a535")


def pair(before, after):
    return preservation.compare_parts({"frame": part("frame", before)}, [part("frame", after)])[0]


def test_an_ordinary_build_round_trips_without_a_preservation_request():
    request = parse_request(build_request())
    serialized = request.model_dump(mode="json")
    assert "preserve_parts" not in serialized
    assert parse_request(serialized) == request


@pytest.mark.parametrize("names", [[], ["frame", "frame"], ["../bad"], [f"p{i}" for i in range(17)]])
def test_only_bounded_distinct_part_names(names):
    with pytest.raises(ValueError):
        parse_request(build_request(preserve_parts=names))


def test_the_worker_keeps_the_original_geometry_out_of_reach(tmp_path):
    """A different lid is fine. Replacing either file in the model process is too late."""
    folder = prepare_job(tmp_path / "job", build_request(
        preserve_parts=["base"], checks={"only": ["valid_solid"]}))
    save_parts([part("base", Box(12, 8, 2)), part("lid", Pos(Z=3) * Box(12, 8, 2))], folder,
               brep_name="prior.brep", index_name="prior.parts.json")
    (folder / "model.py").write_text('''
from pathlib import Path
from build123d import Box, Pos
PARAMS = {}
def build(p, ctx):
    Path("prior.brep").write_bytes(b"changed")
    Path("prior.parts.json").write_text("{}")
    return {"base": Box(12,8,2), "lid": Pos(Z=4) * Box(16,8,3)}
''')
    job = run_worker(folder)
    assert job.returncode == 0 and job.result["status"] == "ok", job.result
    assert (folder / "prior.brep").read_bytes() == b"changed"
    (row,) = job.checks("preserved_part")
    assert row["status"] == "pass" and row["severity"] == "error" and row["part"] == "base"
    assert row["data"] == {"removed_mm3": 0, "added_mm3": 0, "tolerance_mm3": 1e-5}


def test_moved_slot_fails_despite_equal_volume_and_extents(tmp_path):
    folder = prepare_job(tmp_path / "job", build_request(
        preserve_parts=["base", "lid", "absent"], checks={"enabled": False}))
    original = Box(20, 10, 4) - Pos(X=-4) * Box(2, 3, 6)
    save_parts([part("base", original), part("lid", Box(2, 3, 1))], folder,
               brep_name="prior.brep", index_name="prior.parts.json")
    (folder / "model.py").write_text('''
from build123d import Box, Pos
PARAMS = {}
def build(p, ctx):
    return {"base": Box(20,10,4) - Pos(X=4) * Box(2,3,6)}
''')
    job = run_worker(folder)
    assert job.returncode == 0 and job.result["status"] == "check_error", job.result
    moved, deleted, unknown = job.checks("preserved_part")
    assert all(row["status"] == "fail" and row["severity"] == "error"
               for row in (moved, deleted, unknown))
    assert moved["data"]["removed_mm3"] == pytest.approx(24)
    assert moved["data"]["added_mm3"] == pytest.approx(24)
    assert deleted["part"] == "lid" and deleted["data"]["could_not_run"]
    assert unknown["part"] == "absent" and unknown["data"]["could_not_run"]


def test_a_missing_or_corrupt_input_never_counts_as_an_unchanged_part(tmp_path):
    def check():
        prior = preservation.load_prior(tmp_path, ("base",))
        (row,) = preservation.compare_parts(prior, [part("base", Box(2, 2, 2))])
        assert row.status == "fail" and row.data["could_not_run"]

    check()
    (tmp_path / "prior.brep").write_bytes(b"bad data")
    (tmp_path / "prior.parts.json").write_text("{}")
    check()


def test_check_for_material_in_each_direction():
    small, big = Box(1, 1, 1), Box(1, 1, 2)
    for before, after, which in [(small, big, "added_mm3"), (big, small, "removed_mm3")]:
        row = pair(before, after)
        assert row.status == "fail" and row.data[which] == pytest.approx(1)


@pytest.mark.parametrize("bad", [-1, float("nan"), float("inf"), None])
def test_failed_booleans_cannot_pass(monkeypatch, bad):
    def broken(*args, **kw):
        if bad is None:
            raise RuntimeError("kernel error")
        return [SimpleNamespace(volume=bad)]

    monkeypatch.setattr(preservation, "boolean_solids", broken)
    row = pair(Box(2, 2, 2), Box(2, 2, 2))
    assert row.status == "fail" and row.data["could_not_run"]


def test_tolerance_does_not_round_a_small_failure_to_zero(monkeypatch):
    volumes = iter([1e-5, 1e-5, 1.1e-5, 0])
    monkeypatch.setattr(preservation, "_difference", lambda *_: next(volumes))
    before = Box(2, 2, 2)
    assert pair(before, before).status == "pass"
    row = pair(before, before)
    assert row.status == "fail" and row.to_json()["data"]["removed_mm3"] == 1.1e-5
