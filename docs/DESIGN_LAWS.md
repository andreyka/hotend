# Check related dimensions before building

Ask Hotend to “keep a 65 mm item between two 2 mm walls, make width adjustable,
and warn me about widths that leave too little room.” In the desktop app, open
the dimension rules in Proof. A warning includes an example of a slider setting
that fails. A rejected edit leaves the current version intact. Review a proposed
setting in Sizes and rebuild before relying on it.

Start with a working model. Derive a simple offset such as the thickness
of a floor directly in the script. Use a rule when a relationship needs to
survive edits, such as the minimum clearance across two adjustable parts.
Label an estimated device size as guessed so it can be replaced later.

To compare possible settings before saving, ask Hotend to
[plan the design](DESIGN_PLANNING.md). The installed `read_docs` query
`dimension rules` finds a working divider tray. This smaller worker example uses
the same calculated width for a rule and a rectangular insert.

```python
from build123d import Box

PARAMS = {
    "width": {"default": 72, "min": 50, "max": 110, "provenance": "style"},
    "wall": {"default": 2, "provenance": "calibrated"},
    "item": {"default": 65, "provenance": "measured"},
}
LAWS = {
    "derive": {"inside": "width - 2 * wall"},
    "require": {"room": "inside >= item"},
}

def build(p, ctx):
    return {"insert": Box(p.inside, 20, 10)}
```

| Outer width | What to expect |
|---|---|
| 72 mm | The insert is 68 mm wide. The current setting passes. The range has a warning because 50 mm leaves only 46 mm inside. |
| 60 mm | The insert would be 56 mm wide. Hotend refuses the build and can suggest 69 mm for the outer width. |
| 69 mm | The insert is 65 mm wide. There is zero spare width. Specify actual clearance separately. |

Add `"pack": "width <= 62 * mm"` to `require`. Now no allowed slider position
can satisfy both `room` and `pack`. Hotend identifies the conflict and keeps
the 65 mm measurement and 2 mm walls fixed. A different design or a deliberate
change of requirements is needed. A conflicting subset need not be the smallest
one or the only one.

## Write a rule

- Declare one literal `LAWS` dictionary at the top level. Use up to 32 optional
  `derive` entries and 1 to 32 named `require` comparisons. Use lower-case
  identifiers of at most 32 characters. Derived names must be distinct from
  inputs, unit constants and dictionary methods.
- Expressions can use `PARAMS` and earlier derived dimensions. The worker computes
  derived values for `build(p, ctx)`. Only the original parameters are editable.
- Use matching units, parentheses, addition and subtraction. Multiply or divide
  by literal constants. Examples include `2 * wall`, `1.2 * mm`, `45 * deg` and
  `50 * g`. Counts and ratios are dimensionless. Use one comparison per rule
  with `<`, `<=`, `==`, `>=` or `>`. Calls, attributes, products of two sliders
  and arbitrary Python expressions are rejected. Check nonlinear geometry
  separately in the model and on the built parts.
- Use the same derived names in the CAD script. Include manufacturing clearance
  explicitly, for example `inside >= item + 2 * gap` for a per-side gap.
  A strict inequality alone can still leave an impractically small gap.

## Allow for variation

Suppose the item can be 0.15 mm wider or narrower, each wall can vary by
0.05 mm and the outer width by 0.1 mm. You also want 0.2 mm of clearance
on each side. Replace the `LAWS` block above with this one.

```python
LAWS = {
    "derive": {"inside": "width - 2 * wall"},
    "tolerances": {"width": 0.1, "wall": 0.05, "item": 0.15},
    "require": {"room": "inside >= item + 2 * 0.2 * mm"},
}
```

The tightest combination has a narrower outer width, thicker walls and a
larger item. At **69.75 mm nominal width**, the least space inside is
`69.75 − 0.1 − 2 × 2.05 = 65.55 mm`. The largest item plus the two clearances
also needs `65.15 + 0.4 = 65.55 mm`. At 69.74 mm this rule fails, even though
the nominal sizes fit.

Use positive symmetric deviations in each input's units. Use bounds you can
justify from measurements or specifications. A tolerance describes uncertainty.
A clearance specifies room you require even in the worst case. Hotend treats
different inputs as independent. Repeated uses of one input share the same
deviation. Set tolerances on original parameters that affect a rule. Counts
cannot have tolerances. When an error would break an equality, specify upper
and lower limits instead.

Proof shows the signed worst-case offsets for each comparison. These offsets
apply to the **exact formula only**. Hotend passes nominal dimensions to CAD.
Each accepted build checks the rounded nominal inputs for that setting.
Hotend does not build every tolerance combination or measure a printer's
actual variation.

## Read the evidence

Every check is about a stated formula. Exact rational arithmetic uses the
decimal representation of input parameters and the literal spelling of rule
constants. A current violation raises `LawError` before model code runs, even
in a sweep. If rounding a derived value passed to the script breaks a satisfied
rule, the worker refuses the build. The results retain exact sides for comparison.

For each rule the worker checks the extremes of its linear difference over
**independent, bounded style sliders**. Count endpoints are integral. All other
inputs stay at their current values, including measured, calibrated, standard,
web, guessed and unbounded inputs. A range warning gives a concrete failing
combination. Range results apply only to the declared arithmetic.

For example, `pitch = width / 3` makes `3 * pitch == width` true in exact
arithmetic across the entire width range. At 75 mm the nominal CAD pitch is
25 mm. At 76 mm the rounded pitch misses the equality. Hotend refuses that
setting. The worker records `range_scope` as `exact_arithmetic` and, for rules
using derived values, reports `cad_inputs_met` with `cad_inputs_scope` set to
`nominal`.

The worker checks the current settings with exact arithmetic. Sometimes one
bound settles the question. For example, if the widest allowed tray meets
every rule, there is no need to search for a wider one. The worker also
recognizes a contradiction that no editable input affects. For a joint
search, such as trading width against wall thickness, it loads Z3 locally.
The solver prefers
fewer changed sliders. For ties, it minimizes the sum of the fractions of
slider travel used, then the largest individual fraction. Moving 0.5 mm on
a 4 mm range uses less travel than moving 5 mm on a 10 mm range.

The worker rechecks proposals against all rules and the nominal CAD inputs.
Strict limits may have no nearest value, so it can try nearby decimals inside
the limit. The solver has a one-second budget and a resource limit. A proposal
may be feasible without being optimal. If no proposal passes, feasibility may
still be unknown. A suggestion never changes the saved version on its own.

Chat edits preserve saved rules, linked formulas, assumed offsets and slider bounds.
To change a rule deliberately, put `change law room` on a separate line of
the new message, followed by the requested change on another line. To remove
it, use `remove law room`. These permissions apply to the named rule in that
turn. Measurement locks are independent.

A script can ignore a calculated dimension, place a cut incorrectly, or use
an unsuitable tolerance. Include independent `CONTRACT` checks on the actual
parts, inspect the result, and use [motion checks](MOTION.md) for moving parts.
Use a fit gauge or physical test for real-world fit.
