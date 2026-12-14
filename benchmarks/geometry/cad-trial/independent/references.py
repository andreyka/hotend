"""Independent nominal models in millimetres, using only the four public design briefs.

https://raw.githubusercontent.com/CAD-bench/cad-bench/f1084c3d345f859ba48a4bd9d5c95bccca7dcb46/dataset/<id>/instruction.md

Run with build123d. Outputs go beside this file. The slot is interpreted as a
50 mm end-to-end racetrack. Its two radius-6 end centres are 38 mm apart.
"""

from math import cos, isclose, pi, sin
from pathlib import Path

from build123d import Plane, Solid, export_step, import_step


def box(length, width, height, bottom):
    return Solid.make_box(length, width, height, Plane((-length / 2, -width / 2, bottom)))


def cylinder(diameter, height, bottom=0, x=0, y=0):
    return Solid.make_cylinder(diameter / 2, height, Plane((x, y, bottom)))


def drill(stock, diameter, xy, height):
    """Extend tools 1 mm beyond both ends of the complete part."""
    tools = [cylinder(diameter, height + 2, -1, x, y) for x, y in xy]
    return stock.cut(*tools).clean()


def mounting_plate(x_inner=20):
    blank = box(100, 60, 12, 0)
    half_span = (50 - 12) / 2
    slot = box(2 * half_span, 12, 14, -1).fuse(
        cylinder(12, 14, -1, -half_span), cylinder(12, 14, -1, half_span)
    ).clean()
    holes = [(x, y) for x in (-40, -x_inner, x_inner, 40) for y in (-20, 20)]
    return drill(blank.cut(slot), 6, holes, 12)


def stepped_block(x_offset=15):
    stack = box(60, 40, 10, 0).fuse(box(40, 30, 10, 10), box(20, 20, 10, 20))
    holes = [(x, y) for x in (-x_offset, x_offset) for y in (-10, 10)]
    return drill(stack, 6, holes, 30)


def flange(r=15):
    stock = cylinder(40, 8).fuse(cylinder(24, 12, 8))
    sleeve = drill(stock, 12, [(0, 0)], 20)
    return drill(sleeve, 5, [(r, 0), (0, r), (-r, 0), (0, -r)], 20)


def ring(r=20):
    annulus = drill(cylinder(50, 12), 30, [(0, 0)], 12)
    bolts = [(r * cos(i * pi / 3), r * sin(i * pi / 3)) for i in range(6)]
    return drill(annulus, 4, bolts, 12)


# Separate pencil-and-paper volumes. The stepped-block drills only cross the
# bottom two levels, and the flange bolts only cross the 8 mm base disk.
DESIGNS = {
    "plate_100x60x12_slot_8_hole": (
        mounting_plate, (100, 60, 12), 12 * (6000 - 38 * 12 - pi * (36 + 8 * 9))
    ),
    "step_block_60_40_30_4_hole": (
        stepped_block, (60, 40, 30), 10 * (2400 + 1200 + 400) - 4 * pi * 9 * 20
    ),
    "flange_40_24_h20_bolt4": (
        flange, (40, 40, 20), pi * (400 * 8 + 144 * 12 - 36 * 20 - 4 * 6.25 * 8)
    ),
    "ring_50_30_h12_6_bolt4_pcd40": (
        ring, (50, 50, 12), 12 * pi * (625 - 225 - 6 * 4)
    ),
}


def verify(shape, dims, expected):
    assert shape.is_valid and len(shape.solids()) == 1
    assert isclose(shape.volume, expected, abs_tol=1e-6, rel_tol=0), (shape.volume, expected)
    length, width, height = dims
    bounds = shape.bounding_box()
    actual = (*bounds.min, *bounds.max)
    wanted = (-length / 2, -width / 2, 0, length / 2, width / 2, height)
    assert all(isclose(a, b, abs_tol=1e-6, rel_tol=0) for a, b in zip(actual, wanted))


if __name__ == "__main__":
    for name, (generate, dimensions, nominal) in DESIGNS.items():
        part = generate()
        verify(part, dimensions, nominal)
        path = Path(__file__).with_name(name + ".step")
        export_step(part, path)
        readback = import_step(path)
        verify(readback, dimensions, nominal)
        print(f"{name}  theoretical={nominal:.9f}, STEP={readback.volume:.9f} mm³, "
              f"absolute error={abs(nominal - readback.volume):.3g}, valid single solid, "
              f"{dimensions} mm")
