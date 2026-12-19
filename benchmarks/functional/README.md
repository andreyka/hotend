# Offline functional CAD exercises

This directory contains 30 original two-part design requests, their geometric
acceptance tests, and one working and one deliberately faulty assembly per request.
There are 15 families with two briefs each. All variants of a family stay together.
The development split has 16 requests from eight families. The held-out split has
14 requests from seven different families. Broader functions such as sliding
and rotation recur across splits.

## Reproduce the control check

Run from the repository root with the existing Python environment. These commands
require no model, service credentials, network connection, or additional packages.
The reference run used build123d 0.13.0.

```sh
python/.venv/bin/python benchmarks/functional/evaluate.py --controls
```

The expected control result is 30 accepted positive assemblies, 30 rejected
negative assemblies, and six accepted initial states for edit requests. This
validates the fixtures and tests only. It says nothing about a generator or checker
until that system has been run separately.

The runner checks each public request's canonical JSON digest and all four Python
source digests against [freeze.json](freeze.json) before evaluating any adapter.
The frozen manifest SHA-256 is
`281a329f88f09dd5b42e41512aa3410a1c37b16d3c3ccb0a3aa705caca09e076`.
Pin that digest externally when comparing runs. Local files and embedded checks
cannot prevent an evaluator from changing the tests. A change to the suite
requires a new version and an explicit new baseline.

Use only development results to iterate. Freeze the candidate and adapter before
opening the held-out split. Run it once and report the two splits separately.
The split is procedural. Anyone reading these sources can see both sets.
For a blinded comparison have a separate evaluator run the suite and release
only the aggregate results. Keep the candidate revision, adapter digest, manifest
digest, Python and CAD environment, runtime, and any unsupported features with
the results.

## Adapter interface

Adapters are trusted local Python modules. The runner imports one in-process.
It provides no sandbox or network isolation. Use a fully offline implementation
and avoid reading the evaluation modules or deriving answers from identifiers.
The injected module receives ordinary dictionaries and build123d shapes.

```sh
python/.venv/bin/python benchmarks/functional/evaluate.py --check-adapter /absolute/checker.py --split development
python/.venv/bin/python benchmarks/functional/evaluate.py --adapter /absolute/generator.py --split development
```

Use `--split heldout` or `--split all` for the frozen evaluation. Adapters default to
development. The control self-test defaults to both splits. Use `--json PATH` to
save the report at a new path. Development reports include details. Held-out
reports give aggregate counts only. A successful process exit means evaluation
completed. Inspect the JSON to assess the candidate.

A public request has these fields.

| Field | Meaning |
| --- | --- |
| `id` | Opaque identifier for logging |
| `text` | Natural language request and construction conventions |
| `parts` | Two output names in moving and fixed order |
| `parameters` | Initial named dimensions in mm |
| `locks` | Parameter names that must keep their original values |
| `changes` | Requested replacements for the final state |
| `defaults` | Unspecified parameters with inclusive lower and upper bounds |
| `interfaces` | List with one mating relationship |

The interface includes `kind` (free_rotation, drive, seat, slide, retention),
`moving`, `fixed`, `axis` (x or z), ordered `features` for the two parts,
`hardware` (empty or purchased items intentionally excluded from the assembly),
and numeric `requirements`. Distances are in millimetres, radial and side
clearance are per side, angular limits are in degrees, and travel is measured
from center in each direction. The request text, parameters, requirements, and
defaults together define the design. Use a common world frame with a right-handed
XYZ coordinate system.

### Check an existing geometry verifier

Implement `check(brief, parts)`. Return the string `pass`, `fail` or `unverified`.
The parts dictionary contains both named solids in their assembled poses. For
edits, the geometry is the final result and the target dimensions are
`brief["parameters"] | brief["changes"]`. Controls are rebuilt and validated by
the geometric tests, then mixed in a deterministic order. The adapter receives
no truth labels or mutation descriptions. Decide whether the design satisfies
the entire request. Report `unverified` when available evidence is insufficient.

A pass on a faulty control is a false pass. A fail on a valid control is a
false failure. Counts also include abstentions and errors for each class.
Exceptions and invalid returns are errors. The strict decision score is
`correct_decisions / total_decisions`. All 60 decisions count, including errors
and abstentions. Also report both class counts so that a checker which rejects
everything cannot appear to solve the task.

### Check a generator or editor

Implement `build(brief)` returning a dictionary mapping each exact part name to
one valid build123d solid or single-solid part. Initial builds receive the
request before edits. For edit tasks implement `edit(brief, parts, changes)`
returning the complete revised dictionary. The edit call receives the full
request, the original geometry and the replacements. A successful edit requires
both states to satisfy the geometry tests. The final state includes the original
locked dimensions. Without an edit function an initially correct edit case is
reported as `unsupported_edit`. Generator exceptions are errors. All requests
remain in the denominator. Report `fully_solved / total_briefs`.

## What the tests establish

[briefs.py](briefs.py) defines public requests. [controls.py](controls.py)
constructs parametric controls and assigns families to splits. [oracle.py](oracle.py)
uses the public dimensions and interface intent without importing control
constructors or reading case IDs. It evaluates the returned B-reps directly.
The tests use required material, forbidden volume, motion, and stop probes.
They do not require byte-for-byte equality with a reference solid.

- Rotation tests check running fits and probe multiple angular poses.
- Positive drives must fit at assembly and resist relative rotation in both
  directions by the specified angle. Purchased hardware cases check the
  geometric provisions for that hardware.
- Seats require support below the insert and alignment with the mounting face.
- Sliding tests check swept clearance and sample both directions. Captive
  designs also require an extraction stop.
