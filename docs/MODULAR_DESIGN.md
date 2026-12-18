# Editing one feature of a design

In the development build, ask for the change in everyday language. For example,
“Add a shallow label recess to the lid. Keep my box exactly as it is.”
Hotend can compare two depths before saving. To revert just that edit, ask
“Use the lid from the first version and keep my current width.”

You can leave sizes open. Hotend starts with adjustable estimates and keeps
them labelled as estimates. A slider change can carry forward to a new lid
when the parameter remains compatible. A measurement you supply is separate
evidence. Check the version history to see which features changed and switch
between the result and its parent in the viewer.

## Author a model that supports local edits

Try [the cable box](examples/modular_cable_box.py) from the repository root
with a configured development build.

```sh
hotend build docs/examples/modular_cable_box.py --project cable-box
```

The saved model remains one portable Python file. Keep `build(p, ctx)` short.
Give each useful operation a stable name. For example, `make_body` and
`cut_cable_exit` both work on the same solid. `make_lid` makes another solid.
Keep dimensions in one place, derive the rest, and give both sides of each
joint the same frame. The example uses `card.apply_pair` for its snap and screw.

Existing files open as before. A script with everything inside `build` can
still expose literal parameters and contract requirements. Changing its
geometry may need a whole script edit to introduce helpers. A feature edit
can replace existing plain top-level helpers, individual `PARAMS` entries
and named `CONTRACT` requirements. Structural changes such as adding parts,
renaming a helper or changing its arguments use the whole script path.
No project migration is required.

## One edit from preview to history

These calls illustrate the agent protocol. The maker only needs to describe
the result. The version numbers below assume the example is version 1 and a
width adjustment to 127 mm made version 2.

1. Call `list_features` with `{}`. It reports the current version, parameter
   values, editable names and signatures. For a failing check, find its
   named parts and follow the related helpers. Choose the smallest helper
   that owns the problem. Check other callers before editing a shared helper.
   The list omits function bodies.
2. To explore alternatives, call `compare_designs` with version 2,
   `preserve_parts` containing `box`, and two candidates with separate
   `edits` arrays. The sandbox builds both variants, concurrently when slots
   are available. Neither changes history or creates a printable job.
3. Submit the chosen change with `edit_features`. This example cuts a
   30 × 12 mm recess 0.5 mm deep into the lid.

```json
{
  "version": 2,
  "preserve_parts": [
    "box"
  ],
  "edits": [
    {
      "kind": "function",
      "name": "make_lid",
      "replacement": "def make_lid(p, outer, post, radius, bottom):\n    lid = Pos(0, 0, p.height) * Box(*outer, LID, align=bottom)\n    lid = fillet(lid.edges().filter_by(Axis.Z), radius=CORNER)\n    lid += Pos(*post, p.height) * Cylinder(radius, LID, align=bottom)\n    return lid - Pos(0, 0, p.height + LID - 0.5) * Box(30, 12, 1, align=bottom)"
    }
  ]
}
```

4. After the edit publishes version 3, restore just the original lid with
   another `edit_features` call. This creates a new version with the current
   width. It leaves version 3 available in history.

```json
{
  "version": 3,
  "restore_from": 1,
  "preserve_parts": ["box"],
  "edits": [{"kind": "function", "name": "make_lid"}]
}
```

## Reading the impact hints

The cable box has a lid and a box. The joint operation takes both as inputs
and returns both, so a lid edit could affect either solid. For a recess that
belongs to the lid alone, keep `box` in `preserve_parts` during comparison
and final editing. Recheck the snap, screw and clearance even when the box
has passed its geometry comparison.

- `uses` lists direct helper calls and literal parameter reads. `used by`
  follows callers through multiple helper levels.
- `may affect` follows values through simple assignments to named outputs
  of `build`. A shared operation can put both outputs in this list.
- `checks parts` links a requirement to the parts it measures. `recheck`
  identifies requirements linked by parameter or by part. A mating check
  can involve another part without implying that part needs an edit.

The map is advisory. Each field shows up to eight links with an omitted
count when necessary. Branches, dynamic keys, aliases and mutation can hide
links. A partial map calls for reading the source before choosing an edit.
Even a short list cannot establish that any other part stayed fixed. Use
the geometry comparison for that, and keep the original requirements.

## What Hotend verifies

The worker parses source without running it for the index. It requires a
unique target and compatible function signature. Hotend can apply up to eight
related replacements in a single checked build. A parameter definition and
a requirement can change together. The usual design rules protect the
maker's earlier inputs. In the example, a rectangular probe checks that
the requested cable path passes through both walls. Asking for a 13 mm
path while leaving a 12 mm opening would spoil a working fit. Hotend
returns the conflict to the assistant so it can widen the cut and update
the estimate together. The actual cable diameter can remain unknown.

For each protected part the worker compares solids in their assembly frame.
It subtracts in both directions, allowing at most 0.00001 mm³ of added
material and the same amount removed. A moved part can fail even at constant
volume. Missing geometry, an inconclusive difference or missing measurements
cannot establish preservation. This checks occupied volume. It does not
establish matching color, surface finish, material behavior or physical fit.

The core checks the selected version before building and again when saving.
A stale feature edit, failed model or failed design check leaves the current
version in place. A successful edit gets a fresh print assessment. Review
warnings and slice the new version before printing.

## Correcting a dimension in conversation

The maker can give an updated size in plain language. Hotend resolves a
named dimension or slider against the last successful design. A matching
label in a proposed replacement cannot grant permission to change a saved
measurement. If several verified extents directly depend on one control,
update them together and keep the original part names, axes and tolerances.

For an existing model with no declared link, a direct change to a named
measured slider can still work. Hotend requires one matching control, a
named part and one matching outside dimension in its saved geometry.
Rebuilding the saved program must move that dimension to the requested
size and preserve the other two spans. A rewritten program cannot use
this exception.

Keep the current model when a request could refer to several controls or
when a change would weaken an unrelated requirement. A change to a pocket
depth alone gives no permission to reduce the minimum wall for the whole
part. For running fits, see [changing shaft clearance](FEATURE_MEASUREMENT.md#changing-the-clearance-around-a-shaft).

## System boundaries

- The agent owns conversation history and proposes changes. The Rust gateway
  validates tool requests and limits the tools available during repair.
- The sandboxed engine owns syntax analysis, CAD execution and measured checks.
  Planning, calibration and print jobs have separate handlers.
- The modeler owns candidate checks. Its publication module validates artifacts
  and passes the version to the store for an atomic update. Previews have no
  publication step.
- The desktop and agent share the core slicing service. Desktop preparation
  keeps a result tied to the active project, version, plate and profile.
- Checks, slider sweeps, views and measurements requested through the gateway
  use the version selected for that call, even if the maker moves a slider
  during inspection. Rebuilding a saved script requires its original digest.
- The core can reuse a small index keyed by source hash. Both sides of a
  feature comparison share that index. Each candidate gets an independent
  build and its own checks. The viewer can reuse decoded mesh data for
  unchanged geometry.

See [the protocol](PROTOCOL.md) and the
[executable editing scenarios](../crates/hotend-core/tests/feature_edits.rs).
