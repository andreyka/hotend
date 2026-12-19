"""Offline adapter for Hotend's existing two-body checks.

Only a complete supported set of targets can pass. A witnessed violation can
fail a partial check. In particular, clear motion samples do not establish a
specified section, and a nearest gap need not bound the gap on every side.
"""

from __future__ import annotations

import re

from hotend_engine.bores import full_journals
from hotend_engine.checks.assembly import check_mates
from hotend_engine.checks.base import CheckEnv
from hotend_engine.checks.functional import interface
from hotend_engine.context import BuildContext
from hotend_engine.measure import run_queries
from hotend_engine.parts import NamedPart, summarize
from hotend_engine.request import CheckOptions
from hotend_fit.contract import Assembly, FunctionalInterface, Mate

_EPS = 1e-5  # mm, numerical allowance on nominal CAD dimensions
_RADIAL = {"min_radial_clearance", "max_radial_clearance"}


def _gap_bounds(q, kind):
    low, high = f"min_{kind}_clearance", f"max_{kind}_clearance"
    if low in q and high in q:
        return {"min_gap_mm": q[low], "max_gap_mm": q[high]}
    return {}


def _shaft_length(text, name, width):
    """Read explicit stock length or symmetric projection, in mm."""
    number = r"(\d+(?:\.\d+)?)\s*mm"
    length = re.search(rf"{number}\s+long\s+{re.escape(name)}\b", text)
    if length:
        return float(length[1])
    extension = re.search(
        rf"\b{re.escape(name)}\s+(?:projects|extends)\s+{number}\s+"
        r"(?:past|beyond) (?:each|either) (?:end|face)", text)
    if extension:
        return width + 2 * float(extension[1])
    return None


def _stock(part, side, height, top, faces, *, round_stock):
    """Compare the engine's part summary and, if turned, complete outer journal."""
    info = summarize(part)
    box = info["bbox"]
    for bound, z, sign in (("min", top - height, -1), ("max", top, 1)):
        target = (sign * side / 2, sign * side / 2, z)
        if any(abs(a - b) > _EPS for a, b in zip(box[bound], target, strict=True)):
            return False
    # A split wall or additional detail lies outside this adapter's scope.
    if info["faces"] != faces or not info["is_manifold"]:
        return None
    if round_stock:
        journals = list(full_journals(part.shape))
        if len(journals) != 1:
            return None
        axis, origin, diameter, lo, hi = journals[0]
        return axis == 2 and max(abs(origin[0]), abs(origin[1]), abs(diameter - side),
                                 abs(lo - (top - height)), abs(hi - top)) <= _EPS
    return True


def _round_fit(env, spec, text, targets):
    """Resolve only centered round stock and flush inserts with complete walls."""
    q = spec["requirements"]
    a, b = env.parts
    features = tuple(spec["features"])
    if spec["axis"] != "z" or "origin as the center" not in text or not _RADIAL <= q.keys():
        return None
    if spec["kind"] == "free_rotation" and features == ("round_bore", "round_shaft"):
        needed = {a.name + "_diameter", b.name + "_diameter", "width"}
        if not needed <= targets.keys() <= needed | {"bore_diameter"} or q.keys() != _RADIAL:
            return None
        width = targets["width"]
        length = _shaft_length(text, b.name, width)
        if length is None:
            return None
        pin, socket, station = b, a, 0.0
        stock = [
            _stock(a, targets[a.name + "_diameter"], width, width / 2, 4, round_stock=True),
            _stock(b, targets[b.name + "_diameter"], length, length / 2, 3, round_stock=True),
        ]
    elif spec["kind"] == "seat" and features == ("cylindrical_insert", "blind_pocket"):
        needed = {a.name + "_diameter", b.name + "_side", b.name + "_thickness"}
        if targets.keys() != needed or q.keys() != _RADIAL | {"seat_depth", "min_floor"}:
            return None
        if "flush" not in text or "square" not in text:
            return None
        width, thickness = q["seat_depth"], targets[b.name + "_thickness"]
        pin, socket, station = a, b, -width / 2
        stock = [
            _stock(a, targets[a.name + "_diameter"], width, 0, 3, round_stock=True),
            _stock(b, targets[b.name + "_side"], thickness, 0, 8, round_stock=False),
            thickness - width >= q["min_floor"] - _EPS,
        ]
    else:
        return None
    if False in stock:
        return False
    env.assembly = Assembly(mates={pin.name: Mate(
        mate=socket.name, pin_at=(0, 0, station), tolerance_mm=_EPS,
        min_engagement_mm=width)})
    result, = check_mates(env)
    data = result.data
    if "radial_gap_mm" not in data or data.get("could_not_run"):
        return None
    gap = data["radial_gap_mm"]
    if not q["min_radial_clearance"] - _EPS <= gap <= q["max_radial_clearance"] + _EPS:
        return False
    if ("bore_diameter" in targets and
            abs(data["bore_diameter_mm"] - targets["bore_diameter"]) > _EPS):
        return False
    if None in stock or result.status != "pass":
        return None
    return True


