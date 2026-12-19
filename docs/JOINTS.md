# Joint motion and assembly order

Hotend can choose travel and estimated gaps while designing a part. The maker can
override those values. There is no separate specification file or solver to configure.
Ask for a drawer that comes out after the end cap slides off, for example. Check
that the results include both removal steps. An ordinary static build says nothing
about removal.

A model can declare a `mechanism` in place of `moves` on a [MOTION path](MOTION.md).
Use the same part names as `build`. The worker reads the literal independently,
derives the moves and checks the actual solids from the build. Each joint uses
the assembled coordinate system. Existing `ASSEMBLY` labels describe mates and
carry no physical evidence.

## Measure a sliding gap

```python
from build123d import Box, Pos

PARAMS = {}
MOTION = {"paths": [{
    "id": "slide", "steps": 8,
    "mechanism": {
        "joints": {"drawer": {"kind": "prismatic", "axis": [0, 1, 0],
                              "travel": 40, "limits": [0, 45]}},
        "interfaces": [{"parts": ["drawer", "rail"], "min_mm": 0.2, "max_mm": 0.5}],
    },
}]}


def build(p, ctx):
    return {"drawer": Box(30, 20, 8), "rail": Pos(17.3, 20, 0) * Box(4, 70, 8)}
```

The axis gives direction. Signed travel specifies mm for a prismatic joint.
A revolute joint also needs an `origin` in mm on the pivot. Its travel is in
degrees under the right-hand rule. Optional limits include the starting zero
and the final displacement. Limits constrain a declared move. They cannot
establish that a physical stop exists.

The rail above leaves a nominal 0.3 mm gap. Move its X centre to 17.1 mm.
There is still no collision, but the running clearance fails. Look for
`data.interfaces` in the motion result to find the samples with the smallest
and largest separation. The check measures the nearest distance between
the entire solids at each sample. A nearby flange can dominate that
measurement. Use separate parts or a local fit check when individual faces
matter. The example thresholds are design choices. Check printer calibration separately.

Use at most eight distinct gap pairs. Each needs a moving part and a positive
minimum or a nonnegative maximum. Hotend allows 0.0000001 mm for numerical
noise in this comparison. Even if `continuous` is true for the collision
test, all gap measurements have scope `sampled_nearest_distance`.

## Check both sides of a joint

A slider can run freely yet move too far sideways. Suppose a guide should leave
0.15 to 0.30 mm per side. If the nearest wall is 0.20 mm away and the opposite
wall is 0.40 mm away, a nearest-distance check alone misses the loose fit.
Hotend can measure each wall on straight, uniform stock. Describe the behavior
you want. The designer can choose editable estimates for missing sizes.

For a model script, an optional interval on the interface makes that choice
testable. The example uses millimetres and a signed stroke along X.

```python
CONTRACT = {
    "name": "Guided bar", "parts": ["bar", "housing"],
    "requirements": [{
        "id": "guide", "kind": "interface", "behavior": "slide",
        "between": ["bar", "housing"], "axis": "x", "travel_mm": 6,
        "profile_limits": {"side_gap": [0.15, 0.30]},
        "provenance": "guessed"
    }]
}
```

The check uses the actual geometry and repeats the declared test on the
exported STEP. A guessed target remains editable. If a rib or chamfer prevents
Hotend from establishing a uniform section, the profile remains unverified.
The independent travel check can still find a collision.

| Property | What the interval bounds in the assembled pose |
| --- | --- |
| `side_gap` | Every opposed wall of a straight rectangular guide or socket. An open channel can rest on its floor. |
| `radial_gap` | Per-side clearance in a supported concentric bore. |
| `engagement` | Axial overlap of the supported sections at the starting position. |
| `axial_play`, `shoulder_overlap` | Travel until the trailing shoulder contacts its collar, and how far the shoulder extends beyond the bore radius. Use `retention` with signed travel. |
| `floor`, `seat_depth`, `flush` | Blind pocket floor, pocket depth and height of the insert relative to the rim. Positive flush offset means the insert stands proud. Use `seat`. |

To inspect a saved pair without changing it, use a `measure` query.

```json
{"kind":"joint_profile","moving":"bar","fixed":"housing","axis":"x"}
```

For straight guides, put the bar first. The result includes individual wall gaps,
axial engagement and the margin to each end. A negative margin indicates overhang.
For turned stock it identifies the shaft and bore from the surfaces. Limits are
optional and use the same units regardless of the selected printer.

On aligned rectangular drives Hotend calculates the first corner contact in
each direction. It checks the rotation axis and initial overlap so a sideways
tilt or a pre-existing collision cannot count as drive engagement. These are
geometric checks. Friction, strength, pull force and real printed fit still
depend on materials and production tolerances.

## Check for an omitted wall or blocked opening

