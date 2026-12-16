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
A missing probe leaves any additional travel untested. When fixed parts
are present and budget remains, `motion.data.physics.turn_probe` reports a
separate spot check beyond the declared rotations. Hotend replays selected
shaft angles reached in the simulation against stationary solids. It tries
angles near quarter turns of the input first, then intermediate eighth turns.
Each shaft is sampled only past its declared travel, within its limits and
before it finishes its first turn. All paths together get at most 24 extra pair tests within the
existing budget, including at most six solid intersections.

A `collision` records both parts, signed input and moving-part angles in
degrees, and overlap in mm³. It warns about continued rotation while
preserving the original path result. Check for an intentional stop before
changing the design. A `sampled` result covers only the tested pairs and
poses. An `incomplete` result means replay could not finish. These probes
do not check moving pairs, constrain the solver or establish a clear turn.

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
