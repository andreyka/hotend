"""Bind on-demand STEP verification to the saved contract and imported assembly."""

import hashlib
import json

import pytest
from build123d import Box, Cylinder, Pos

from hotend_engine import step_interfaces
from hotend_engine.checks import CheckEnv, run_checks
from hotend_engine.context import BuildContext
from hotend_engine.export import write_step
from hotend_engine.parts import NamedPart, save_parts
from hotend_engine.readback import read_back
from hotend_engine.request import CheckOptions, parse_request
from hotend_engine.worker import run_readback
from hotend_fit.contract import parse_contract


def assembly(gap=0.125):
    return [NamedPart("base", Box(10, 10, 4), "#111111"),
            NamedPart("arm", Pos(2, 0, 3 + gap) * Box(4, 6, 2), "#eeccaa")]


def saved_target(parts, *, req=None):
    req = req or {"id": "mount", "kind": "interface", "between": ["arm", "base"], "behavior": "seat",
           "seat_at": [1, 0, 2], "gap_mm": 0.125, "tolerance_mm": 1.2345678901234567e-6,
           "provenance": "measured"}
    contract = parse_contract({"name": "Test", "parts": ["base", "arm"], "requirements": [req]})
    check, = run_checks(CheckEnv(parts, BuildContext(None, None, None),
                                 CheckOptions(only=["contract"]), contract=contract))
    data = check.to_json()["data"]
    return {k: data[k] for k in ("requirement", "parts", "target_sha256", "interface_target", "met")}


def request(*targets):
    return parse_request({"op": "readback", "interfaces": list(targets)})


@pytest.mark.parametrize(("gap", "met"), [(0.125, True), (0.25, False)])
def test_worker_rechecks_explicit_target_and_preserves_build_failures(tmp_path, gap, met):
    parts = assembly(gap)
    save_parts(parts, tmp_path)
    target = saved_target(parts)
    assert target["met"] is met
    raw = target["interface_target"]
    assert json.loads(raw)["tolerance_mm"] == 1.2345678901234567e-6
    row, = run_readback(request(target), tmp_path, {})["checks"]
    assert row["status"] == "pass" and row["id"] == "exported_files"
    replay, = row["data"]["step_interfaces"]
    assert replay["parts"] == ["arm", "base"]
    assert replay["target_sha256"] == target["target_sha256"]
    assert replay["declaration_sha256"] == hashlib.sha256(raw.encode()).hexdigest()
    assert replay["build_met"] is replay["met"] is met
    assert replay["comparison"] == "same"
    if met:
        assert replay["measurements"]["actual_gap_mm"] == pytest.approx(gap)
    else:
        assert "missed" in row["message"]


@pytest.mark.parametrize("flat, expected", [(3.1, True), (3.45, False), (None, False)])
def test_centered_play_is_rechecked_on_imported_shaft_and_hub(tmp_path, flat, expected):
    def profile(r, x, h):
        body = Cylinder(r, h)
        return body if x is None else body - Pos(x + 6, 0, 0) * Box(12, 24, 26)

    parts = [NamedPart("base", Cylinder(10, 8) - profile(4.1, flat, 12), "#111111"),
             NamedPart("arm", profile(4, 3, 16), "#eeeeee")]
    save_parts(parts, tmp_path)
    target = saved_target(parts, req={
        "id": "drive", "kind": "interface", "between": ["arm", "base"],
        "behavior": "drive", "max_play_deg": 5, "provenance": "measured",
    })
    assert target["met"] is expected
    row, = run_readback(request(target), tmp_path, {})["checks"]
    check, = row["data"]["step_interfaces"]
    assert check["comparison"] == "same" and check["met"] is expected, check
    assert check["measurements"]["drive_profile"]["profile"] == "D"


def test_replay_measures_the_imported_solids_and_detects_loss_of_a_seat(tmp_path):
    original = assembly()
    target = saved_target(original)
    write_step(assembly(0.25), tmp_path / "staged.step")
    row = read_back(original, tmp_path, request(target).interfaces)
    assert row.status == "fail" and "could_not_run" not in row.data
    assert row.data["formats"] == {"step": "fail", "threemf": "pass"}
    replay, = row.data["step_interfaces"]
    assert replay["comparison"] == "changed"
    assert replay["build_met"] and replay["met"] is False
    assert any("interface 'mount' changed" in line for line in row.data["differences"])


@pytest.mark.parametrize("failure", ["target", "id", "parts", "hash", "duplicate", "build",
                                    "invalid_json", "inconclusive", "exception"])
def test_missing_or_misbound_evidence_keeps_step_unverified(tmp_path, failure, monkeypatch):
    parts = assembly()
    target = saved_target(parts)
    if failure == "target":
        changed = {**json.loads(target["interface_target"]), "tolerance_mm": 0.01}
        target["interface_target"] = json.dumps(changed)
    elif failure == "id":
        target["requirement"] = "other"
    elif failure == "parts":
        target["parts"].reverse()
    elif failure == "hash":
        target["target_sha256"] = "0" * 64
    elif failure == "build":
        target["met"] = None
    elif failure == "invalid_json":
        target["interface_target"] = "{"
    elif failure in ("exception", "inconclusive"):
        def unavailable(*args):
            if failure == "exception":
                raise RuntimeError("kernel")
            return None, "no reliable measurement", {}
        monkeypatch.setattr(step_interfaces, "interface", unavailable)
    req = request(target, target) if failure == "duplicate" else request(target)
    row = read_back(parts, tmp_path, req.interfaces)
    assert row.status == "fail" and row.data["could_not_run"] is True
    assert row.data["formats"] == {"step": "unverified", "threemf": "pass"}
    assert all(r["comparison"] == "unverified" for r in row.data["step_interfaces"])


