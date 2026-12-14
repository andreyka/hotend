"""Threaded pair: a custom screw and matching through nut for a fit trial.

Use for printed parts with a common axis. Pitch separates adjacent crests. Lead
is pitch times the number of starts. The symmetric profile has flat roots and
crests. Angle is the included flank angle in degrees. Use hand="left" for a
left-hand thread. Both parts print upright, on separate spots on the bed.
The fit resolver supplies radial clearance. No card verifies this joint.
Test the pair in your material before committing to the full part.
Tags: thread, threaded pair, screw, nut, helix, lead, pitch, multi-start
"""

from build123d import Pos

from hotend_fit.threads import ThreadSpec, check_pair, threaded_pair

PARAMS = {
    "major": {"default": 14.0, "unit": "mm", "label": "Nominal diameter", "provenance": "style"},
    "pitch": {"default": 4.0, "unit": "mm", "label": "Axial pitch", "provenance": "style"},
    "starts": {"default": 1, "unit": "count", "label": "Thread starts", "provenance": "style"},
    "wall": {"default": 3.0, "unit": "mm", "label": "Sleeve wall", "provenance": "style"},
}
USE = {"kind": "other", "purpose": "Test a printed screw and sleeve", "characteristics": [
    {"id": "mate", "what": "The rod screws into the sleeve", "feature": "Matching helical flanks",
     "proof": {"cannot_check": "The CAD samples cannot verify printed clearance. Test the pair."}},
]}
PRINT = {"rod": {"up": "+z"}, "sleeve": {"up": "+z"}}


def build(p, ctx):
    spec = ThreadSpec(major=p.major, pitch=p.pitch, starts=p.starts, hand="right",
                      length=2 * p.pitch, depth=0.225 * p.pitch, crest=0.225 * p.pitch, angle=100)
    fit = ctx.fit.clearance("loose", p.major)
    pair = threaded_pair(spec, fit, wall=p.wall)
    # Check the assembled geometry first, then lay out two separate test pieces.
    check_pair(pair, spec, fit, wall=p.wall)
    spacing = p.major + fit.hole_delta - fit.peg_delta + p.wall + 5
    return {"rod": pair["rod"], "sleeve": Pos(spacing, 0, 0) * pair["sleeve"]}
