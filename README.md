<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/assets/hotend-logo-dark.svg">
    <img src="docs/assets/hotend-logo-light.svg" alt="Hotend" width="230">
  </picture>
</p>

<p align="center"><strong>Idea in. Part out.</strong><br>
A desktop AI agent for editable solid models, geometry checks and print preparation.</p>

<p align="center">
  <a href="https://hotend.dev">hotend.dev</a> ·
  <a href="https://hotend.dev/benchmarks/">Benchmarks</a> ·
  <a href="ARCHITECTURE.md">Architecture</a> ·
  <a href="#security-model">Security model</a> ·
  <a href="#status">Status</a>
</p>

---

You describe the part you want. An AI agent, running on your own API key, writes it as
parametric [build123d](https://github.com/gumyr/build123d) code. That code runs in a sandbox.
Hotend checks the geometry against design requirements, then assesses printability
for your printer. You can review a valid design even if it exceeds the printer's limits. A vendor slicer turns it into a
print job. You, never the AI, confirm the print.

Start with a description. Sizes and specifications are optional. Hotend can build
with adjustable estimates. Actual fit depends on the object, material, printer
and orientation. A small test piece can help check a critical interface.

### Start from an existing STEP

Choose **Open STEP** or run `hotend project import-step part.step --name "Bracket"`.
The file opens locally as version 1. Ask for a change such as “Enlarge the
mounting hole to 6 mm and keep the other holes where they are.” Check the new
version with **Measure** or revert to the original. If an export name
is taken, Hotend keeps the existing file and shows the numbered name it used.
This applies to generated designs, imported STEP projects and gauge files.

Use a self-contained .step or .stp file up to 64 MiB containing closed solids.
Hotend keeps a local copy and preserves the solids' positions. It does not recover
a feature tree, assembly constraints, colors or part names. Opening a file needs
no model key. A later AI request can send derived dimensions, images and model
code to your chosen provider. Check critical interfaces before printing.

### Check the design before preparing a print

**CAD checks** cover the solids, dimensions, fits and motion that Hotend can measure.
**Printer checks** cover reach, wall thickness for the fitted nozzle, fine features,
bed contact and overhangs. A requested wall thickness remains a design requirement.
A model that exceeds the bed size can still be reviewed at its original scale.
A failed printer limit still blocks slicing and print proposals.

An explicit minimum applies even to a small patch. Hotend flags measured
shortfalls on new builds and when opening older results that recorded them.
An estimated minimum stays advisory. Wall sampling can miss local defects.
If changing a dimension leaves the saved bodies identical, Hotend flags it
for inspection. Rounding or a size used only by a check can explain that.

When you change the printer, material, nozzle or calibration, a new slice can
still use the original geometry. Print review marks affected evidence out of
date. Choose **Rebuild for current settings** or run `hotend rebuild` to check
the saved script and sizes again. This creates a separate version even for a
design without sliders. Inspect the new shape and slice that version before
handoff. Hotend keeps the original version and never starts a print for you.

For a moving assembly, describe what should move and what should stay put.
For example, “The knob must turn the shaft, and the shaft should spin freely
in the sleeve.” Hotend can probe the actual parts for slip, binding, play,
seating and rigid stops. It reports estimates and unresolved checks. These
geometric tests cannot tell you how much force a printed joint will hold.
See [assembly placement and interface checks](docs/ASSEMBLY_FRAMES.md).

When size is the only failed check on a single solid, choose **Create split copy**
in Design or Prepare. The command line equivalent is
`hotend project split-for-print PROJECT --version 1`. Hotend checks a fresh STEP
export and tries two to eight equal sections along one axis. It checks the assembled
shape against the source and verifies the exported pieces before opening a separate
project. A failed attempt leaves the master unchanged. The pieces have flat mating
faces. Choose a joining method and test the seams before relying on them. Hotend
does not add fasteners, verify joint strength or start a print.

### Review the sliced paths

For a single part, Hotend can try one extra orientation. It usually checks the
original pose after a turn. If that comparison does not apply and supports use
enough filament, Hotend looks for a stable face that places the overhangs
closer to the bed. Both slices must pass the normal print checks.

Open **Inspect sliced paths** in Prepare to see the estimated filament used by
supports, first-layer contact and any orientation comparison. For a single spool
with measured mass and length, Hotend also estimates the grams and percentage
used by supports. The [support material evaluation](benchmarks/manufacturing/holdout/RESULTS.md)
shows when a change of orientation helps.
An explicit orientation such as `hotend prepare --up part=+z` keeps your choice.
Test pieces, multiple copies and assemblies skip this comparison.

Use `hotend inspect-gcode part.gcode --json` for a read-only look at an
uncompressed file from Bambu Studio, PrusaSlicer, OrcaSlicer or Cura.
Model path bounds exclude supports, skirts and brims. Without a reliable
line width, the inspector leaves model size and contact unknown.
Inspection never authorizes printing. See the [offline evaluation](benchmarks/manufacturing/external/RECHECK.md).

## What makes it different

- **Editable solids.** Keep the script and slider settings in your project. Export STEP
  solids for compatible CAD tools. STEP alone does not include Hotend’s feature history.
- **Fit checks.** Hotend uses calibration when available. Inspect measured clearances for
  declared mating features, check assumptions and print gauges where needed.
- **Dimension rules.** Declare [relationships between sizes](docs/DESIGN_LAWS.md)
  to catch incompatible settings before CAD runs. Hotend can show a failing slider
  combination or suggest a verified numeric edit while keeping measurements fixed.
  [Plan a design](docs/DESIGN_PLANNING.md) to account for assumed tolerances,
  try settings without saving, and measure the finished part against a locked size.
- **Assembly review.** Describe which parts should line up. Hotend can estimate
  missing sizes, check signed spacing, and inspect bore positions in the exported
  STEP. It can [repair one feature](docs/MODULAR_DESIGN.md) and check that a
  named part stayed unchanged. See the [spaced panel example](docs/DESIGN_PLANNING.md#check-an-assembly-layout).
- **Geometry checks.** Hotend checks solids, watertightness, build volume and
  unintended overlap in the modelled position. Declare [motion paths](docs/MOTION.md)
  to check slides and hinges. [Joint checks](docs/JOINTS.md) also measure running
  gaps, derive gear motion, probe engagement and test assembly order.
  [Inspect a joint profile](docs/JOINTS.md#check-both-sides-of-a-joint) to
  distinguish one tight wall from a loose opposite wall, check a retaining
  shoulder or measure how far an insert stands above its rim.
  Hotend reports when the check covers the whole
  translation and when it covers sampled poses. Deformation and performance under
  load still need verification. Hotend samples wall thickness and reports warnings
  for overhangs, bed contact and small features.
- **Fit trials.** Check [clearance across manufacturing variation](docs/FIT_TOLERANCES.md)
  and [phone case retention and release](docs/CASE.md). Build a [matched threaded pair](docs/THREADS.md) to test a custom
  profile and clearance before committing to the full design.
- **Large models.** Local builds and STEP imports get 15 minutes per job, or
  30 minutes on constrained machines. Hotend queues work when capacity is tight.
  [Long-running jobs](docs/MESSAGE_LIMITS.md#long-running-jobs) explains the
  optional override, cancellation and the job log.
- **Message limits.** Set a [request or token reservation limit](docs/MESSAGE_LIMITS.md)
  for the designer, automatic reviews and corrections together. Both are optional.
- **The agent cannot print.** It can only propose a job. You review a summary computed from
  the sliced file itself and confirm in a native dialog the agent cannot reach.
- **Your key, your machine.** Bring your own model provider key. Only the Rust core reads
  keys. AI-written code and the agent run in a sandbox with no network of their own.
- **It looks things up.** When a request leaves sizes open, the agent can research them on
  the web, within limits the core enforces, and records its sources.

## Benchmarks

On December 19, a development build with the engineering checks scored
**0.7631** across 17 CAD-bench tasks. The v0.1.5 source control scored
**0.7701**. Both built all 17 parts and received full credit on the same nine.
These were fresh supervised bridge runs scored locally. The later v0.1.6
runtime and reviewer changes have no separate CAD-bench score.

In an offline stress check, the updated runtime completed both STEP imports
in each of two rounds at 0.30 CPU. The earlier runtime timed out on the larger
file in both rounds. In the functional checks, the stronger checker correctly
resolved 23 of 60 decisions and left 37 open, unchanged from the prior run.
[Results and testing conditions](https://hotend.dev/benchmarks/).

On December 18 a development build scored **0.7156** across 17 public CAD-bench
tasks with automatic review off. All 17 exported valid STEP files. Nine earned
full credit and two triggered minimum-wall warnings. The previous two runs
averaged **0.7129**. One new run cannot establish a reliable improvement.
[See the results and testing conditions](https://hotend.dev/benchmarks/).
The v0.1.5 installer includes later changes and has no separate score.

The [December 17 comparison](https://hotend.dev/benchmarks/) tested two
development builds on the same 17 public CAD-bench tasks, twice per build.
The candidate ([2057bc6](https://github.com/andreyka/hotend/commit/2057bc6beddae4641f67288b532b1c7beca887a7))
averaged **0.7296** and the control
([6dfdb71](https://github.com/andreyka/hotend/commit/6dfdb71b03d436654981057952f358c337454433)) averaged **0.7118**.
First-attempt CAD passes rose from 26/34 to 30/34. Each build earned full credit
on 18/34 submissions. One task accounted for 72% of the gain. We used supervised
ChatGPT sessions, automatic review and the upstream scorer. The v0.1.4 installer
includes later changes and has no separate CAD-bench score.

[Download the paired results](https://hotend.dev/benchmarks/cad-bench-2026-12-17.json)
or [compare earlier runs](https://hotend.dev/benchmarks/#history), including the
December 15 control mean of 0.7304.

In [separate checks](https://hotend.dev/benchmarks/#benchcad), 77/81 CADGenBench
STEP files passed validation. We did not measure target geometry accuracy.
We also exercised all 100 BenchCAD Public cases locally. The earlier BenchCAD
2.1 sample check averaged 0.5743 across nine examples. We have no Core score.
The [BenchCAD Harbor adapter](benchmarks/benchcad/README.md) supports separate
Public and Core workflows. The [CADGenBench runner](benchmarks/cadgenbench/README.md)
prepares 49 drawing tasks and 32 STEP edits. Both include scripted integration
checks. Only trials with real model responses can measure modeling quality.

The [December 14 results](https://hotend.dev/benchmarks/#release) cover Hotend 0.1.2 with
Claude Fable 5.2 and automatic review enabled. We ran each task once.

- **Workflow** · All 11 designs built and queued simulated print proposals. Ten passed
  the requirements check, eight passed the shape check and two passed all applicable
  checks. The report preserves the original [v3 scoring](https://github.com/andreyka/hotend/blob/v0.1.2/python/hotend_agent/EVALS.md)
  and annotates known misses. [Scorer v4](docs/SCORING.md) is for future runs.
- **CAD-bench** · The [17 public tasks](benchmarks/cad_bench/README.md) earned a
  weighted 0.611 out of 1. Fifteen programs built in the verifier. The four hardest
  tasks averaged 0.116. Excluding four earlier development examples gives 0.554
  across the other 13 using the same tier weights.

[Inspect 27 saved designs](https://hotend.dev/benchmarks/models/) or
[download the per-case results](https://hotend.dev/benchmarks/latest.json).
No physical prints were started.

The [December 13 benchmark](https://hotend.dev/benchmarks/#archive) used Hotend 0.1.1 with a
simulated slicer. All 11 designs built, 10 passed the shape check, and 5 passed the
requirements check. None passed every step through a pending print proposal. You can
[inspect the solids and download STEP files](https://hotend.dev/benchmarks/gallery/)
or [download the per-case results](https://hotend.dev/benchmarks/results.json).
The separate geometry trials on that page use hand-authored parts.

## Start with an idea

Try “Make me a clip for my charging cable.” You can leave the diameter, style
and other design decisions to Hotend. It can start with an estimated 6 mm
diameter, check the modeled opening and explain how a thicker cable might fit.
Add a measurement or preference whenever you like.

- **Use the estimates.** Choose **Prepare with estimates** or ask Hotend to prepare
  a print. The print review keeps the uncertain sizes visible. You still decide
  whether to start the printer.
- **Change an estimate.** Edit it in **Sizes**. This rebuilds the design locally
  and keeps the value labeled as estimated. No AI key is needed for the edit.
- **Supply a measurement.** Tell Hotend the actual diameter, for example
  “My cable measures 7.5 mm.” Hotend can rebuild around that measurement.

Estimated dimensions can be wrong. A small test piece can help check an uncertain
fit before using more filament. Failed geometry checks, incompatible printer
settings and final print confirmation still apply.

## Changing just one feature

Try “Add a shallow label recess to the lid and
keep the box exactly as it is.” Hotend can compare two options, check the
box against the original solid and save the chosen lid. You can leave the
depth to Hotend. Ask to restore an earlier lid to keep other changes,
such as your new box width. Use version history to see the change in 3D.

See [how feature edits work](docs/MODULAR_DESIGN.md) for an example and
the limits of the geometry check.

## Working with measurements

Prepare shows unresolved measurements and missed requirements
before slicing. Follow the advisory back to the relevant size or design check. You can
still make a test piece. Confirming one dimension of a fit keeps the other dimensions
open until you have evidence for them. A part can fit in its final position and
still be difficult to insert. If a retaining lip blocks insertion and its flex is
uncertain, Prepare links to the fit check so you can test the lip first.

Keep the measured size separate from the clearance. For a 6 mm cable, enter 6 mm.
The opening can be wider to allow for removal and printer variation. Hotend now shows
the designer which inputs are declared measured, guessed or calibrated.

To protect measurements in a message, put each on its own line. This example sets a
tray width and the minimum usable space inside it.

```text
lock width = 80 mm
lock cavity_min room tray = 65 x 40 x 12 mm
```

The first line protects a parameter. The second requires a geometry check for the
space inside the part. To correct the parameter, send `set width to 85 mm` on a line
of its own. See the [design rules](docs/PROTOCOL.md#comparing-alternatives) for
alternative layouts and [through-hole checks](docs/FEATURE_MEASUREMENT.md) for
mounting patterns. An [automatic repair](docs/DESIGN_REPAIR.md) can use remaining
requests in the same message and incur additional provider charges.

## Status

Early, and honest about it. Hotend runs from a checkout on Linux and on Windows through
WSL2, and on Windows from its own Setup ([`docs/INSTALL.md`](docs/INSTALL.md)), which has been
run on one PC so far. Updating to a later release and uninstalling have not been tried.

**Works today**

- The sandbox for every child process that runs model-influenced code (the CAD engine, the
  agent, the slicer): no network, writes only to its job folder, resource caps, whole-tree
  kill. Landlock and seccomp, Linux only.
- The CAD engine: runs a model script, checks it, and writes STEP, 3MF, STL, a mesh for the
  3D view and PNG views.
- Proven Fit: calibration table, paired feature cards (snap lid, peg and hole, screw boss),
  gauge plates, and the check that measures every declared fit.
- The core: project store with immutable versions, tool gateway with an audit log, key
  storage, and the egress filter that is the agent's only way to a model provider.
- The agent. It has been run for real with Anthropic. OpenAI, Google, OpenRouter and Ollama
  are implemented from their public API documentation and not yet run against the real
  services.
- Web research through a search service (Keenable, run for real; Tavily, not yet) or through
  the model provider's own search (Anthropic only, not yet run for real). It is off until
  you agree once per source.
- Slicing with an installed Bambu Studio, run headless inside the sandbox, and a G-code
  check that every X2D file must pass before it can be reviewed or delivered.
- Print preparation: orientation, copies and plate layout.
- The way to a print: propose, review, confirm, then deliver to the simulated printer, as a
  file for Bambu Connect, or into a folder. A real print has gone from the application
  through Bambu Connect to an X2D.
- The desktop application (`apps/desktop`): projects, conversation, 3D view, sizes with
  sliders, checks, plate, slice summary, print review, snapshots and settings.
- Reports of how a print came out, from the command line (`hotend print outcome`): kept with
  what the print was decided with. A fit reported right counts as proven for later versions
  while nothing it rests on changes; reports of prints that did not stick raise the sticking
  level of later plans (`hotend print history`); a print reported fine can keep its sticking
  settings as proven (`hotend baseline keep`); the assistant is shown the results of the
  version line. In the window the report form is connected: the Print stage asks how a
  print came out and keeps the report the same way. A report also answers, for each thing the
  part must do, whether the print did it (yes, no or not tried), kept with what that row said
  when it was printed. When a linked printer reports that a print Hotend followed has ended,
  the window asks for a report of it, prefilled with what the printer said; the printer's word
  is a hint, and the report is yours.
- Guesses named at the decision to print: a size or an opening that rests on a guess is
  listed in the print review and the confirmation. Estimates are advisory.
- Devices of your own: a device you own can be described in a file in the `devices` folder
  of Hotend's data folder. Hotend checks the file before it is used.
- What a product is for, the use contract: a script says what kind of thing the product is
  (a kind card each for a case, a holder, a stand, a clip, a bracket, an enclosure and an
  articulated part, with the ways such a thing is known to fail) and what it must do, each row
  tied to one way of proving it: a check Hotend runs, a test piece to print, a size to
  measure, or a plain "Hotend cannot check this". The Proof list, the print review (the use
  table: each row, its state and the next step while it is open) and the command line show
  it; a row that rests on a guess says so, and a report of a print can prove a row or show it
  was not met. The print review also names the fit class of every pocket for a real thing
  ("loose, drops in with room around it; nothing holds it in").
- Checks for the use contract: whether a lip holds a thing in (two opposite sides held along
  at least half of their straight length with no gap over 40%, or all four corners; where the
  lip ends on a rounded edge of the thing, the check says the hold rests on a guess and asks
  for the test piece), whether the material takes the heat of the place where the part is
  used (a named place, or an assumed one the maker is told about and can change by naming
  another place), and whether a stand stays up with the thing on it, at a sparse and at a
  solid print, including a light tap on the thing's face. Every threshold is a guess with its reason and is said as one. These are
  shape and statics checks only: grip force, strength, friction, a soft material bending,
  wear and fusing are not computed, and no message promises that a part holds.
- **Design review is off by default.** In Settings → AI model → Design reviewer,
  choose **Selective** under **When to review** to skip routine, measured parts.
  Hotend asks for one independent review when an assembly, motion, visual request
  or unresolved property needs a closer look. Choose **Report only** for advice.
  **Allow one repair** lets the designer address one measured mismatch. For
  example, if a sliding shoe has excessive lateral play, Hotend can check a
  narrower guide while preserving the shoe's specified width. The original
  measurement must pass and the exported STEP must check out. A suggestion
  about appearance stays in the chat. You can still edit estimates yourself.
  Use `hotend settings set --reviews selective` to choose this mode from the CLI.
- **Every eligible design** asks for review after each successful new draft.
  The designer can respond and the reviewer can look again. The default is up
  to three corrections, adjustable from zero to five. Both modes require a
  successful file comparison and no blocking design errors. If a saved repair
  loses a protected result, Hotend returns to the previous version and keeps
  both in history. Reviewer comments cannot verify fit or approve a print.
- The reviewer receives views, sections, your messages and measured results.
  With separate permission, a reviewer using the same provider may see up to two
  reference images already sent in that chat. Choose the designer's cloud model
  or a separate reviewer. Local review requires an explicitly selected Ollama
  vision model. A cloud reviewer uses your key. Up to 60 reviews and 45 answers
  can start in 24 hours on one computer. You can stop at any time.
  The [offline policy pilot](benchmarks/review_pilot/README.md) compares all
  three settings using the same drafts and scripted responses.
- The printer's camera (Bambu Lab, over your own network; off until you switch it on in
  Settings, Printer). During a print that Hotend follows, it takes a still after the first layer,
  now and then while it prints, at the last layer and at the end, decodes it in the sandbox
  with Cisco's OpenH264 decoder and draws it again, so nothing of the camera's file but its
  pixels is kept. The print panel plays a print's stills and can watch the print over
  one connection: a moving picture, several pictures a second while the view is open (shown
  only, kept nowhere). The printer's live view for the local network must be switched on at
  the printer, and the printer stays connected to Bambu's cloud as before. An AI check,
  enabled separately in v0.1.1, sends a few of the
  stills (3, 5 or 10 a print; the card says what one look costs) to your own model, which says
  whether the print looks fine; its words are a note for you, and Hotend never pauses, stops
  or changes a print because of them. Camera pictures can show part of the room around the
  printer. The v0.1.0 installer enabled AI checks by default when you enabled the camera.
  This build asks you to opt in again. Local copies are kept under `camera`, one folder per
  print: delete a print's pictures below it in the print panel, or remove that folder (or the
  whole `camera` folder) by hand.
- Test pieces: a region of a part can be printed alone first, to try an opening that rests
  on a guess. With the real Bambu Studio, a test piece of a synthetic shape has been sliced
  after its whole part, checked like any file and reviewed; none has been printed yet.

**Simulated or unproven**

- `hotend demo` replays a written conversation instead of asking a model, slices with a
  stand-in slicer whose output is not printable, and uses a simulated printer. It says so in
  its output.
- The interface is tested in headless Chromium against a development bridge. No automated
  test opens the desktop application's own window. On Windows and macOS the application was
  type-checked, never built or run.
- Finding a printer (`hotend printer discover`) is tested on loopback with made-up
  announcements only and has not heard a real printer. Under WSL2's NAT networking expect an
  empty list; type the address and serial from the printer's network screen instead.
- Read-only printer status (subscribe only; Hotend sends the printer no command) is tested
  against a stand-in broker and has read one real printer: it connected, signed in and
  parsed a full report. Tying a report to a Hotend job by the name the printer reports rests
  on one observation of that name; the window says how a job was matched, and a match by name
  is never called the checked file.
- The camera has shown pictures of one real X2D in the watch view of an installed Hotend, with
  the decoder fetched by the card's button: first with one new connection for each picture,
  then over the one connection the watch view now holds open, both in the person's own Watch,
  with the camera's key pictures only (about one a second). The moving picture has since been
  seen there on the same printer, during a print; its rate on a real printer has not been
  measured, and its times and its failures are tested with a stand-in camera and made-up
  video. The pictures Hotend takes by itself during a print and the AI check have not been
  tried on a real printer; their tests use a stand-in model and stand-in stills. The camera
  card's Fetch button downloads Cisco's video decoder and Cisco's licence from Cisco's own
  addresses; the fetch is tested against a local stand-in server, and Hotend uses the file
  only when its SHA-256 is the one Cisco publishes. Decoders are pinned for Linux x86-64 only.
  The printer's own timelapse file is not fetched.
- TPU: Generic TPU from the outside holder of the main nozzle, on the Textured PEI Plate only
  (the other plates are refused until a TPU slice there is measured). Its outer wall is held to
  30 mm/s, leaning walls included. Three printer lines of its own (two in the start routine, the
  chamber cooling line in the print) pass the G-code check for TPU jobs only. The preset states
  no hardness; the plan says it is meant for TPU of about 95A and that softer TPU is not
  supported yet.
- X2D facts are verified in real slices, none yet on a printer. A fitted 0.4 mm nozzle is
  assumed until you set it, and the print review says so.
- PETG is sliced by the real program on the Textured PEI, High Temp and Engineering plates,
  its print settings are proven and its file passes the G-code check to the reviewed proposal;
  no PETG print has been made on a printer yet.
- Supports (switched on by the rules, with the installed tree kind and 30 degree angle, and
  asked from the bed only or from anywhere): sliced with supports and checked with the real
  program for 15 slices, five parts in pla-generic, pla-basic and petg-basic on Textured PEI;
  no print with supports has been made on a printer yet. Where the slicer puts the supports
  is its own choice; Hotend checks that the file has support material and states what was
  asked. Supports that would cross the edge of the plate are cut off by the slicer without a
  word (measured 30 November 2026: a box at the layout's margin had its supports end 1.39 mm
  from the edge, 3.9 mm short). Hotend keeps room for supports in the layout, lays a piece
  too large for that room out alone and says so, and warns when support material in the
  sliced file ends at the edge, but it cannot see what was cut. Normal supports are not
  measured. Only the rules decide on or off; a person's own "off" needs the window and
  comes later.
- PETG at adhesion level 1 on Textured PEI asks for a first-layer bed of 75 C. Above 70 C
  the printer's start routine writes a Z trim Hotend has not measured (and the G-code check
  refuses), so the plan blocks such a plate before it is sliced and says what can be done;
  with or without supports. On High Temp and Engineering the same plan is held to 70 C.
- Tall parts: Hotend does not slice a plate whose tallest piece, as laid out, is taller
  than 143.8 mm on the X2D. This is by design and stays so: for taller parts the printer's
  start routine adds commands that Hotend's G-code check does not pass (measured 30 November
  2026 at 0.20 mm layers: none at 143.8 mm, three at 144.0 mm; and on 1 December 2026 with the
  0.25 mm first layer of level 2: none at 143.8 mm). The plan stops such a plate before
  slicing and says what can be done: lay the part down, split it, or make it 143.8 mm or
  lower. Parts up to 143.8 mm print as before.
- Default fit numbers are general FDM practice until you print a gauge and record what you
  measured.
- Only a joint made with a feature card is verified. A hand-made gap in model code is
  flagged as a warning, not proven.
- The macOS sandbox is written and untested, so it stays off. The Windows sandbox is not
  written; on Windows, Hotend runs inside WSL2.
- A few tests measure local reference files: other people's designs, which are not in the
  repository. They run only when `HOTEND_REFS_DIR` names the folder that holds the files and
  their list (`reference-models.json`); `scripts/test-all.sh` says when they were left out.

**Not built**

- An installer for Linux or macOS. There the application runs from a checkout only.
- Control of a real printer. Prints are handed to Bambu Connect (Windows and macOS) or
  written to a folder, and you start them yourself.
- Delivery for printers other than the Bambu Lab X2D. A Prusa profile can be sliced; its
  files are not checked or delivered yet.
- Colour planning, organic shapes and mesh generation.

**Updating and going back**

Close Hotend and copy the complete data folder before upgrading. Use a separate copy for
testing. Restoring the pre-upgrade backup is the supported way back. Cross-release upgrades,
downgrades and uninstall still need testing on Windows.

| Build | Data and settings |
| --- | --- |
| v0.1.0 pre-release | Database schema 9 adds chats. Builds supporting only older schemas refuse it. Older settings readers may discard fields on save. |
| v0.1.1 pre-release | Same database schema. Existing camera sharing needs a fresh opt-in. The message budget is capped at 100 requests. New export comparisons ignore old cache entries and recompute on demand. |
| v0.1.2 pre-release | Existing version history remains readable. New builds record protected measurements in `design.json`. Back up before updating. Older engines cannot build scripts using `through_bore`. |
| v0.1.3 pre-release | Back up before updating. Earlier builds may not recognize new feature edits, gear recipes or motion checks. Keep the newer version for projects that use them. |
| v0.1.4 pre-release | Back up before updating. Use this version or newer for imported STEP projects, split copies and assembly checks with radial clearance targets. |
| v0.1.5 pre-release | Back up before updating. Keep this version or newer for projects using the new assembly frames and interface checks. Check your automatic review preference after updating. |
| v0.1.6 pre-release | Back up before updating. Rebuild older projects to refresh measurements and print checks. Check the saved review setting before enabling a reviewer. |
| Earlier projects | Saved scripts and reports remain in history. Older fit records with a different identity hash may reopen a question. Verify the fit again before relying on it. |

## Install on Windows

Setup installs Hotend for one person inside its own WSL distribution, says first what it
downloads and from whom, and puts Hotend in the Start menu.

You need:

- Windows 11, or Windows 10 version 2004 or later, on a 64-bit Intel or AMD processor;
- the Windows Subsystem for Linux (WSL) 2.4.4 or later: `wsl --version` shows it,
  `wsl --install --no-distribution` installs it and `wsl --update` updates it;
- about 8 GB free on the drive of your user folder, and an internet connection.

Download the [v0.1.6 Windows pre-release](https://github.com/andreyka/hotend/releases/tag/v0.1.6).
The installer is unsigned. Before
running it, compare the following result with the SHA-256 shown on the release page.

```powershell
Get-FileHash .\Hotend-Setup-0.1.6.exe -Algorithm SHA256
```

What Setup does step by step, how to update and uninstall, where your key is kept, what to do
when the window does not open, and where the licences are:
[`docs/INSTALL.md`](docs/INSTALL.md).

## Quick start (Linux or WSL2, Ubuntu 24.04)

```bash
git clone https://github.com/andreyka/hotend && cd hotend
bash scripts/setup-wsl.sh --apt      # checks the machine, installs what is missing, builds,
                                     # then runs `hotend doctor`
target/debug/hotend demo             # the whole loop offline, about 40 seconds
target/debug/hotend demo --simulate-print   # the same, then asks you and runs the job on
                                     # the simulated printer (nothing is printed)
bash scripts/test-all.sh             # the full test run, then the demo; about half an hour
```

The sandbox needs Linux 6.2 or newer. On WSL2, run `wsl --update` in PowerShell if
`hotend doctor` says the kernel is too old. These commands make a debug build.

`setup-wsl.sh` installs for your user, when they are missing: rustup, uv, Node 22 (Ubuntu's
own is too old; the official archive, checked against a SHA-256 in the script), pnpm, the
interface's packages and the Chromium the end-to-end tests run in. System packages (a C
compiler, the WebKitGTK and GTK headers the desktop application is built against, a
virtual screen for the dialog test) are installed only with `--apt`; without it the script
prints the exact `apt` command and stops. If you already have a Chromium, name it and nothing
is downloaded: `HOTEND_CHROMIUM=<program>`, for both scripts.

`test-all.sh` runs a few steps only where they can run, and its summary says which were
skipped and why:

- the tests that need a real PrusaSlicer, when `prusa-slicer` is on PATH (it also prints
  how many Rust tests cargo ignored and which);
- the tests that measure the local reference models, when `HOTEND_REFS_DIR` names the
  folder that holds them and their list (`reference-models.json`). They are not in the
  repository, so on any other machine this step is skipped;
- the native print confirmation, when `xvfb-run` and `xdotool` are installed
  (`setup-wsl.sh --apt` installs both).

A first real conversation, with your own key:

```bash
# Without a keychain, as on WSL2, keep keys in a file of your own: add --secrets file to both
# commands, `key set` and `chat`, or set it once for the shell: export HOTEND_SECRETS=file
target/debug/hotend key set anthropic    # typed at a hidden prompt, never an argument
target/debug/hotend chat "Cable box" "A box that hides a power strip, with a snap-on lid" \
    --provider anthropic --model <model id>
target/debug/hotend project show "Cable box"
```

Real slicing needs your own slicer. Hotend detects an installed Bambu Studio or PrusaSlicer,
checks its version, and runs it inside the sandbox. It bundles no slicer.

With Bambu Studio the settings are the system profiles of its installation plus Hotend's own
print settings, and you choose the build plate (`hotend settings set --plate-type ...`). For
PrusaSlicer put your settings under
`<data-dir>/slicer-profiles/prusa-slicer/{machine,process,filament}/`
(`docs/PROTOCOL.md`, section 6); without them a generic demo profile is used, and the result
says so.

The desktop application, from the checkout:

```bash
cd apps/desktop
# The window, on a scratch data folder; the first start compiles for a while. A window
# started this way loads its interface from the development server on port 1420
# (apps/desktop/README.md says what follows from that).
HOTEND_DATA_DIR=~/hotend-scratch pnpm tauri dev

# The interface in a browser instead, against a scripted core (no model, no key,
# simulated printer); apps/desktop/README.md has the details:
cargo build -p hotend-desktop --features hotend-desktop/dev-bridge -p hotend-sandbox -p hotend-slicer
../../target/debug/hotend-bridge  # prints {"url": ..., "token": ...}
pnpm dev:bridge                    # then open http://localhost:1420/?bridge=<url>&token=<token>
```

If the checkout is on a Windows drive (`/mnt/d/...`) builds are much slower there. Keep the
build outputs on the Linux filesystem:

```bash
export HOTEND_CACHE_DIR=~/.cache/hotend      # put this in ~/.bashrc
bash scripts/setup-wsl.sh
```

That moves the cargo target directory and the Python environment to
`~/.cache/hotend/target` and `~/.cache/hotend/venv`, and the binary to
`~/.cache/hotend/target/debug/hotend`. To run that binary from a shell without the
scripts, also set `HOTEND_PYTHON=~/.cache/hotend/venv/bin/python` and
`HOTEND_PYTHON_SRC=<checkout>/python`. If you work as root, pick a folder other users can
enter (`/var/cache/hotend`): one sandbox test repeats its checks as the user `nobody`.

## Commands

`hotend --help` and `hotend <command> --help` describe every option. Projects live in the
data directory: `--data-dir`, else `HOTEND_DATA_DIR`, else the platform's data folder
(`~/.local/share/hotend` on Linux).

| Command | What it does |
| --- | --- |
| `hotend doctor [--json]` | Reports the sandbox, the Python environment, an engine self-test and an agent self-test (both run for real in the sandbox; the agent replays a written conversation, no model is asked), whether a sandboxed job can reach the folder of the key file when keys are kept in one, the slicers with the version policy's verdict and the printers each serves, the printer, and the key stores. Exits 1 if a hard requirement is missing and names the fix |
| `hotend demo [--out <dir>] [--simulate-print]` | The offline end-to-end run on a cable box: describe, contract, code (the first version fails a check), fix, checks, views, mesh, prepare and slice, pending print job, G-code check with the confirmation summary. With `--simulate-print`, and only after you type `yes` at the terminal, the job runs on the simulated printer to its end. Uses its own data directory inside `<dir>` |
| `hotend project import-step <file> [--name <name>]` | Start a project with an editable local copy of a STEP model |
| `hotend project new <name>` / `list` / `show [<project>]` | Projects, their versions, print jobs and conversation |
| `hotend rebuild [--project <p>] [--chat <chat>] [--json]` | Rebuilds the current saved design and sizes with the current settings. |
| `hotend build <model.py> [--param k=v] [--project <p>]` | Builds a model script in the sandbox and stores it as the next version of the project (named after the file by default) |
| `hotend param set <name> <value>` | Rebuilds the current version with one parameter changed, as a new version |
| `hotend versions` / `hotend revert <n>` | Lists the versions; makes an earlier one current again (nothing is removed) |
| `hotend snapshot create\|list\|export\|restore\|delete` | Names a version, writes a named version's files into a folder, goes back to one |
| `hotend checks [--only a,b]` | Runs the checks on the current version |
| `hotend measure --query '<json>'` | Exact measurements on the current version |
| `hotend questions` | What the version's contract still asks you, because it rests on a guess |
| `hotend export --format step\|3mf\|stl [--out <dir>]` | Writes the current version (or `--version n`) as files |
| `hotend views [--view iso] [--section XZ@5] [--out <dir>]` | Renders PNG views, optionally cut open |
| `hotend prepare [--copies part=n] [--up part=-z]` | Lays the version out for printing: orientation of each part, copies, plates |
| `hotend plan show` / `explain` | Hotend's print settings for a plate, what is assumed or still to answer, and the reason for each value |
| `hotend slice [--profile <id>] [--fake]` | Prepares the current version if needed and slices the plate with an installed slicer; `--fake` uses the stand-in |
| `hotend inspect-gcode <file> [--json]` | Reads plain G-code up to 1 GiB and reports layer count, path bounds and available contact estimates without opening a project |
| `hotend gauge [--card '<json>'] --out <dir>` | Writes a gauge plate (3MF and views) for the version's joints or for the given cards |
| `hotend calibrate [--reading hole:<drawn>=<measured>]` | Records what you measured on a printed gauge into the printer's calibration table, dated by Hotend; without a reading, shows the table |
| `hotend baseline set` / `show` / `remove` | The sticking settings of a print you reported as good: the floor for later plans on the same printer, plate and material |
| `hotend printers` | The printers a job can run on (one, simulated) and the ways a confirmed job can be delivered |
| `hotend printer status` / `access-code` / `forget-certificate` | Reads a real printer's status over your network (read-only); stores its LAN access code (never shown). The address and serial are set with `hotend settings set` |
| `hotend printer discover [--seconds <1-30>]` | Lists the printers that announce themselves on your network: it opens UDP 2021 for at most 30 seconds and only receives. The entries are claims: compare the address and serial with the printer's own network screen before you use one. Nothing is stored |
| `hotend print propose` / `status [<job>]` / `review <job>` / `cancel <job>` | Proposes the sliced file as a print job; shows jobs; checks a job's G-code and shows what would be printed, read from the file |
| `hotend print confirm <job> [--to simulated\|bambu-connect\|folder] [--out <dir>]` | Shows the review, asks you at the terminal and delivers the job after `yes`. Refuses without a terminal; no option or environment variable confirms a print |
| `hotend print project [--out <dir>]` | Makes the editable Bambu Studio project of a plate with Hotend's print settings; with `--out`, saves a copy after a typed `yes`. Opens nothing |
| `hotend settings show` / `set [...]` / `slicers` | Printer, material, build plate, nozzle, provider, model, turns per message, hand-off folder; the slicers and which is in use (`--slicer prusa-slicer` selects PrusaSlicer and its printer) |
| `hotend audit [--all] [--limit n]` | The audit log: every tool call, sandboxed job, version, preparation and print step |
| `hotend brief [<project>]` | Prints the printer and material brief exactly as a message sends it to the AI provider: built from your settings and Hotend's own data, sent again only after it changed |
| `hotend timeline [<project>] [--json]` | How long each step took (runs, tool calls, builds and their phases, preparation, plan, slice, proof, G-code check): totals per kind, then the slowest steps. Kept on this computer only |
| `hotend chat <project> "<text>" --provider <kind> --model <id> [--secrets keyring\|env\|file]` | Sends a message to the real agent with your key and streams its text and tool calls. Ctrl-C stops it |
| `hotend chat <project> "<text>" --review-rounds 0` | Run the desktop reviewer for this invocation. Use 1–5 to allow corrections. The selected provider can receive design context and charge for each call. Saved reviewer settings still apply. |
| `hotend chats list [--all]` / `new [--from <n>] [--name <text>]` / `use <chat>` / `rename <chat> <name>` / `archive <chat> [--bring-back]` | A project's chats: each starts from a version and has its own conversation and line of versions. `new` starts one and makes it the active chat; `use` chooses the active chat; an archived chat is hidden and read only |
| `hotend research status` / `on` / `off` / `source` / ... | Web research: turns it on after a typed `yes`, chooses where it comes from (the AI provider, Keenable, Tavily or off), shows what was found and confirms or rejects its numbers |
| `hotend key set <provider>` / `hotend key status` | Stores a key (of an AI provider, Keenable or Tavily) in the system keychain (typed at a hidden prompt or piped in, never an argument); shows which keys are set, never the keys |

A project is named by id, by the start of an id, or by name; most commands default to the
most recently changed project; most take `--json`. A chat is named the same way. Commands that
act in a chat (`project show`, `build`, `checks`, `param set`, `measure`, `revert`, `snapshot
restore`, `views`, `chat`) act in the project's active chat unless `--chat` names another. Exit codes: 0 done, 1 the outcome is a
failure (a model that does not build, a failed check, a job that was not confirmed), 2 the
command could not run.

## What leaves your computer

- What the agent works with goes to the AI provider you chose, with your key: your
  messages, the model's code, what Hotend's tools answer (checks, measurements, print
  settings, slices, what the code prints) and pictures of the part. In full: your messages
  and the conversation so far; the model's code, its parameters and the part sizes; the
  results of its builds, the error text and traceback when one fails, and up to 2,000
  bytes of what the code prints per result; check results, contract results and open
  questions; measurements; pictures of the part (Hotend adds some after each build that
  passes, the agent asks for others); the print plan and a slice's summary (time,
  filament, plates, warnings); the printer, material, build plate and nozzle size of the
  settings and the slicer profiles Hotend knows; the results of web research and the
  stored research notes; the printer and material brief (the printer model, the reach of
  each nozzle and the tallest piece Hotend slices, the build plate, the material id and
  family, Hotend's rule numbers with their marks, the nozzle size, whether fits are
  calibrated and when, whether a proven print is recorded and when; nothing else, and
  nothing you typed; `hotend brief` prints it exactly); and Hotend's own instructions, tool list, documentation and
  component data, including component files you put beside the sample. What a device file
  (a file you put in the devices folder of Hotend's data folder) says (its name, sizes,
  sources, questions and notes) is read by the assistant and so
  reaches the AI provider you chose, like the rest of a conversation; the file itself stays
  on this computer. Error text can name
  folders on this computer (for example the data folder, a job folder, the Python runtime,
  the slicer, the folder Hotend runs from), and a path can contain your account name; when
  slicing fails, the end of the slicer's own output is sent too. The code is the model's
  own, so what it prints or raises can include anything the sandbox lets it read or ask the
  system (the paths are in the security model below, item 2). Among it: the job folder's
  path, the computer's name, the system, processor and memory description, the time zone,
  your numeric user id, the names and contents of files under the system paths and in the
  Python runtime, the list of mounted drives and network shares with their addresses (from
  its own `/proc` entry), where the kernel does not let the sandbox use namespaces also this
  computer's network addresses and routes, and, for a path whose name it guesses, whether it
  exists, its size, dates and permissions and where a link points. Sliced files, exported
  files and other projects are not sent. With Ollama all of this goes to its server on this
  machine (127.0.0.1) instead.
- Pictures first go to your chosen AI provider when you send the message, after you
  agree once in a dialog naming that provider. Hotend sends a JPEG of the pixels and
  a cleaned filename. Later messages in the same chat can include up to twelve earlier
  pictures. Each design review, including automatic reviews, can share up to two pictures
  from that chat with a reviewer at the same provider. Reviewers at other providers
  receive no chat pictures. You can withdraw permission in Settings.
  A model Hotend does not know to take pictures gets
  none: the message is refused and nothing is sent. Hotend knows Claude models, OpenAI's
  GPT-4o, GPT-4.1, GPT-5 and later and its o-series reasoning models (not o1-mini,
  o1-preview or o3-mini), Gemini models, those makers' models through OpenRouter, and asks
  Ollama on this computer about a local model. If a model that takes pictures is refused,
  open an issue at https://github.com/andreyka/hotend/issues with the provider, the exact
  model name and the provider's page that says it takes pictures.
- Requests to the AI provider and to a search service go through the proxy named in
  `HTTPS_PROXY` or `ALL_PROXY` if you set one (an HTTP proxy; SOCKS proxies are not
  supported, and a request sent to one fails). `HTTP_PROXY` alone changes nothing, because
  all these requests are HTTPS. Requests to Ollama never use a proxy.
- Web research is off until you agree to it. When it is on, search queries and the addresses
  of the pages to read go to the AI provider, which runs them, or to the search service you
  chose (Keenable or Tavily). Queries can contain words from your messages. Keenable can be
  used without a key; such requests are identified by your internet address and are logged
  by the service (`docs/WEB_RESEARCH.md`, section 16).
- Setup for Windows downloads Ubuntu 24.04 through WSL, Ubuntu's packages from Ubuntu's
  archive and, if you choose it, Bambu Studio from Bambu Lab's release page
  (`docs/INSTALL.md`).
- The reviewer, while it is on, sends to its AI provider, with your key for that provider:
  pictures and two sections of the version, your own messages sent before the version was built
  (not the assistant's replies), the kind of thing, its card, the use contract's rows with their
  states (a state can come from your own report of a print, such as "your print of that day
  agrees"), the check results, dimensions and bore positions read from the exported models,
  parameters and a short list of unresolved measurements. Later rounds also include earlier
  doubts and the designer's answers. Hotend excludes the project name, notes, scripts,
  files, research notes and raw tool results. A review runs when your message produces a
  new version or you click Review the design. Its provider is the designer's unless you choose another one in Settings. Settings say
  what one review costs, or that Hotend does not know the price. Off in Settings, nothing is
  sent to a reviewer.
- The printer status listener talks to one printer on your own network, at the private
  address you set.
- `hotend printer discover` opens UDP 2021 on all IPv4 interfaces (0.0.0.0) for at most 30 seconds when you run it and only receives: it never sends anything, and nothing listens otherwise.
- Everything else stays on disk: your projects, exported files and sliced files.

## Security model

1. The model can be wrong or manipulated, so safety comes from what the agent cannot do.
2. AI-written code runs only inside the sandbox, with no network and with time and memory
   caps. It can write only in its job folder (its home and temporary folder are inside it). It
   can read that folder, read and run the Python runtime (the environment, its interpreter
   and, in a checkout, the folder `python/`) and a fixed list of system paths: `/usr`, `/lib`,
   `/lib32`, `/lib64`, `/bin`, `/sbin`, a few files and folders under `/etc`, the processor
   list under `/sys`, five files of `/proc` and its own `/proc` entry, and four device files
   (`/dev/null`, `/dev/zero`, `/dev/urandom`, `/dev/random`). It cannot open or list anything
   else, your own files included. For a path whose name it knows it can still see that the
   path exists, its size, dates and permissions, and where a link points
   (`docs/notes/sandbox.md`).
3. If the sandbox cannot be applied, nothing runs. Debug builds have two switches for
   development (run unconfined, with a warning; use another launcher program), and on macOS
   an opt-in variable enables the untested backend. Release builds have neither debug
   switch.
4. The agent and the slicer run in the same kind of sandbox, with the same system paths. The
   agent has a scratch folder of its own, which is removed after the run, and the Python
   runtime; it has no network socket. The slicer has the job folder of its slice and the
   folder it is installed in, to read and run.
5. API keys live in the OS keychain or, if you choose, in the environment or in a file of
   your own (weaker than a keychain: any program running as you can read it). Only the Rust
   core reads keys. The window can set a key and never read one; Python never sees a key;
   no command prints one. A program Hotend starts for a link, a file or your browser does not
   inherit the variables that may hold a key; Hotend's own environment keeps them, and the
   web view's helper processes inherit it.
6. The agent reaches a model only through the core, which allows the chosen provider's host
   and paths, adds the key itself, and caps the requests and bytes of a run and the output
   tokens of each request.
7. Web research is capped by the core per message and per project. A page is untrusted
   text: it cannot add a tool, raise a cap or confirm a print.
8. Tool calls are schema-checked, policy-checked and written to the audit log with a hash
   of their arguments.
9. What a child process writes is read as hostile input: size caps, no symlinks, no path
   outside the job folder, strict parsing of the fields the core acts on.
10. The agent has no tool that starts a print and cannot set G-code. A job is delivered only
    on a confirmation the tool gateway cannot produce: a native dialog in the application,
    or `yes` typed at a terminal in the command line.
11. Every X2D file passes a G-code check before it can be reviewed or delivered, and the
    summary you confirm is computed from that file. An editable Bambu Studio project leaves
    this check: Bambu Studio slices it again, and Hotend does not check what it then makes.

[ARCHITECTURE.md](ARCHITECTURE.md) shows where each rule is enforced and where its edges are.

Found a security problem? Please report it privately to the maintainer through GitHub
instead of opening a public issue ([SECURITY.md](SECURITY.md)).

## Where things are

| Path | What |
| --- | --- |
| [`ARCHITECTURE.md`](ARCHITECTURE.md) | The components, the trust boundaries and the path from a sentence to a print |
| `docs/DESIGN.md` | What the product is and why |
| `docs/IMPLEMENTATION_BRIEF.md` | Repository layout and rules |
| `docs/PROTOCOL.md` | The contract between the components |
| `docs/WEB_RESEARCH.md` | Web research: what it does, what it sends and to whom, and what limits it |
| `docs/PRINT_SETTINGS.md` | The print settings model and its rules |
| [Offline product checks](benchmarks/product/README.md) | Run the local geometry and scripted conversation checks and review the manual rubric |
| `docs/DEPENDENCIES.md` | Every dependency, its licence and why it is here |
| `docs/INSTALL.md` | Setup for Windows: what it does and downloads, updating, uninstalling, the licences folder and the sources of the copyleft libraries |
| `docs/notes/` | The sandbox in detail with its known limits; an open defect |
| `docs/ux/` | The interface's design specification and pictures of every screen |
| `crates/hotend-core` | Store, sandboxed jobs, tool gateway, agent supervisor, egress, secrets, print jobs |
| `crates/hotend-decode` | The camera's decode helper: one key picture to one picture file, or a stream to the pictures of the watch view, in the sandbox |
| `crates/hotend-sandbox` | Sandbox launcher and library |
| `crates/hotend-slicer` | Slicer detection, sandboxed runs, result parsing |
| `crates/hotend-printer` | G-code check, confirmation summary, deliveries, simulated printer, status listener, receive-only discovery listener |
| `crates/hotend-settings` | Print settings model and rule engine |
| `crates/hotend-cli` | The `hotend` command |
| `apps/desktop` | The desktop application: Tauri shell and React interface |
| `python/hotend_engine`, `hotend_fit`, `hotend_agent` | CAD worker, Proven Fit, agent loop |
| `scripts/` | Setup, the full test run, and the tests of both and of what the documents promise |
| `scripts/installer/` | Setup for Windows (`hotend-setup.iss`), the payload builder, the licences collector, first start inside the distribution and the slicer download |

## Licence

Hotend is licensed under the [Apache License 2.0](LICENSE). See [NOTICE](NOTICE).
`docs/DEPENDENCIES.md` lists every dependency with its licence.

Slicers are separate programs under their own licences. Hotend runs them through their
command lines and file formats and ships none of their code; none of their code is copied or
linked.

Bambu Lab, Bambu Studio, Bambu Connect, Prusa, PrusaSlicer, Apple, Keenable, Tavily, Anthropic,
OpenAI, Google and other product names are trademarks of their owners. Hotend is an
independent project and is not affiliated with or endorsed by any of them.