def check(brief, parts):
    spec, = brief["interfaces"]
    if spec["hardware"]:
        # With the fastener intentionally absent a free joint may be correct.
        return "unverified"
    names = (spec["moving"], spec["fixed"])
    env = CheckEnv([NamedPart(n, parts[n], "") for n in names],
                   BuildContext(None, None, None), CheckOptions())
    kind, axis, q = spec["kind"], spec["axis"], spec["requirements"]
    text = brief["text"].lower()

    def probe(behavior, **kwargs):
        req = FunctionalInterface(id="joint", provenance="standard", kind="interface",
                                  between=names, behavior=behavior, axis=axis, **kwargs)
        met, _, _ = interface(env, req)
        return met

    origin = (0, 0, 0) if "origin as the center" in text else None
    if kind == "free_rotation":
        plain = tuple(spec["features"]) == ("round_bore", "round_shaft")
        gaps = _gap_bounds(q, "radial") if plain else {}
        met = probe(kind, origin=origin, **gaps)
    elif (kind == "seat" and axis == "z" and "seat_depth" in q and "top at z=0" in text
          and origin and tuple(spec["features"]) == ("cylindrical_insert", "blind_pocket")):
        met = probe(kind, seat_at=(0, 0, -q["seat_depth"]), gap_mm=0, tolerance_mm=_EPS)
    elif kind == "drive" and "max_lash_deg" in q:
        met = probe(kind, origin=origin, max_play_deg=q["max_lash_deg"])
        # A through socket without axial contacts has a necessary side-gap bound.
        gaps = _gap_bounds(q, "side")
        if gaps and "through socket" in text:
            query = {"kind": "distance", "a": {"part": names[0]}, "b": {"part": names[1]}}
            row, = run_queries(env.parts, (query,))
            if row["ok"] and not (
                    gaps["min_gap_mm"] - _EPS <= row["distance"] <= gaps["max_gap_mm"] + _EPS):
                return "fail"
    elif kind == "slide" and "travel" in q:
        # An open guide can intentionally touch its floor.
        gaps = _gap_bounds(q, "side") if "closed" in text else {}
        checks = [probe(kind, travel_mm=sign * q["travel"], **gaps) for sign in (-1, 1)]
        return "fail" if False in checks else "unverified"
    elif kind == "retention" and axis == "z" and q.get("axial_play"):
        direction = re.search(r"\b(up|down)ward\b", text)
        if not direction:
            return "unverified"
        play = q["axial_play"] * (-1 if direction[1] == "down" else 1)
        met = probe("slide", travel_mm=play)
        if met:
            # Probe beyond the specified free stroke. A stop witness alone
            # cannot certify the shoulder dimensions or the full pin profile.
            met = probe(kind, travel_mm=2 * play)
    else:
        return "unverified"

    if met is False:
        return "fail"
    if met is None or brief["defaults"]:
        return "unverified"
    targets = brief["parameters"] | brief["changes"]
    if any(targets.get(k) != brief["parameters"].get(k) or k not in targets
           for k in brief["locks"]):
        return "unverified"
    complete = _round_fit(env, spec, text, targets)
    return {True: "pass", False: "fail", None: "unverified"}[complete]
