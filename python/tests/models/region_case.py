"""A synthetic case for region test pieces: a shell 100 x 60 x 10 mm, open at the top, with a
2 mm wall and an opening 20 mm high through its floor whose width `cam_w` is a guess (the
floor's thickness is measured). The tests write TEST_PIECES into their copy
(tests/engine/test_engine_region_pieces.py, the core's core_flow.rs and hotend-slicer's
print_flow.rs)."""

from build123d import Align, Box, Pos

PARAMS = {
    "cam_w": {"default": 60.0, "min": 40.0, "max": 80.0, "unit": "mm",
              "label": "Camera width", "provenance": "guessed"},
    "floor": {"default": 2.0, "min": 1.5, "max": 4.0, "unit": "mm",
              "label": "Floor", "provenance": "measured"},
}
BOTTOM = (Align.CENTER, Align.CENTER, Align.MIN)
# TEST_PIECES


def build(p, ctx):
    case = Box(100, 60, 10, align=BOTTOM)
    case -= Pos(0, 0, p.floor) * Box(96, 56, 10, align=BOTTOM)
    case -= Pos(0, 0, -1) * Box(p.cam_w, 20, 4, align=BOTTOM)
    return {"case": case}