def test_defaults_and_request_limits():
    assert parse_request({"op": "readback"}).interfaces == ()
    target = saved_target(assembly())
    with pytest.raises(ValueError):
        request(*([target] * 7))
    for bad in ({"interface_target": "x" * 8193}, {"met": 1}, {"unknown": 2}):
        with pytest.raises(ValueError):
            request({**target, **bad})


@pytest.mark.parametrize("intent,expected", [("drive", False), ("free_rotation", True)])
def test_inferred_replay_keeps_its_identity_without_making_a_contract(tmp_path, intent, expected):
    from hotend_engine.checks.functional import screen_intent

    parts = [NamedPart("shaft", Cylinder(4, 16), "#111111"),
             NamedPart("wheel", Cylinder(10, 8) - Cylinder(4.1, 12), "#eeeeee")]
    env = CheckEnv(parts, BuildContext(None, None, None), CheckOptions(interface_intent=intent))
    probe, = screen_intent(env)
    data = probe.to_json()["data"]
    assert data["met"] is expected and data["scope"] == "inferred" and "target_sha256" not in data
    target = {**data["replay"], "parts": data["parts"], "met": data["met"]}
    assert target["requirement"] == "inferred"
    assert json.loads(target["interface_target"])["provenance"] == "guessed"
    save_parts(parts, tmp_path)
    row, = run_readback(request(target), tmp_path, {})["checks"]
    replay, = row["data"]["step_interfaces"]
    assert replay["met"] is expected and replay["comparison"] == "same"
    assert replay["target_sha256"] == target["target_sha256"]


def test_rotation_engagement_survives_a_step_roundtrip(tmp_path):
    parts = [NamedPart("arm", Cylinder(4, 12), "#111111"),
             NamedPart("base", Cylinder(10, 8) - Cylinder(4.2, 12), "#eeeeee")]
    target = saved_target(parts, req={
        "kind": "interface", "id": "bearing", "between": ["arm", "base"],
        "behavior": "free_rotation", "min_engagement_mm": 7.5, "provenance": "measured",
    })
    assert target["met"] is True
    save_parts(parts, tmp_path)
    row, = run_readback(request(target), tmp_path, {})["checks"]
    replay, = row["data"]["step_interfaces"]
    assert replay["comparison"] == "same" and replay["met"] is True
    assert replay["measurements"]["engagement_mm"] == pytest.approx(8)


def test_thin_stop_is_rechecked_on_imported_solid(tmp_path):
    parts = [NamedPart("arm", Box(0.05, 2, 2), "#111111"),
             NamedPart("base", Pos(0.5, 0, 0) * Box(0.04, 5, 5), "#eeeeee")]
    target = saved_target(parts, req={
        "kind": "interface", "id": "stop", "between": ["arm", "base"],
        "behavior": "retention", "axis": "x", "travel_mm": 16, "provenance": "measured",
    })
    assert target["met"] is True
    save_parts(parts, tmp_path)
    row, = run_readback(request(target), tmp_path, {})["checks"]
    replay, = row["data"]["step_interfaces"]
    assert replay["comparison"] == "same" and replay["met"] is True
    assert replay["measurements"]["first_obstruction"] == pytest.approx(0.5)



@pytest.mark.parametrize("offset", [0, 0.09])
def test_recheck_measures_both_gaps_on_the_imported_profile(tmp_path, offset):
    def parts(y):
        return [NamedPart("base", Box(18, 14, 10) - Box(20, 4.5, 4.5), "#123456"),
                NamedPart("arm", Pos(0, y, 0) * Box(6, 4, 4), "#987654")]

    original = parts(0)
    target = saved_target(original, req={
        "id": "guide", "kind": "interface", "between": ["arm", "base"],
        "behavior": "slide", "axis": "x", "travel_mm": 3, "provenance": "guessed",
        "profile_limits": {"side_gap": [0.15, 0.3]},
    })
    assert target["met"] is True
    write_step(parts(offset), tmp_path / "staged.step")
    row = read_back(original, tmp_path, request(target).interfaces)
    replay, = row.data["step_interfaces"]
    assert replay["comparison"] == ("changed" if offset else "same")
    assert replay["measurements"]["profile_mm"]["side_gap"] == pytest.approx(
        [0.25 - offset, 0.25 + offset])


def test_replay_detects_a_remote_pivot_after_the_bore_and_pin_move(tmp_path):
    def pair(x, offset):
        return [NamedPart("arm", Pos(x + offset, 0, 0) * Cylinder(4, 16), "#111111"),
                NamedPart("base", Pos(x, 0, 0) * (Cylinder(10, 8) - Cylinder(4.1, 12)), "#eeeeee")]

    original = pair(2, 0)
    target = saved_target(original, req={
        "id": "drive", "kind": "interface", "between": ["arm", "base"],
        "behavior": "drive", "origin": [2, 0, 0], "max_play_deg": 10, "provenance": "measured",
    })
    assert target["met"] is False  # The smooth round profiles cannot drive one another.
    write_step(pair(0, 0.05), tmp_path / "staged.step")
    row = read_back(original, tmp_path, request(target).interfaces)
    assert row.data["formats"] == {"step": "fail", "threemf": "pass"}
    replay, = row.data["step_interfaces"]
    assert replay["comparison"] == "unverified" and replay["met"] is None
    conflict = replay["measurements"]["axis_conflict"]
    assert conflict["pin_offset_mm"] == pytest.approx(1.95)
    assert conflict["bore_offset_mm"] == pytest.approx(2)
