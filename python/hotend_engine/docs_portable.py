"""Short examples for read_docs "portable". Each indented block is a standalone
helper for a model script. Keep each entry below the gateway's 1500-byte cut.
"""

GUIDES = {
    "assembly": """Place mating parts from shared datums in build123d.
Place one named solid per part. Cut locally. Give each mating Plane a seat
origin, common +Z axis and perpendicular X mark. From a fixed face, sum
signed lengths and gaps. Centre each span [a,b] at (a+b)/2 along its axis.
Translate the target along its own Z for a standoff. If hotend_fit
is available, see solve_frames for named chains and cycles.

    from build123d import Box, Cylinder, Plane, Pos

    def seat(part, local, target):
        return target.location * local.location.inverse() * part

    def journal(center, axis, mark, diameter, span, projection, gap, wall):
        frame = Plane(origin=center, x_dir=mark, z_dir=axis)
        radius = diameter / 2
        bore = radius + gap
        shaft = Cylinder(radius, span + 2 * projection)
        bush = Cylinder(bore + wall, span) - Cylinder(bore, 2 * span)
        return {"shaft": seat(shaft, Plane.XY, frame),
                "bush": seat(bush, Plane.XY, frame)}

Standalone helper. Gap is per side. For fixed targets use a top-level
literal e.g. ASSEMBLY = {"shaft": {"mate": "bush", "pin_at": [2, 5, 7],
"radial_gap_mm": 0.2, "min_engagement_mm": 10}}. Use a world point on both
axes inside the overlap of full cylinders. radial_gap_mm checks minimum
radial space. gap_mm checks nearest distance. Add seat_at inside a flat
face of the mate for a local gap (0 for contact). Default tolerance_mm
0.01. Omit guessed targets. Check access, motion and retention separately.""",
    "pattern": """Cut a clocked bolt circle in a plate with build123d. Place the
pattern origin at mid-thickness. Set normal along the drill axis and mark
along the zero-angle ray, perpendicular to normal. Positive phase turns
counterclockwise looking from +normal. Use an integer count >= 2.

    from build123d import Cylinder, Plane, Pos, Rot

    def bolt_circle(plate, origin, normal, mark, pcd, count, phase_deg, bore, thickness):
        frame = Plane(origin=origin, x_dir=mark, z_dir=normal)
        tool = Pos(pcd / 2, 0, 0) * Cylinder(bore / 2, thickness + 2)
        cuts = [frame.location * Rot(0, 0, phase_deg + i * 360 / count) * tool
                for i in range(count)]
        return plate.cut(*cuts)

pcd is the pitch circle diameter. Rotate the offset tool locally before
placing the frame so an offset origin stays fixed. The cutters overshoot
each face by 1 mm. Isolate the plate before adding nearby features.
Read the actual through bores back. Project centers onto the frame and
check count, bore diameter and radius pcd/2. For phase a in radians, verify
the first point (pcd*cos(a)/2, pcd*sin(a)/2) in the local frame.
Check atan2(y,x) against phase modulo 360/count in degrees and adjacent
pitches including wraparound. The center chord is pcd*sin(pi/count).
Subtract bore from this chord to check the web. Check edge distances too.""",
    "profile": """Control a curved silhouette with a dimensioned section. Specify
the largest diameter, axial length, bore diameter and radial crown. At both
ends the outer diameter must be diameter - 2*crown. Use 0 < crown < length/2
and leave the required wall at the ends.

    from build123d import Axis, Plane, Polyline, ThreePointArc, make_face, revolve

    def crowned_ring(diameter, length, bore, crown):
        r = diameter / 2 - crown
        arc = ThreePointArc((r, 0), (diameter / 2, length / 2), (r, length))
        back = Polyline((r, length), (bore / 2, length), (bore / 2, 0), (r, 0))
        section = Plane.XZ * make_face([arc, *back.edges()])
        return revolve(section, axis=Axis.Z)

The sketch uses (radius, height) in mm. Keep its coordinates when changing
the outline. With Polygon use align=None to preserve the distance to the axis.
For this circular arc the radius of curvature is length**2 / (8*crown) +
crown/2. Check the end and middle sections separately. An overall bounding
box alone cannot distinguish this form from a straight cylinder.""",
    "loft": """Make a tapered shell with rounded corners and constant side thickness.
Start with the outer width, depth and corner radius at z=0. The top shrinks
by inset on each side. Keep 0 < floor < height, inset >= 0 and the corner
radius positive even at the cutter's upper end.

    from build123d import Pos, RectangleRounded, loft

    def tapered_shell(w, d, radius, height, inset, wall, floor):
        slope = inset / height
        def section(z, offset):
            s = slope * z + offset
            outline = RectangleRounded(w - 2*s, d - 2*s, radius - s)
            return Pos(0, 0, z) * outline
        shift = wall * (1 + slope**2)**0.5
        outer = loft([section(0, 0), section(height, 0)], ruled=True)
        inside = loft([section(floor, shift), section(height + wall, shift)], ruled=True)
        return outer - inside

The inner wall moves farther horizontally than the requested thickness on
a slope. Dividing shift by sqrt(1 + slope**2) recovers the normal thickness.
Reducing each radius by the same offset keeps the arc centers fixed, even
through the corners. The tool passes above the rim so the opening stays clear.
Check the floor and rim independently at both limits of the size controls.""",
    "shaft": """Cut a D socket from a common axis and a measured flat. This tool
is centered on the straight span. The flat faces +X before rotation. If the
measurement is across the shaft from its round back to its flat, subtract the
radius to get flat. For a depth removed from a round blank use radius - depth.

    from build123d import Box, Cylinder, Pos, Rot

    def d_tool(diameter, flat, gap, span, angle_deg):
        radius = diameter / 2 + gap
        stop = flat + gap
        disk = Cylinder(radius, 2 * span)
        trim = Pos(stop + radius, 0, 0) * Box(2*radius, 3*radius, 3*span)
        return Rot(0, 0, angle_deg) * (disk - trim)

For a through cut, keep the extra tool length away from neighboring features.
Use a positive radial gap and apply it to the flat as well. With shaft radius
r, require 0 < flat < flat + gap < r to keep a drive shoulder. For a centered
shaft, free rotation each way is acos(flat/r) - acos((flat+gap)/r) radians.
Even small clearances can give large play on shallow flats. Measure the void
with "d_shaft". For a round shaft or insertion tool test the whole finite
span with measure kind shaft_clearance (world start, end, diameter_mm,
optional radial_gap_mm). Include shoulders and nearby moving bodies in the
layout. Check pull-off and torque separately.""",
    "thread": """Sweep one helical ridge from a closed axial section. The lead is
the advance per turn. Use a positive integer number of starts. Rise and fall
are axial flank runs on either side of the crest in increasing Z. Their sum
plus the crest width must be smaller than pitch.

    from build123d import Helix, Plane, Polygon, sweep

    def ridge(root, depth, pitch, starts, travel, rise, crest, fall, left=False):
        tip = root + depth
        end = rise + crest
        section = Plane.XZ * Polygon(
            (root, 0), (tip, rise), (tip, end), (root, end + fall),
            (0.95*root, end + fall), (0.95*root, 0), align=None)
        path = Helix(pitch * starts, travel, root, lefthand=left)
        return sweep(section, path=path, is_frenet=True)

Root and tip are radii. The extra 5% inside the root gives overlap for fusion
with a solid core. For multiple starts rotate identical copies about Z by
i * 360 / starts degrees. The top extends beyond travel by rise + crest + fall.
Allow for end trimming and runout beyond the working span. For a mating cut
keep the same hand, phase and lead. Check both radial and flank clearance
during coupled rotation and travel. See "thread_pair contract".""",
}
