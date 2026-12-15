# Check related dimensions before building

Ask Hotend to “keep a 65 mm item between two 2 mm walls, make width adjustable,
and warn me about widths that leave too little room.” In the desktop app, open
the dimension rules in Proof. A warning includes an example of a slider setting
that fails. A rejected edit leaves the current version intact. Review a proposed
setting in Sizes and rebuild before relying on it.

The installed `read_docs` query `dimension rules` finds a working divider tray.
This smaller example shows how to use one calculated dimension for a rule and a
part. It builds an insert for the space between two walls.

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
combination. The guarantee covers only this arithmetic domain. Each build still
checks its own numeric inputs and geometry.

When a current setting fails, a local Z3 solver checks the rules together under
those same bounds. It prefers a single change, tries to stay near the existing
design and checks proposed values again in the worker. The search has a
one-second solver budget and a resource limit. An unavailable solver, timeout,
or proposal that fails replay yields no verified suggestion. Hotend never
applies a proposal automatically. The result does not claim an optimal edit.

Chat edits preserve saved rules, their linked formulas and the slider bounds.
To change a rule deliberately, put `change law room` on a separate line of
the new message, followed by the requested change on another line. To remove
it, use `remove law room`. These permissions apply to the named rule in that
turn. Measurement locks are independent.

A script can ignore a calculated dimension, place a cut incorrectly, or use
an unsuitable tolerance. Include independent `CONTRACT` checks on the actual
parts, inspect the result, and use [motion checks](MOTION.md) for moving parts.
Use a fit gauge or physical test for real-world fit.
