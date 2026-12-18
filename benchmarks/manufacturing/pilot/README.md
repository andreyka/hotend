---
pretty_name: FDM Placement 12
license: apache-2.0
language:
- en
size_categories:
- n<1K
tags:
- 3d-printing
- additive-manufacturing
- cad
- geometry
- evaluation
- benchmark
configs:
- config_name: default
  data_files:
  - split: test
    path: tasks.jsonl
---

# FDM Placement 12

Can a print planner place an unchanged part on a specified build plate in one piece?
This open pilot includes **12 original STL fixtures**, a machine-readable task list, and an independent Python checker.
A correct refusal earns credit on parts that provably cannot fit.

This is a small, public regression suite developed alongside [Hotend](https://hotend.dev/).
It includes cases that motivated the placement changes, two views of one rail, and worked answers.
Use it to reproduce failures, compare algorithms, or test an integration. It is unsuitable for ranking general-purpose CAD agents.

## Run the check

Download the dataset with the Hugging Face CLI. The verifier itself uses only the Python 3.10+ standard library and runs offline.

```sh
hf download Avkov/FDM-Placement-12 --repo-type dataset --local-dir fdm-placement-12
cd fdm-placement-12
python3 -B -m unittest test_verify
python3 -B verify.py examples/placements.jsonl
```

The examples demonstrate **10 placements and 2 certified refusals**. They are an answer key, not results from a print planner.
Replace the example path with your submission. The output is JSON with a pass count and a reason for each failure.
The program returns zero for a perfect run, one for a valid submission with misses, and two for malformed input.

## Inputs and scoring

Each row of [tasks.jsonl](https://huggingface.co/datasets/Avkov/FDM-Placement-12/blob/main/tasks.jsonl) names a binary STL in [parts](https://huggingface.co/datasets/Avkov/FDM-Placement-12/tree/main/parts), its SHA-256 digest, units and constraints.
All distances are in millimetres. Coordinates follow the supplied mesh, including any initial rotation.
Each task starts on an empty plate. The nominal dimensions are 256 × 256 × 260 mm.
The pilot uses a conservative 143.8 mm height ceiling, a 5 mm XY margin and a front exclusion zone
at X = 55–145 mm and Y = 0–8 mm. These are fixed evaluation constraints inspired by one X2D profile.
They are not universal hardware limits.

Submit UTF-8 JSON Lines with exactly one record per task, no extra fields and at most 65,536 bytes total.
Each record describes either a rotation and translation, or a refusal. For example, these are two valid records from the pilot.

```json
{"task_id":"ordinary_box","status":"placed","rotation":[[1,0,0],[0,1,0],[0,0,1]],"translation_mm":[128,128,6]}
{"task_id":"oversize_cube","status":"blocked"}
```

Each task receives one point or zero. There is no credit for shrinking, mirroring, splitting, omitting or replacing a part.

- The checker computes `p_bed = rotation @ p_mesh + translation_mm` using column vectors.
  The rows of the rotation must be orthonormal with determinant +1 within 1e-8.
- A placement must touch Z = 0, keep the entire mesh inside the usable box and keep projected triangles clear
  of the exclusion zone. Touching its boundary is allowed. Numerical tolerance is 0.0001 mm.
- For a refusal, the checker looks for two mesh vertices farther apart than the usable box diagonal.
  This is a sufficient certificate for both impossible fixtures here. It is incomplete for arbitrary future shapes.
- Report the pass count out of 12, successful placements out of 10 and correct refusals out of 2.
  Identify the exact dataset revision and any prior exposure when sharing results.

## Scope

A placement can pass even if it rests on a point or requires excessive support.
The checker does not run a slicer, reserve space for brims or supports, or test stability, material compatibility,
adhesion, dimensional accuracy after printing or functional performance.
The [companion slicing experiment](https://hotend.dev/benchmarks/#manufacturing) uses the same designs and stricter manufacturing checks.
A geometric pass and a successful slice measure different things. No physical print outcomes are included.

The models use boxes, cylinders, rigid transforms and Boolean cuts. All designs were created for this pilot.
The dataset contains no third-party CAD benchmark tasks, customer designs, printer credentials or executable printer toolpaths.
The original fixtures and checker follow the [Apache 2.0 license](https://huggingface.co/datasets/Avkov/FDM-Placement-12/blob/main/LICENSE) used by Hotend.