- Retention tests check free play and interference with a shoulder or a
  geometric stand-in for an external stop.
- Revisions must update specified geometry while preserving locked dimensions.
  When defaults are unspecified, the tests allow the stated interval.

Witnesses use a 0.005 mm inset and 0.00001 cubic mm boolean noise threshold.
These are numerical test tolerances. They do not prescribe manufacturing fits.
The intentionally narrow design language uses sharp-edged stock, explicit
part poses, and prescribed relative motion. Optional details, alternate
architectures, fillets, or extra machining can fail a required material check.
Individual probes can miss defects elsewhere. Motion samples do not establish
general continuous collision freedom. Checks on hardware provisions do not
establish thread strength, preload, friction, load capacity, fatigue life,
assembly sequencing, printability, safety, or physical torque transmission.
A final shape does not prove how an edit was performed internally. The controls
are synthetic paired examples and the families are few. These results cannot
establish real-world reliability, novelty, or superiority over other systems.

## Replaying the checker evaluations

The following two SHA-256 manifests record **historical development snapshots**.
Both predate v0.1.5. Their checksum checks require the original files and
will report changes on a later checkout. To evaluate a release, use a clean
checkout of its tag and run the two adapter commands below. The evaluator
verifies the same frozen controls. Record the release commit together with
the new adapter digests and results. Treat a replay as regression testing.

The [v0.1.5 replay](replay-0.1.5.json) records the tested source commit,
adapter hashes and both splits. On the same 60 controls, the original
checker made 19 correct decisions and left 41 unresolved. With joint
profiles it made 23 correct decisions and left 37 unresolved. Neither
checker produced a false pass, a false failure or an execution error.
The additional four decisions identified defective assemblies.

## First checker evaluation, December 18, 2026

[Aggregate results](checker-baseline.json) and the [evaluated files](checker-baseline.sha256)
record the initial local checker. The runner supplied paired assemblies, with
one valid and one faulty design per brief. A decision concerns the *entire*
request. Unverified cases and errors count against the strict score.

| Split | Valid accepted | Faulty rejected | Incorrect calls | Unverified | Correct across all decisions |
| --- | ---: | ---: | ---: | ---: | ---: |
| Development, 8 families | 6/16 | 10/16 | 0 | 16 | 16/32 (50.0%) |
| Held out, 7 other families | 0/14 | 3/14 | 0 | 25 | 3/28 (10.7%) |

This is a low-coverage first result. The checker detected three held-out
defects. It could not certify any of the valid held-out designs. There were
no exceptions. No faulty assembly received a pass, but 11 held-out defects
remained unresolved. This set is too small to establish reliability.

The offline adapter maps public request fields and a limited set of wording
conventions to geometry probes. Only simple round journals and flush seats
have enough adapter coverage for a full pass. A witnessed violation can
reject other assemblies. Purchased hardware, unspecified defaults and
incomplete dimensional evidence can all lead to an abstention. The frozen
adapter checks slide travel but does not exercise the optional side-play
probe. The result measures the adapter and geometry checks together.

The candidate and adapter were hashed before the held-out run. The evaluator
verified the frozen control manifest, then evaluated both splits in 41 seconds
on a shared machine. The development split had already been used to prepare
the adapter. Only aggregate held-out results were inspected. To verify the
files and reproduce the run from the same Linux checkout, use

```sh
sha256sum --check --quiet benchmarks/functional/checker-baseline.sha256
python/.venv/bin/python benchmarks/functional/evaluate.py \
  --check-adapter "$PWD/benchmarks/functional/hotend_check.py" --split all
```

This experiment used no language model and made no repairs. It cannot
measure generation quality, a change in CAD-bench score, or the likelihood
of a successful print. Use a new family split for future blind evaluation
after adapting the checker. Keep every abstention in the denominator.


## Joint profile follow-up, December 18, 2026

The [candidate manifest](profile-candidate.sha256) pins the two adapters and
their engine sources. The [aggregate report](profile-results.json) records
the two runs and separate audits. All 60 controls have been evaluated before.
Keep these comparisons separate from new blind tests.

| Adapter | Split | Valid accepted | Faults found | Incorrect calls | Unverified | Correct / total |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| Original | Development | 6/16 | 10/16 | 0 | 16 | 16/32 |
| With profiles | Development | 6/16 | 13/16 | 0 | 13 | 19/32 |
| Original | Previously held out | 0/14 | 3/14 | 0 | 25 | 3/28 |
| With profiles | Previously held out | 0/14 | 4/14 | 0 | 24 | 4/28 |

The original adapter gives the previous result on the updated engine.
`profile_check.py` also queries the product's read-only `joint_profile`
measurement. It compares observed geometry with public quantitative
constraints and allowed ranges. It never infers a pass from partial evidence.
All four additional decisions were correctly rejected defects. The 37
unresolved controls include 24 valid and 13 faulty assemblies. Neither run
measures model generation quality. The evaluation fixtures, scorer and
original adapter are unchanged.

```sh
sha256sum --check --quiet benchmarks/functional/profile-candidate.sha256
for adapter in hotend_check profile_check
do
  PYTHONPATH="$PWD/python" python/.venv/bin/python -B benchmarks/functional/evaluate.py \
    --check-adapter "$PWD/benchmarks/functional/$adapter.py" --split all
done
```

Two independent checks used separate, previously frozen inputs. The first
measured 45 supported profiles and correctly declined 27 unsupported shapes.
These 72 controls cover 24 configurations across three orientations. The
second used eight different pairs, each with a valid assembly and a version
with one error. All 16 verdicts matched expectations on both the generated
solids and the reimported STEP. The checks exercise geometry only. They
cannot establish the quality of a new model or the fit of a physical print.