For a plate with its faces at Z = 0 and Z = 4 mm and a 6 mm diameter
through hole centred on the origin, check both the intended hole and nearby
material. These two queries go together in one `measure` call.

```json
{"queries":[
  {"kind":"segment","start":[0,0,-1],"end":[0,0,5],"expect":"void"},
  {"kind":"segment","start":[4,0,0.1],"end":[4,0,3.9],"expect":"material"}
]}
```

An intact plate with the opening should return two matches. A shallow cut
leaves material in the first path. An oversized hole can remove material
from the second. Read the intervals for the names of any obstructing parts
and distances from the start. Add `part` to isolate one body. Keep endpoints
off surfaces. An inconclusive query warrants another line away from the
boundary. A clear centreline alone cannot verify the diameter or a swept path.

On a new build, Hotend can also flag explicit millimetre values whose numbers
are absent from passing dimension, position and offset targets and linked mm
parameters. It can call attention to nearby parallel shaft and bore surfaces
without a joint-specific check. These are reminders for the designer. A
derived value or an external bearing may explain either observation. Compare
the measured geometry to the request before changing anything. These reminders
do not authorize changes, change print eligibility or require maker input.

## Leave room for a real shaft

Hotend can estimate a shaft diameter and end positions from the layout and
label the estimates. If you already know the stock size, it takes precedence.
A line through a hole can miss a rib that blocks the rim of a shaft. For a
round pin, cable run or insertion tool, test a full cylinder between two
world points. For example, this `measure` query checks a 5 mm rod along Y and
asks for another 0.2 mm of room on each side.

```json
{"kind":"shaft_clearance","start":[0,-8,0],"end":[0,14,0],"diameter_mm":5,"radial_gap_mm":0.2}
```

- **blocked** means material intrudes into the rod. Check the named part
  and the first and last distances from the start. Material between those
  distances can contain gaps.
- **tight** means the rod fits geometrically but material intrudes into the allowance.
- **clear** means there was no positive volume in common with the tested
  cylinder, including its allowance. Tangency is possible. The flat ends
  stop at the two points. Extend the span to test the insertion route.

A modeled shaft will occupy its own space. Use `part` to check just a socket
or a neighbouring wheel. The gauge checks an assembled pose. Turning a
lever or sliding a latch can still move it into the shaft's path.

## Check a reduction

Build [the complete spur pair](examples/spur_drive.py) with
`hotend build docs/examples/spur_drive.py`. The example uses two through-bore
requirements to check the actual shaft holes. The gear teeth are separate
evidence. The 12-tooth pinion moves 30 degrees, the 24-tooth wheel moves
−15 degrees, and both origins are inside the tooth faces in the same plane.

- A `spur` link names a driver and follower, with tooth counts in that order.
  The nominal distance between axes is half the sum of those counts times
  `module_mm`, plus a nonnegative `offset_mm` if specified. The axes must
  be parallel. The follower turns oppositely at driver teeth divided by
  follower teeth. Reversing the coordinate axis also reverses the local sign.
- Supply travel on each independent input. Omit it on a follower to derive
  the movement. Set it on a follower to **assert an output target**.
  Incorrect ratios and directions fail before CAD runs. For a compound train,
  use a `shaft` link between coaxial stages. A shaft link has only `kind`,
  `driver` and `follower`. It assumes rigid coupling. Use a separate bore or
  interface check for physical alignment or clearance.
- A path may have eight moving parts and seven links. One driver can drive
  multiple followers. Each follower has one driver. Closed loops are unsupported.
  The centre and plane comparisons allow 0.00001 mm. Axes are normalized.

Three checks answer different questions.

1. **Are teeth present?** Each gear is sampled once in the working plane.
   The verifier inspects the outer material at twelve angles per pitch for
   4 to 160 teeth. It looks for alternating teeth and open gaps. Both need
   at least three samples and depth of at least a quarter module either side
   of pitch. Tooth spacing and edge phases may vary by one sample and
   crest and root spread by 0.15 module. The section is bounded to 4,096 faces
   and 256 crossings per line. Irregular or specialized profiles can fail
   this screen. See `data.profiles`.
2. **Can the pair spin freely at the start?** After the starting pose clears,
   the verifier holds the follower fixed and offsets the driver by a third
   of a pitch in each direction. It requires interference above 0.001 mm³
   in both probes. An isolated gear fails this check. See `data.links`.
   These diagnostic probes are outside the requested path and cost two
   additional pair comparisons per gear link.
3. **Does coordinated travel jam?** The existing solid collision check runs
   on all moving pairs, including other moving stages and static obstacles.
   Use at least four intervals per pitch travelled. Start with a full pitch.
   One pitch leaves the rest of a revolution untested.

