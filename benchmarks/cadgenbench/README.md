# Hotend on CADGenBench

[CADGenBench](https://huggingface.co/datasets/HuggingAI4Engineering/cadgenbench-data) provides 49 drawing-to-solid requests and 32 changes to existing STEP models. Each case gets one fresh Hotend project. We keep the active STEP after automatic review. Missing and invalid outputs count toward the 81 cases.

A scripted check tests transport, review, export and the upstream STEP validity gate. It uses a fixed calibration block on every task. **Only the [CADGenBench Space](https://huggingface.co/spaces/HuggingAI4Engineering/CADGenBench) has the private references needed to grade shape, interfaces and topology.** None of these commands upload an answer or a score.

## Prepare the inputs and validator

Use Linux or Ubuntu WSL. From the Hotend checkout, choose a private directory outside the repository. Keep the validator in its own environment. The versions below keep the validator's geometry kernel separate from Hotend's release runtime.

```bash
umask 077
export RUNS="$HOME/hotend-evaluations"
mkdir -p "$RUNS"
export DATA="$RUNS/cadgen-data"
uvx --from huggingface_hub hf download HuggingAI4Engineering/cadgenbench-data \
  --repo-type dataset --revision f76f965585817c621d6ea0d150d745adf670e66e \
  --local-dir "$DATA"
git clone https://github.com/huggingface/cadgenbench.git "$RUNS/cadgen-official"
git -C "$RUNS/cadgen-official" checkout --detach 33304cf771fc5639144b1df9611e347251052cf8
uv venv --python 3.13 "$RUNS/cadgen-venv"
export P="$RUNS/cadgen-venv/bin/python"
uv pip install --python "$P" --no-deps -e "$RUNS/cadgen-official"
uv pip install --python "$P" build123d==0.12.0 cadquery-ocp-novtk==7.9.3.1.1 \
  trimesh==5.2.5 pyyaml==6.0.3 Pillow==13.0.0 manifold3d==4.0.0
"$P" benchmarks/cadgenbench/run.py --data "$DATA" --out "$RUNS/inputs-01"
```

The default command checks the pinned file hashes and prepares all inputs locally. It needs no Docker daemon or model key. Use a new output directory each time. The input snapshot is credited to Hugging AI4Engineering and CADGenBench under [ODC-BY](https://huggingface.co/datasets/HuggingAI4Engineering/cadgenbench-data).

- Generation keeps the complete brief and public drawings in order.
- Editing uses the edit request, four published views and measurements of the supplied STEP in its original coordinates. Hotend reconstructs the solid from that information. It cannot directly modify the source solid through this adapter. The smallest faces may be omitted to keep the entire user request within Hotend's 32 KiB text limit. The prompt records any omissions. The current snapshot needs shorter face lists on 13 of the 32 edits.
- Each task receives only its own prepared images and prompt. The agent sees no evaluator feedback, reference answers or sample ID. Neither branch selects among generated candidates.

## Verify the workflow offline

Follow [Prepare the runner](../benchcad/README.md#prepare-the-runner) to get the pinned sandbox checkout in `$B` and a Hotend bundle in `$RUNS/hotend.tar.gz`. The runner reuses BenchCAD's meter and sandbox image. CADGenBench grading follows its own rules.

```bash
"$P" benchmarks/cadgenbench/run.py --data "$DATA" --out "$RUNS/smoke-01" \
  --benchcad "$B" --bundle "$RUNS/hotend.tar.gz" --effort high \
  --smoke --n-concurrent 2
```

The smoke check prepares all inputs and exercises one case of each kind. The remaining 79 appear as missing in the validity report. For the full scripted exercise, replace `--smoke` with `--simulate` and change the output directory. Docker may need the network during image builds. Each simulated trial runs with networking disabled and a dummy credential. Its model name is a protocol placeholder.

Read `inputs.json` for dataset counts, `run/run.json` for the bundle hash and mode, and `preflight.json` for local validity and coverage. The coverage counts include delivered images, reviews, metered requests and shortened face lists. A successful trial has a completion record, metered usage and a private trace. A valid STEP proves file integrity and geometry checks only. It says nothing about whether the dimensions or edit match the request.

## Live runs and local archives

Only `--execute-paid` enables inference. This sends the prepared briefs and images to OpenAI and can incur substantial charges. Agree on the model, effort and budget first. The meter counts calls across design, corrections and review. Its 500,000 output tokens per case are a technical allowance. There is no hard dollar limit. Concurrency defaults to one. On infrastructure failure the runner stops scheduling new cases and waits for work in progress.

For an authorized run, set `OPENAI_API_KEY` locally. Replace `--smoke` with `--execute-paid --model MODEL_ID` (bare OpenAI model ID), use a fresh path such as `$RUNS/live-01` and keep the model settings fixed across all 81 cases. Keep the raw results private.

```bash
"$P" benchmarks/cadgenbench/pack.py --data "$DATA" \
  --run "$RUNS/live-01/run" --report "$RUNS/validity-01.json"
```

The report command returns a nonzero exit code for invalid or missing models. For a local draft, provide another new report path and add `--meta /path/to/meta.json --out "$RUNS/submission.zip"`. Metadata must contain `submitter_name`, `submission_name`, `agent_url`, `notes` and an explicit boolean `agree_to_publish`. Set it to false for a draft. Review the site's current terms before any publication.

Packaging checks live usage and completion records for every case and rechecks file hashes. Only metadata, case directories and generated STEP files enter an archive. Simulated work cannot be packaged. An empty case directory preserves a failed attempt.

## Tests

```bash
CADGENBENCH_DATA="$DATA" CADGENBENCH_TEST_INPUTS="$DATA" \
  "$P" -m unittest discover -s benchmarks/cadgenbench
```
