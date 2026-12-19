# Hotend website

[hotend.dev](https://hotend.dev/) is a static site. The complete deployment directory is
[public/](public/), including its headers, local fonts, licenses, 3D viewer and downloads.
Changes to this repository do not by themselves publish a website or an installer.

## Preview and check

Run these commands from this directory. The browser checks use the Playwright installation
from the desktop project. Use a second terminal for them while the local server runs.

```sh
python3 -m http.server 8080 --bind 127.0.0.1 --directory public
```

```sh
export NODE_PATH="$PWD/../apps/desktop/node_modules"
node check.cjs http://127.0.0.1:8080
node interactions.cjs http://127.0.0.1:8080
node benchmarks.cjs http://127.0.0.1:8080
```

Use `python3 edge.py https://hotend.dev/` after publishing to compare the deployed
files and HTTP headers. When changing the installer, update the release link,
setup guide, filename, size and SHA-256 in the page and the checks together.

## Model assets

The [bearing mount](public/assets/bearing.py) and its [STEP export](public/assets/bearing-mount.step)
are the source of the illustrated example. The part has not been physically tested.
The desktop tour shows a different project with a simulated printer and slicer.

The studio scripts regenerate the illustration. They are optional for deployment.
Use Hotend's Python environment for CAD and Blender with Cycles for rendering.
Rendering at this resolution writes the two WebP files into the public directory.
If the camera changes, update the camera data in studio/test.json to match the render.

```sh
../python/.venv/bin/python studio/cad.py
../python/.venv/bin/python studio/illustrate.py
blender --background --python studio/render.py -- solid 1800
blender --background --python studio/render.py -- section 1800
```

## Benchmark results

The [results page](public/benchmarks/index.html) opens with the December 19
[CAD-bench comparison](public/benchmarks/cad-bench-2026-12-19.json). Each
build ran the same 17 tasks once through the product bridge with automatic
review off. The control was built from 0.1.5 source. Both runs preceded
the runtime and editing changes in 0.1.6. Keep replays and wall checks
separate from fresh generation scores. Publish only aggregates and digests.

The [engineering checks](public/benchmarks/engineering-2026-12-19.json)
cover two STEP inputs tried twice per build, local geometry and slicing
checks, functional verification and a scripted comparison of review policies.
These checks used development builds. Keep them separate from CAD-bench
and any future evaluations of an installer.

### Public download

The [download section](https://hotend.dev/benchmarks/#data) links to seven December 19
reports and a ZIP with 20 public JSON and JSONL files. The ZIP includes a guide and
SHA-256 checksums. The two model indexes describe separate downloads. The older
`latest.json` file belongs to 0.1.2.

Run `node render-benchmarks.cjs` to rebuild the page and archive. The command
uses Python 3 and its standard library for the ZIP. The `--check` option
rebuilds the archive in memory and compares the bytes. Review the explicit
file list in `benchmark_archive.py` when adding reports. Check every new
report for private identifiers, restricted material and accidental disclosures.

The [run history](public/benchmarks/cad-history-2026-12-19.json) contains 32
bridge runs, the original high score and five repeats, and two earlier diagnostics.
The dated comparisons overlap those 32 runs. The
[separate studies](public/benchmarks/experiments-2026-12-19.json) include two
API campaigns with incomplete coverage, a review comparison using four existing
bridge runs and targeted fit tests. Keep each protocol and denominator visible.

[Verification](public/benchmarks/verification-2026-12-19.json) separates the
released payload from development checks. The
[workflow](public/benchmarks/workflows-2026-12-19.json) and
[manufacturing](public/benchmarks/manufacturing-2026-12-19.json) reports
include failures, controls and diagnostic retries. Do not substitute retries
for original results or conflate a successful slice with a physical print.

### Earlier reports

The December 18 [development snapshot](public/benchmarks/cad-bench-2026-12-18.json)
used prompt revision 2026-12-18.3 once and 2026-12-18.2 twice with review
off. Those runs predate the 0.1.5 installer.

The December 17 [paired runs](public/benchmarks/cad-bench-2026-12-17.json)
used automatic review.
The renderer checks the difficulty weights, the two means, coverage and
the difference between a first CAD pass and a pass including printer checks.
The [manufacturing pilot](../benchmarks/manufacturing/README.md) has a separate
score for the actual placements produced by real slices and for impossible
cases. Generate its report and both pose files with `report.py` before running
the renderer. It checks the pinned task list, outcomes and pose checksums.
Retain the original [December 15 comparison](public/benchmarks/comparison.json)
and its source links. These experiments ran on development builds.

To update the paired section, use aggregate scores with full revision hashes.
Exclude prompts, solutions, individual task data and private logs. For BenchCAD
Public include only diagnostic coverage, never a leaderboard score. Keep the
CADGenBench file validation count separate from shape accuracy.
Update the metadata and JSON link outside the generated section, then run
`node render-benchmarks.cjs` and `node render-benchmarks.cjs --check`.
Run all three browser checks against the preview.

The [December 14 release section](public/benchmarks/index.html#release) shows two measures for
0.1.2. The internal suite counts 11 workflows using [scorer v3](https://github.com/andreyka/hotend/blob/v0.1.2/python/hotend_agent/EVALS.md).
The [CAD-bench adapter](../benchmarks/cad_bench/) runs the 17 public prompts.
The weighted aggregate uses the upstream verifier's overall score. Four of the
prompts had already appeared in our hand-authored geometry tests.

The [0.1.1 results](public/benchmarks/results.json), [manifest](public/benchmarks/baseline-step/index.json)
and [original gallery](public/benchmarks/gallery/index.html) stay together.
Keep those artifacts unchanged when refreshing the current run.

1. Put the reviewed, sanitized summary in [latest.json](public/benchmarks/latest.json).
   Each internal case has a pass flag and all twelve checks. Null means a check
   did not apply. Each external case has its difficulty, build success, task
   score and overall score. Keep the upstream order, including missing rewards.
   Supply unrounded scores. Both suites include per-case review and fix counts.
2. Copy only the available final STEP files to `public/benchmarks/latest-step/internal/<id>.step`
   and `public/benchmarks/latest-step/cad_bench/<id>.step`. Review the headers and
   metadata first. Keep provider histories, private identifiers, machine paths,
   credentials and printer toolpaths outside the site.
3. From the site directory, run the commands below. The Python script uses the
   Hotend environment to generate a display mesh per model and a checksum
   [manifest](public/benchmarks/latest-step/index.json). STEP geometry is evidence
   of the saved design. CAD-bench grades the standalone Python submission.
4. Commit the data and generated files together. The renderer checks suite
   membership and order, tier means, the aggregate score and file hashes.
   The two HTML pages work as static documents. Edit their generated regions
   through `render-benchmarks.cjs`.

```sh
../python/.venv/bin/python render-models.py
node render-benchmarks.cjs
node render-benchmarks.cjs --check
```

Use the local preview server described above or a Pages preview to check the
published summaries, links, galleries and file hashes on phone and desktop.

```sh
export NODE_PATH="$PWD/../apps/desktop/node_modules"
node benchmarks.cjs http://127.0.0.1:8080
```
