# Hotend on BenchCAD 2.1

This integration runs Hotend as a Harbor agent on the [customized harness track](https://github.com/BenchCAD-org/benchcad-2-main/blob/v2.1/own_agent/README.md). It is independent of the [17-task CAD-bench integration](../cad_bench/README.md). The developer examples cannot establish a leaderboard result.

## Prepare the runner

Use Linux or Ubuntu WSL with a working Docker daemon and Compose, uv, Python 3.11+, and the Hotend Rust toolchain. Keep jobs in a private, non-hidden directory outside both repositories. Docker installed through Snap needs host files it can see. The launchers put Harbor's temporary Compose files inside the job directory.

```bash
umask 077
export B="$HOME/benchcad-2-main"
export RUNS="$HOME/hotend-evaluations"
mkdir -p "$RUNS"
git clone --branch v2.1 https://github.com/BenchCAD-org/benchcad-2-main "$B"
(cd "$B" && uv sync --frozen --no-install-project --no-dev)
uv tool install harbor==0.20.0
docker info
```

Run the following from the Hotend repository. Supply the staged payload from the [installer build](../../scripts/installer/build-payload.sh) matching the evaluated version. The bundle includes the release's Python 3.13 runtime, the sandbox helper, a separate Rust example built with the `benchcad` feature, and the input and output adapters. The official verifier uses its own locked software.

```bash
benchmarks/benchcad/bundle.sh "$PAYLOAD_STAGE" "$RUNS/hotend.tar.gz"
python3 benchmarks/benchcad/run_examples.py --benchcad "$B" \
  --bundle "$RUNS/hotend.tar.gz" --out "$RUNS/offline-01" --n-concurrent 2
```

Docker may download dependencies while building images. The example runner discards provider credentials and uses a fixed dummy key and local streaming fixture behind BenchCAD's real meter. It asks for the same calibration block, placement and circuit fragment on every trial. The fixture deliberately tests the reviewer even for a circuit answer. Its rewards have no modeling interpretation. The run fails on missing trials, incomplete submissions, agent or scorer errors, omitted review, unmetered calls, inconsistent usage or reportable results. Read `checks.json` after it exits. The official Core collector leaves both legacy circuit fixtures pending even when the legacy scorer accepts their graph. This check records them separately as `pending_legacy` only when the original graph passed the legacy scorer and the position-only rule was the sole blocker. It never rewrites the official verdict.

## What is under test

- The pinned upstream checkout builds the official task environment and the isolated verifier. Hotend receives Harbor's instruction and staged inputs. It has no access to the solutions, reference geometry, scorer or any other case.
- Hotend processes each project under an unprivileged account. The agent sees the supplied seed images in order, grouped into up to four sheets when necessary. It receives the text files and bounding boxes and volumes of supplied STEP files. This can lose image detail. It cannot interactively open arbitrary files. If the resulting prompt exceeds Hotend's 32 KiB text limit the adapter fails explicitly.
- A new project uses the usual model and automatic review workflow. The runner routes all requests, including corrections and reviews, through the same fixed HTTP meter. The runner supports OpenAI Responses and Gemini. OpenAI's optional effort applies to both roles. Omit `--effort` for Gemini to keep Hotend's native thinking settings. There is no direct provider fallback. Desktop and normal CLI requests use their original routes.
- The adapter packages the active STEP after review. For instance tables and circuit graphs it accepts only the original maker turn's completed final reply when the revision still matches, including replies that used no saved model. A review that changes the active version invalidates the original placements. The private transcript retains printer notices and earlier attempts. The JSON parser never strips text from the model's answer or searches for an earlier candidate. Generated `answer.py` uses the official tools. A missing answer stays missing.
- Only saved designs can trigger Hotend's geometry reviewer. A live graph-only or supplied-parts-only answer can therefore finish without geometric review. The bundled circuit examples also use a different matching convention from Core. The fixture provides no evidence of Core circuit accuracy.
- Harbor records a private ATIF trace and the bundle digest. Automatic renders count as tools. Correction calls retain argument hashes. The official meter is authoritative for model usage. Dollar cost may be absent when provider pricing is unavailable.

## Evaluate the gated Public set privately

BenchCAD Public contains 100 cases across six tasks. Its scores are for private evaluation only. Keep the download, generated tasks, logs and results private. Public results are ineligible for the leaderboard.

Accept the evaluation terms on [Hugging Face](https://huggingface.co/datasets/BenchCAD/benchcad-2.0-public) and authenticate the Hugging Face CLI with that account. Download the complete snapshot pinned by BenchCAD v2.1, even for a subset.

```bash
export PUBLIC_DATA="$RUNS/public-data"
uvx --from huggingface_hub hf download BenchCAD/benchcad-2.0-public \
  --repo-type dataset --revision 1ef73a9bb7410977c40bebf182c6016127982b3c \
  --local-dir "$PUBLIC_DATA"
python3 benchmarks/benchcad/run_public.py --benchcad "$B" \
  --bundle "$RUNS/hotend.tar.gz" --data "$PUBLIC_DATA" \
  --out "$RUNS/public-preview" --dry-run
```

The default preview checks local files without contacting a provider. A missing snapshot produces an access notice. With the snapshot present, the launcher verifies the dataset metadata, pinned manifest and SHA-256 hashes. Continue after it confirms the selected trial count.

To check every instruction and attachment before starting Harbor, build the tasks with the official Python environment and run Hotend's input adapter on the staged agent files. This reports aggregate counts and checks image and message limits. It requires no model, Docker job or access to answers by the agent.

```bash
"$B/.venv/bin/python" benchmarks/benchcad/public_tasks.py --benchcad "$B" \
  --data "$PUBLIC_DATA" --out "$RUNS/public-inputs/tasks"
python/.venv/bin/python benchmarks/benchcad/check_inputs.py \
  --tasks "$RUNS/public-inputs/tasks"
```

Use a fresh output directory for each run. This simulation sends scripted responses through the official meter with a dummy key. It tests the workflow without paid inference.

```bash
python3 benchmarks/benchcad/run_public.py --benchcad "$B" \
  --bundle "$RUNS/hotend.tar.gz" --data "$PUBLIC_DATA" \
  --out "$RUNS/public-sim-01" --effort high --n-concurrent 2 --simulate
```

By default all 100 cases run once. To select a subset, pass `--cases` with comma-separated identifiers in `taskN/caseNNN` format from the verified snapshot. For a paid evaluation, set `OPENAI_API_KEY` securely, choose a new output directory and replace `--simulate` with `--execute-paid --model openai/MODEL_ID`. For Gemini use `GEMINI_API_KEY` and `--execute-paid --model gemini/gemini-4-neon` without an effort flag. To test the same transport offline, use `--simulate --model gemini/gemini-4-neon` without credentials. The 500,000 output-token allowance per case includes reviewer calls. Provider charges depend on actual usage.

Read `checks.json` for aggregate counts and, for paid runs, the private mean. The launcher requires the official collector's `NOT REPORTABLE` label. Diagnostics are in `private.log` and trial records are under `jobs/public/` inside the output directory.

## Preview an official run

```bash
python3 benchmarks/benchcad/run_core.py --benchcad "$B" \
  --bundle "$RUNS/hotend.tar.gz" --model openai/MODEL_ID --effort high \
  --jobs-dir "$RUNS/core" --job-name trial-01 --dry-run
```

The default preview only prints upstream commands. It does not verify access or contact the provider. For an actual run, first obtain [Core approval](https://benchcad.com/access), agree on a model, effort and budget, and freeze the code and bundle digest. The launcher requires explicit `--execute-paid` instead of `--dry-run`, an approved Hugging Face session or `HF_TOKEN`, and the selected provider key (`OPENAI_API_KEY` or `GEMINI_API_KEY`). A paid invocation evaluates all 100 cases with one pass, the official 500,000 output-token allowance per case and zero Harbor retries. This token allowance is not a spending limit. The wrapper delegates task creation, execution, collection and cleanup to the pinned upstream launcher.

Keep the download, jobs, trajectories and answers private. The scripts never submit results. Inspect the official `CORE` label, missing trials, errors and settings before sharing only the requested `summary.json` and `results.jsonl` with the organizers. Follow their data retention and reporting rules.

## Tests

```bash
export BENCHCAD_REPO="$B" BENCHCAD_TEST_CHECKOUT="$B"
python/.venv/bin/python -m unittest discover -s benchmarks/benchcad
"$(uv tool dir)/harbor/bin/python" -m unittest discover -s benchmarks/benchcad -p test_trace.py
cargo test --locked -p hotend-core --lib --features benchcad core::benchcad
```
