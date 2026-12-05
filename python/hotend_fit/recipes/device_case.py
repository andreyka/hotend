"""Device case: a lip holds it (fit "hold"); TPU stretches on, PLA/PETG spring
on corner cuts, ABS/ASA need a split frame.
Tags: phone case, grip, lip
"""

from build123d import *

from hotend_fit import cards

PARAMS = {"lip": {
    "default": 1.4, "min": 1.25, "max": 1.8, "provenance": "guessed", "label": "Lip (measure)"}}
CONTRACT = {"name": "case", "parts": ["case"], "requirements": [
    {"id": "grip", "kind": "reference_fit", "reference": "sample_phone",
     "fit_class": "hold", "params": ["lip"], "provenance": "guessed"},
    {"id": "heat", "kind": "heat_limit", "place": "indoors", "place_from": "assumed",
     "provenance": "guessed"}]}
USE = {"kind": "case", "holds": "sample_phone", "characteristics": [
    {"id": "grips", "what": "The lip keeps the phone in", "feature": "lip",
     "proof": {"requirement": "grip", "aspect": "hold"}},
    {"id": "comes_out", "what": "The phone comes out by hand", "feature": "lip",
     "proof": {"requirement": "grip", "aspect": "way_out"}},
    {"id": "openings_free", "what": "Buttons and camera stay free", "feature": "openings",
     "proof": {"requirement": "grip", "aspect": "keep_outs"}},
    {"id": "takes_heat", "what": "Keeps its shape where it is used", "feature": "walls",
     "proof": {"requirement": "heat"}}], "caveats": [
    {"id": "stiff_lip", "what": "A stiff lip cracks", "handled_by": "comes_out"},
    {"id": "loose_over_time", "what": "TPU grows loose", "accepted": "reprinted when loose"},
    {"id": "lip_overhang", "what": "The lip overhangs", "accepted": "a short overhang"},
    {"id": "heat_softens", "what": "PLA softens in heat", "handled_by": "takes_heat"}],
    "material": {"TPU": {"way": "stretch", "why": "soft"}, "PLA": {
        "way": "spring_cuts", "why": "stiff"}, "PETG": {"way": "spring_cuts", "why": "stiff"}}}
TEST_PIECES = {"lip": {"part": "case", "tests": ["grip"], "box": {
    "center": [40, 40, 10], "size": [8, 30, 8]}}}


def build(p, ctx):
    ph = ctx.component("sample_phone")
    pk = ph.reference.pocket("hold", ctx=ctx, name="phone")
    soft = ctx.fit.material.flexible
    case = pk.cut(Pos(0, 0, -1.6) * pk.room(offset=pk.offset + 1.2, top=3.2))
    case -= pk.room(offset=pk.offset - p.lip * (1 if soft else 0.66), top=4)
    for f in ("side_button", "mode_button", "volume_up", "volume_down", "camera_plateau"):
        case -= ph.feature(f).opening(ctx, "loose", reach=4)
    if not soft:
        case = cards.spring_lip(pk, 1.2, cut_depth=12, ctx=ctx).apply_a(case)
    return {"case": case}
