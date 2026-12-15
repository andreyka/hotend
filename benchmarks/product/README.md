# Offline product evaluation

These 39 regressions exercise known designs, synthetic reference files and
scripted conversations. They test what Hotend does with a design or an edit.
A green run gives no score for a live model's creativity, visual quality,
arbitrary motion, slicer output or physical performance.

## Reproduce

Use a Linux checkout with the locked Python development environment, Rust
dependencies cached and a working Hotend sandbox. From the repository root run

```sh
set -e
cargo build --offline --locked -p hotend-sandbox
export HOTEND_SANDBOX_BIN="$(realpath "${CARGO_TARGET_DIR:-target}/debug/hotend-sandbox")"
report="$(mktemp)"
python/.venv/bin/python benchmarks/product/run.py > "$report"
diff -u benchmarks/product/results.json "$report"
```

The runner selects exact test cases and rejects skipped, missing or failed
cases. It uses temporary jobs, generated STL and 3MF inputs, and a loopback
provider with recorded replies. It needs no API key, private reference file,
printer or slicer. [Results](results.json) list the cases and SHA-256 hashes
of the principal fixtures. Review a changed fixture before updating this
snapshot. Cases share fixtures, so their count measures regression coverage
and cannot estimate a real-world success rate.

| Area | Cases | What must hold |
|---|---:|---|
| Creative variants | 3 | A steamer-shaped holder expands from one to three pockets. A shallow tray keeps the closed height. Setting the lid aside preserves part dimensions. |
| Reference | 2 | An oval 3MF replaces a round STL and the holder resizes. The visible reference stays out of STEP, 3MF and plate exports. |
| Fit and placement | 3 | Independent solid measurements agree with the stated pocket clearance. The knob joint has evidence and the lid remains unverified. Plate geometry fits with the expected orientation. |
| Parametric edits | 6 | Three keyed docks match analytical STEP dimensions and volumes. A misplaced notch with the same volume and a disconnected slider are detected. |
| Dimension rules | 4 | Suggest a working slider edit with measurements fixed, diagnose a conflicting limit, reject a wrong solid despite passing formulas and reject invalid settings in a sweep. |
| Planning | 4 | Check all eight tolerance corners, reject a nominal fit with insufficient margin, preserve chosen settings and measure an incorrect extent before rounding. |
| Feature edits | 2 | Preview two variants, change a lid while preserving the body and slider, reject a collision and a stale edit, restore a single feature, and apply linked parameter and requirement changes atomically. |
| Estimates | 1 | A design with guessed dimensions reaches a pending proposal in one session with a simulated slicer. A later edit keeps the original job and estimates intact. |
| CAD study | 1 | Recover the right slider for a doubled width, retain corrections on two axes and stop on an unresponsive slider without saving a version. |
| Release | 2 | A fused roof or a thin web across a spring slot blocks removal. |
| Mixed fit | 1 | Find the binding combination for a printed peg inside a purchased sleeve. |
| Motion | 7 | Check slides, hinges, coordinated travel and a pin inside a tube. A translating box must catch a thin obstacle between sampled positions. See [motion limits](../../docs/MOTION.md). |
| Multi-turn edits | 3 | A slider survives a rewrite. Review rolls back a changed measurement. A maker's locked dimension survives failed drafts until explicitly changed. |

## Manual review

Record the revision, brief, reference, parameter settings and artifacts.
Use **0** for a failed criterion, **1** for a partial result, **2** for a
fully met criterion and **unassessed** for missing evidence. Report criteria
individually. Keep any fit or motion failure visible regardless of appearance.

| Criterion | Evidence for a 2 |
|---|---|
| Visual intent | Two reviewers independently recognize the requested form in unlabeled renders. Both identify the intended distinguishing features. |
| Finish and variation | Matched front, side and three-quarter views show consistent edges, proportions and seams. The variants visibly differ in the requested way. |
| Printed fit | Record material, printer, settings, target tolerance and measured clearance for each interface. Actual mating pieces seat and release as specified. |
| Physical use | Record the intended travel, load and cycle count before assessment. Document whether the assembly reaches its endpoints, stays stable and avoids binding or damage through the trial. |

No manual scores are included in the automated snapshot.