These are geometric screens. They cannot prove that the contact is on the
intended flank, that the tooth form is conjugate, or that torque transfers
under load. Check separately for wear, backlash, shaft fastening and printer
variation. Worm and internal gear trains need independent checks.

## Does tooth contact drive the output?

Hotend runs a separate, unloaded contact simulation after a geared path clears
the geometry checks. Add `"rpm": 120` beside `joints` in `mechanism` for a
120 rpm input. The optional speed is a magnitude from 1 to 10,000 rpm. Input
travel sets its sign. Omit it to try an explicitly assumed 60 rpm.

Only the input runs at the requested speed. Other shafts start at rest.
Each rotor uses the measured volume moment about its axis, assuming equal
density. Gears on a shared shaft turn together. For two input revolutions,
the solver samples the actual tooth outlines, projects away overlap with
inelastic contact impulses, and applies mild drag (2 per second). It measures
output speed and stalls over the second revolution. It repeats the run with
half the time step. Nominal ratios set the sampling budget and comparison
targets. They do not drive the followers.

For each mesh the engine keeps one resolved contact pose from the measured
turn, chosen at the largest attempted penetration. It holds the follower
fixed and moves the driver back and forward by 1% of a tooth pitch. The
actual solids should clear on one side and overlap by more than 0.001 mm³
on the other. These two extra comparisons per mesh count against the existing
path budget. Insufficient budget or an unconfirmed contact is inconclusive.
This spot check cannot prove continuous 3D engagement.

Inspect `motion.data.physics`. A `mismatch` warns about an output over 10%
off its nominal signed speed or a shaft spending over 10%
of the measured turn below 5% of target speed. An `inconclusive` result also
warns. The impulse counts cover the second turn only. Examples of inconclusive
results include a mesh coasting without contact at the nominal speed,
unresolved profiles, overlap over 1% of the module,
speed changing by over 5% of nominal between runs, multiple drives, more than
three meshes, a step of a quarter pitch or more, a joint limit preventing
two turns or a fine run requiring over 4,096 steps. Check spacing, phase,
shaft directions and tooth profiles. Geometry failures still block the build.

A `consistent` result covers only this fixed-axis approximation. The model
uses one radial section per gear and projects bevel sections from the apex.
It assumes a perfectly regulated motor and rigid shafts. Replay needs a
completed simulation. If a joint limit precludes two full input turns, the
declared path checks still run, but there is no replay beyond that path.
A missing probe leaves any additional travel untested. With budget remaining,
`motion.data.physics.turn_probe` reports a separate spot check beyond the
declared rotations. The engine alternates fixed obstacles with moving pairs
when both exist. It replays simultaneous shaft angles from the simulation,
trying angles near quarter turns of the input first, then intermediate
eighth turns. Against fixed obstacles it samples a shaft's first turn. Two
moving parts can reach a different relative pose on the second input turn.
Both must be beyond their declared travel and inside their joint limits.
Rigidly connected parts and directly meshing pairs are excluded from this
extra moving-pair check. The engine tests accessories such as cranks first.

All paths together share at most 24 extra pair tests, including at most six
solid intersections, within the existing budget. `moving_pairs_checked`
counts the subset involving two moving bodies. For a moving-pair collision,
`part_deg` and `peer_deg` are signed angles in the order of `parts`.

A `collision` records both parts, signed input and moving-part angles in
degrees, and overlap in mm³. It warns about continued rotation while
preserving the original path result. Check for an intentional stop before
changing the design. A `sampled` result covers only the tested pairs and
poses. An `incomplete` result means replay could not finish. These probes
do not constrain the solver or establish a clear turn.

The contact model omits end effects,
fastener slip, friction at tooth faces, deformation, manufacturing tolerances
and external load. Inspect the assembled model and test a prototype before
relying on sustained speed or torque.

## Choose a gear example

The designer can fetch these working scripts by their short names with
`read_docs`. No input file or solver setup is needed.

| Ask for | Use it for | What to change |
| --- | --- | --- |
| [Spur train](../python/hotend_fit/recipes/spur_train.py) | Parallel shafts, including an idler | Shaft centres, tooth counts, bore fit and flat location |
| [Bevel pair](../python/hotend_fit/recipes/bevel_pair.py) | Two shafts that meet at a right angle | Pitch apex, two signed directions, bore and tooth counts |
| [Threaded pair](../python/hotend_fit/recipes/threaded_pair.py) | Screws, including asymmetric and multi-start profiles | Diameter, pitch, starts, flank shape and measured fit |

