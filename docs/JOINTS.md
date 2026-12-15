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
   additional pair comparisons per spur link.
3. **Does coordinated travel jam?** The existing solid collision check runs
   on all moving pairs, including other moving stages and static obstacles.
   Use at least four intervals per pitch travelled. Start with a full pitch.
   One pitch leaves the rest of a revolution untested.

These are geometric screens. They cannot prove that the contact is on the
intended flank, that the tooth form is conjugate, or that torque transfers
under load. Check separately for wear, backlash, shaft fastening and printer
variation. Bevel, worm and internal gear trains need independent checks.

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
