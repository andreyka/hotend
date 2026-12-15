# Check a device case

Use `read_docs` with “phone case that grips the phone” for the complete
`device_case` recipe. Its sample phone is invented. Replace the dimensions,
ports and camera details with the actual device before making a case.

## What to inspect

1. Check seating and retention independently. A `hold` pocket tests the
   seated clearance, then samples the lip around 240 outline stations at five
   heights. Look at the side and corner bands in `reference_fit`. A shallow
   lip can leave enough room for entry but fail to retain the device.
2. Check release. Straight withdrawal sweeps the required room on a rigid
   case. When a rim is expected to flex, Hotend also checks the space inside
   the rim over the full height above the seated device. A fused roof or a
   crossbar can block this space even if the measured lip can flex.
3. Check access. The sample cuts button and camera openings, full-height
   notches for the touch strip and USB-C plug, and holes for the four other
   end features. The component check tests all 11 specified keep-outs,
   including the receiver and front camera. Inspect the actual cable housing
   and finger clearance with a physical sample.

## Plan the back thickness

The style slider `back` spans 1.4 to 2.6 mm and defaults to 1.6 mm. Plan a
minimum, maximum or nearest value using `back` as the adjustable parameter.
The guessed lip stays fixed during planning. Changing the back moves its
underside while keeping the rim 1.6 mm above the scaled device.

For the sample 10 mm body, the nominal material under a 12 mm corner cut
is `10 + back + 1.6 - 12` mm. The recipe reserves at least 0.8 mm there,
two 0.4 mm line widths, assuming up to 0.1 mm less back thickness. At the
minimum setting this leaves 0.9 mm under that assumption. This budget also
keeps the design usable for the slotted version when selecting TPU.
Change the rule if the reference, slot, rim or printer changes. The printer's
wall check on the solid still applies. See [dimension rules](DESIGN_LAWS.md).

## How release is checked

- PLA and PETG use four corner slots with a clear lip at the corners. Hotend
  rebuilds the locations and normals from the reference, finds material on
  both sides of each slot and checks the slot volume on the meshed walls
  for bridges. The spring estimate uses the measured available arm length
  and at least the measured wall thickness. The required opening is the
  device outline inset by the measured maximum side reach of the lip.
- TPU uses a stretch estimate. The allowance per side is half the narrower
  dimension times the assumed stretch limit. The opening inside that band
  must stay clear even when edge samples on a roof look shallow.
- For either approach Hotend intersects the opening with the actual solids,
  including the part carrying the lip. Parts explicitly removed first are
  excluded. A 0.005 mm inset allows boundary contact. Material above
  0.001 mm³ per part counts as an obstruction. The pocket reports offending
  part names and volumes in `release_obstructions`, fails the check and
  withholds credit for removal.
- ABS and ASA have no spring strain estimate here. Use a separate removable
  frame and check its fastening. The example does not build that frame.

A strain estimate depends on guessed material properties and sampled wall
geometry. It cannot establish insertion force, fatigue life, printed grip,
or drop protection. When the estimate passes only as drawn, release remains
undecided. Print a test strip with the intended filament and orientation
before making the whole shell. Check entry, retention and release on a
dimensionally representative dummy, then check controls and ports.
