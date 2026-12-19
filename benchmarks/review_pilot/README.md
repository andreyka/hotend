# Offline review policy pilot

This exercise checks whether Hotend routes a design to review, applies an
offered correction, preserves a working property and keeps the final STEP
geometry. It runs the Rust core, Python agent and production geometry worker
through Hotend's test-only local conversation bridge. All designer and reviewer
replies are fixed in advance. No model, API credential, external network
connection, printer or benchmark submission is needed.

## Reproduce

Start at the repository root on Linux or Ubuntu WSL with the Hotend Python
environment installed in editable mode, cached Cargo dependencies, and a
working sandbox. Pick a new private output directory outside the checkout.
Allow room for a copy of the Python environment and each saved project.

```bash
export CARGO_NET_OFFLINE=true
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"
cargo build --locked --offline -p hotend-sandbox
export HOTEND_SANDBOX_BIN="$CARGO_TARGET_DIR/debug/hotend-sandbox"
python/.venv/bin/python -B benchmarks/review_pilot/run.py \
  "$HOME/hotend-review-$(date +%s)" --jobs 3
```

The stage step copies source files to a fresh snapshot, adds `bridge.rs` there
as a test module and compiles a test executable. The snapshot has a private
Cargo target directory under the output folder. Allow a few extra GiB for
that build. This keeps the replay independent of binaries from other checkouts.
Trials use the normal Hotend run and review limits without a second per-trial
subprocess timer. The only provider endpoint is a
loopback Responses server with an inert credential. The test harness starts a
different isolated data directory for each trial. The only scripted model tool
is `write_model_code`. Neither the grader nor the cases are installed in the
worker package tree. Review settings belong to these temporary projects only.

For separate steps add `--phase stage`, then `--phase play` on the same output.
Play automatically scores its exports. `--phase score` repeats only measurement
of a finished run. A missing export or an unexpected transport response is an
error. Keep failed trial logs and start another run in a fresh directory if
a problem needs investigation.

## Study design

The nine conversations cover marker dimensions, a shaft driving a knob, and
a shoe moving inside a guide. The latter two assembly families include
positive and negative shapes. Some drafts recur to test different offered
edits. Each scenario uses the same initial script and brief in all three arms.
The scorer checks saved source digests and initial STEP exports.
Open CASCADE can write color records in a different order. When file hashes
differ, the scorer requires identical geometric records before the style table,
matching labels and colors and less than 0.000001 mm³ material difference in
both directions for each solid. The off arm opts out. The always and selective arms permit at
most one correction. The ordinary always-on path may re-review that correction.

On an initial designer retry the script acknowledges the concern without
changing the draft. This isolates the separate review policy. A simulated
reviewer makes a prewritten objection or leaves the design alone. For a
contradiction the reply refers to `test:1`. Each defective draft has one
relevant observable issue. A subsequent review, if requested, reports no
further objection. This intentionally tests whether the product independently
detects ineffective or harmful corrections. Other cases include an unjustified
risk, incomplete evidence and a correction that damages a measured dimension.

The [fixture hashes](freeze.json) cover the original inputs, offered responses,
independent checker and Rust bridge. The manifest digest is
`d2156f5696abbeb1456f6d950a68c7091d59da7e7ae34a4fe8e5b9d387871546`.
The exercise contains synthetic public fixtures. Hashes detect drift but provide
no secrecy.

## Interpret the results

`report.json` contains request counts, the active revision, property outcomes,
and elapsed wall time for each local replay. The independent checker imports the
initial and active STEP files. It measures the marker dimensions and volume,
the onset of spindle interference at 1° increments through 10° each way, and
guide travel and lateral contact at six stations. Tests use these concrete
fixture choices for the model's estimates. A correct final design satisfies
every measured property. A regression loses a property that held originally.

An offered proposal may be denied before publication or rolled back afterward.
An accepted change can still fail its original requirement. The governance
test counts each outcome separately. The samples cannot certify continuous
motion, grip under load, material strength, or printability. The scripted calls
have no meaningful paid token cost or model latency. Report results as testing
of review policy only. They do not predict the ability of a live reviewer to
find a problem or a designer to solve it. They are not CAD-bench scores.

## Snapshot of December 18, 2026

The [compact report](pilot.json) records the source snapshot and each of 27
scripted conversations. The nine scenarios use three design families and
share some geometry. Four initial drafts met all measured properties.

| Policy | Final pass | Corrected | Lost a property | Review requests | All requests |
| --- | ---: | ---: | ---: | ---: | ---: |
| Off | 4/9 | 0 | 0 | 0 | 22 |
| Always | 6/9 | 3 | 1 | 14 | 50 |
| Selective | 7/9 | 3 | 0 | 6 | 38 |

Both enabled policies corrected the marker thickness, the slipping knob and
the loose shoe. When the width proof lacked an axis, always-on accepted an
edit that narrowed a correct marker from 28 to 26 mm. Selective reported
the uncertainty and preserved the marker. Two defective guides remained.
Selective declined an edit that left excessive play and one that reduced the
shoe width. Always-on retained the former and rejected the latter.

An earlier staging attempt lacked test data needed for compilation. In the
first complete run, the agent rejected oversized selective instructions
before six reviews could reach the bridge. The report includes that attempt.
We replayed all three policies with more focused review instructions and
a stronger correction guard, then again after removing the redundant
8,000-character limit on system instructions and updating the planner. All 27
starting scripts and initial geometries matched across all three snapshots.
In the latest run nine STEP exports differed from the off arm in style
serialization and passed the geometry comparison.

The last two snapshots yielded identical request sequences, active revisions,
final geometries and grades. Both rejected guide corrections now end in
`unchanged` instead of `explained`. The user sees that the original remains
selected and the side-play check remains open. These replays only exercise
`write_model_code`. They do not test planning calls, measure live model
quality or establish typical request savings.
