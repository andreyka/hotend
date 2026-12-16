"""Threaded pair: a custom screw and matching through nut for a fit trial.

Use for printed parts with a common axis. Pitch separates adjacent crests. Lead
is pitch times the number of starts. The symmetric profile has flat roots and
crests. Angle is the included flank angle in degrees. Use hand="left" for a
left-hand thread. Both parts print upright, on separate spots on the bed.
The fit resolver supplies radial clearance. Use read_docs "thread_pair contract"
to check the finished parts independently. Here the working midpoints are
[0, 0, p.pitch] and [spacing, 0, p.pitch] after layout. Test the pair in your
material before committing to the full part.

For an asymmetric buttress profile replace the spec below with:
    spec = ThreadSpec(major=p.major, pitch=p.pitch, length=2*p.pitch,
                      starts=p.starts, depth=0.3*p.pitch, crest=0.2*p.pitch,
                      flank_runs=(0.4*p.pitch, 0.1*p.pitch))
The runs are axial distances along +Z from root to crest and back. With
two starts and 4 mm pitch one turn moves 8 mm. Steep flanks can have much
less normal clearance than the radial gap. For more room, try adding
flank_relief=0.05 to both threaded_pair and check_pair. This widens the
female groove by 0.05 mm per side and adds axial play. Check separation.
For a custom long, fine screw, a twisted solid may take too long to check.
Try a closed axial tooth profile swept along a right- or left-handed helix
with a Frenet frame. Fuse the ridge into a cylinder with a small overlap.
Leave room at each end for runout. Preserve the specified pitch, lead,
diameters and working length, and check thin regions at both entries.
Tags: thread, threaded pair, screw, nut, helix, lead, pitch, multi-start, buttress, asymmetric, flank runs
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
    fit = ctx.fit.clearance("loose", spec.major)
    pair = threaded_pair(spec, fit, wall=p.wall)
    # Check the assembled geometry first, then lay out two separate test pieces.
    check_pair(pair, spec, fit, wall=p.wall)
    spacing = spec.major + fit.hole_delta - fit.peg_delta + p.wall + 5
    return {"rod": pair["rod"], "sleeve": Pos(spacing, 0, 0) * pair["sleeve"]}