When the maker gives shaft locations and a speed target, the designer
can start with `hotend_fit.gearing.spur_options`. Ask `read_docs` for
`spur options`. For example, `spur_options([(0, 0), (30, 0), (70, 0)], 0.6)`
finds 12, 12 and 20 teeth at a common module of 2.5 mm. Those values
predict 36 rpm from a 60 rpm input. The function lists usable candidates
in order of decreasing module and keeps finer teeth only when they improve
the ratio. It searches 12 to 160 teeth per gear. The default minimum
module is 1 mm and the default relative speed error limit is 2%. These
are starting choices. Use `root_radius` to reserve a hub around the bore.
If the list is empty, explain which assumptions can change and preserve
the maker's specified shaft positions and rotation direction.

For an idler, choose one common module. Every adjacent pair must give
the same value of `2 * centre_distance / (driver_teeth + follower_teeth)`.
Each external mesh reverses the sign on parallel aligned axes. The idler
changes spacing without changing the magnitude of the end-to-end ratio.
In all examples, adjust the literal `MOTION` path alongside the geometry.
Bore allowance and tooth backlash are independent. A wider bore does
not widen the gaps between teeth.

### Check a right-angle pair

Use a `bevel` link with driver, follower, teeth and `module_mm`. The axes
must intersect at 90 degrees. The recipe builds from the large end of
the cone. Put the joint origins **inside** the faces at corresponding
pitch sections. For a face spanning fraction `f` of the cone, the module
halfway along it is `outer_module * (1 - f / 2)`. Each gear's origin is
offset from the apex along its shaft by the other gear's pitch radius
at that section. The default pair has 12 and 16 teeth, outer module 2 mm
and fraction 0.28. Its section module is 1.72 mm and its centres are
13.76 and 10.32 mm from the apex.

The checker reads tooth profiles and samples how radii change on both
sides of each section. This distinguishes a taper from a flat disk with
a similar outline. It also probes engagement with the follower held
still. Inspect `data.links` for the apex, taper and overlap volumes.
Thin or unusually shaped teeth can be inconclusive.

A pair turns oppositely about axes pointing away from the apex. Reversing
one coordinate axis changes the reported sign. Join coaxial stages with
a `shaft` link. The motion result lists the net signed ratio and terminal
axis in `data.transmissions` even if links were supplied out of order.
It assumes rigid attachment to the shaft. A round bore alone provides no
such attachment. These checks predict coordinated travel, while a real
drive can still slip, bind or deform.

### Build a drive with more than one stage

Try `hotend build docs/examples/tilted_drive.py` to build the
[diagonal shaft example](examples/tilted_drive.py). The gear helper
`hotend_fit.gearing.bevel_train` uses the same literal `MOTION` path for every
gear position and module. The worker independently checks the saved solids.
Each wheel belongs to one bevel pair. A shaft link connects coaxial stages.
Pass a common finished bore diameter or one per gear. Hardware and
fastenings are separate. Hotend can also show the helper via `read_docs`
with the phrase "bevel train".

The two reductions in the example give 12/16 × 16/20 = 0.6. At 60 rpm input
the nominal output is +36 rpm about the drum axis. To check direction, look
from the positive end of the stated axis toward the gear. A positive rotation
looks counterclockwise from that side. The terminal readout includes both
directed axes. Compare nominal and simulated values separately.

When two separated gears share a declared shaft and the worker measures
centred round bores in both working sections, it can test the smaller
diameter between those sections automatically. Look for
`links[].shaft_space`. This bounded check uses available pair tests after
reserving the motion probes. An occupied span may be a modeled shaft, an
obstruction or a reason to use stepped stock. A missing or inconclusive
result gives no evidence of fit. Check overhang, assembly access and
running clearance separately with the actual shaft size.

## Verify the assembly sequence

Declare removal in reverse installation order. Only a successfully removed part
leaves the scene of the following removal. A regular operating path always
starts from the complete assembly.

```python
from build123d import Box, Pos

PARAMS = {}
MOTION = {"paths": [
    {"id": "cap_off", "mechanism": {"removal": 1, "joints": {
        "cap": {"kind": "prismatic", "axis": [0, 1, 0], "travel": 25}}}},
    {"id": "tray_out", "mechanism": {"removal": 2, "joints": {
        "tray": {"kind": "prismatic", "axis": [0, 1, 0], "travel": 40}}}},
]}


def build(p, ctx):
    return {"base": Pos(0, -15, 0) * Box(30, 5, 10),
            "tray": Box(30, 20, 10), "cap": Pos(0, 15, 0) * Box(30, 5, 10)}
```

The tray would hit the cap if removed first. Number removals consecutively
from 1 and leave a base part. Each needs one prismatic joint without links
or gap limits. Its conservative bounds must pass the remaining parts along
at least one outward coordinate, so motion along that ray can continue.
This conservative test can reject a short or diagonal extraction. A failed
removal stops the sequence. Consider the weakest coverage of all stages
when interpreting the reverse insertion. Tools, hands, flexible clips and
unmodelled fasteners are outside this test.
