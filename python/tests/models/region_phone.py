"""A synthetic back plate under the invented sample_phone, for region test pieces: a plate
90 x 140 x 2 mm, 1 mm below the phone's back, with the camera plateau's opening cut through
it. `shift` moves the phone and the plate together along Y."""

from build123d import Align, Box, Pos

PARAMS = {
    "shift": {"default": 0.0, "min": -10.0, "max": 10.0, "unit": "mm",
              "label": "Shift", "provenance": "style"},
}
TEST_PIECES = {"camera": {"part": "back", "around": "sample_phone.camera_plateau",
                          "label": "Camera opening"}}


def build(p, ctx):
    phone = ctx.component("sample_phone")
    pocket = phone.reference.pocket("cradle", ctx=ctx, name="phone")
    at = Pos(0, p.shift, 0)
    pocket.place(at=at)
    plateau = phone.feature("camera_plateau")
    back = Pos(0, p.shift, -1) * Box(90, 140, 2, align=(Align.CENTER, Align.CENTER, Align.MAX))
    back -= at * plateau.opening(ctx, "loose", reach=10)
    return {"back": back}
