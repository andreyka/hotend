# Hotend on CAD-bench

This is a self-run, single-sample evaluation of the released Hotend 0.1.2 harness and Claude Fable 5.2. See the [published results](https://hotend.dev/benchmarks/) and [per-task data](../../site/public/benchmarks/latest.json). The [internal workflow test](../../python/hotend_agent/EVALS.md) also tests clarifying questions and simulated print proposals. CAD-bench instead evaluates each submitted CAD program. Neither test establishes physical fit or safety.

## Protocol

1. Pin [CAD-bench](https://github.com/CAD-bench/cad-bench/tree/f1084c3d345f859ba48a4bd9d5c95bccca7dcb46) and prepare its 17 public instructions in manifest order. The [four development cases](../geometry/README.md) are flagged in the results. They are included in the main score. We also calculate the same tier weighting on the other 13 as a diagnostic. Neither set is a private holdout.
2. Generate in a separate, sandbox-enabled Hotend installation. The generator receives the prompt queue and a [fixed export instruction](generate.py). It has no access to solutions, grades or local CAD fixtures through its tools. Each task gets a new data directory, one message and up to 24 design requests. Automatic review is off by default. The published 0.1.2 run used automatic review with up to three corrections. No grading feedback, manual CAD edits, retries, slicing or printing.
3. Seal the active version even when it fails a Hotend check. The [adapter](portable.py) parses the source without executing it, binds the saved parameter values, emulates attribute reads, calls the original build with no Hotend context and groups its solids at their authored coordinates. It never moves parts, repairs geometry or substitutes a different version. Unsupported models can fail conversion or fail at runtime. A missing model or failed conversion yields an empty submission. The STEP downloads show Hotend's design before conversion.
4. In an independent environment, [Harbor](https://github.com/harbor-framework/harbor) matches a sealed submission to each instruction by SHA-256. It transfers the single declared file into the separate network-disabled verifier. Grading uses Python 3.11 and Build123D 0.10.0. Hotend generates with Python 3.13 and Build123D 0.13.0. We pin the otherwise unconstrained transitive dependency ocp_gordon to 0.1.18 for compatibility with OCP 7.8. The task contracts, reference code, grading code and metric are unchanged.
5. Verify the artifact digests, match results by task name and run the upstream [metric](https://github.com/CAD-bench/cad-bench/blob/f1084c3d345f859ba48a4bd9d5c95bccca7dcb46/dataset/metric.py) in dataset order. It takes the mean of the overall scores within each tier and combines the four means with weights 1, 2, 3 and 4. Missing rewards count as zero. The report rejects mixed agents, repeated attempts and incomplete job sets. Record infrastructure failures separately.

## Prepare on the verifier machine

Use Linux with Docker Compose and Python 3.12. Run from the Hotend checkout. Use a fresh private output directory. Keep the upstream checkout, job logs and verification images outside the generator.

~~~sh
set -eu
umask 077
tools="$PWD/benchmarks/cad_bench"
work="$HOME/hotend-cad-evaluation"
mkdir -p "$work/tmp"
export TMPDIR="$work/tmp"
python3 -B -m unittest discover -s "$tools"
git clone https://github.com/CAD-bench/cad-bench.git "$work/upstream"
git -C "$work/upstream" checkout --detach f1084c3d345f859ba48a4bd9d5c95bccca7dcb46
python3 "$tools/prepare.py" "$work/upstream" > "$work/tasks.json"
uv venv --python 3.12 "$work/harbor-env"
uv pip install --python "$work/harbor-env/bin/python" harbor==0.19.0
bash "$tools/build-images.sh" "$work/upstream"
harbor="$work/harbor-env/bin/harbor"
"$harbor" run --path "$work/upstream/dataset/cube_20mm_z_minus" \
  --agent oracle --jobs-dir "$work/jobs" --job-name control
cat "$work"/jobs/control/*/verifier/reward.json
~~~

The cube control must earn 1.0 on all channels. For a complete reference run use the dataset directory with a distinct job name and the oracle agent. Control results never enter the model score. Building the images uses the two local image tags specified by upstream.

## Generate in a separate Hotend installation

Copy only the prompt queue and the generator files (generate.py, prepare.py, portable.py, meter.py and cutoff.py). Use the Python and CLI binaries from the same 0.1.2 payload. Set HOTEND_PYTHON and HOTEND_EVAL_HOTEND to their absolute paths. Use a fresh directory. Select the CLI credential backend already configured on the machine. Never copy credentials into the benchmark files.

~~~sh
export OPENBLAS_NUM_THREADS=1
"$HOTEND_PYTHON" -EBs generate.py tasks.json runs --binary "$HOTEND_EVAL_HOTEND"
~~~

The above is a dry run. Omit `--review-rounds` to run without a reviewer. To opt in, add `--review-rounds 0` for a report only or `--review-rounds 1` through `--review-rounds 5` for corrections. Use the same choice on every invocation for a run directory. In the manifest, `rounds: null` means off. To continue a historical run with `rounds: 3`, pass `--review-rounds 3` with the original binary.

The following commands spend money. The first generates one task, then the second continues the same queue. Completed cases are skipped. A task with missing usage or partial output requires inspection. The estimate includes model, reviewer and corrective work, using USD per million tokens of 8 for input, 40 for output, 0.20 for cached reads, 10 for short cache writes and 16 for hour-long writes. The scheduler reserves an estimated $10 for each concurrent task. This is a between-task check. In-flight calls may exceed the estimate. Create a file named STOP under runs to prevent new starts.

~~~sh
"$HOTEND_PYTHON" -EBs generate.py tasks.json runs --binary "$HOTEND_EVAL_HOTEND" \
  --secrets file --paid --ceiling 110 --limit 1
"$HOTEND_PYTHON" -EBs generate.py tasks.json runs --binary "$HOTEND_EVAL_HOTEND" \
  --secrets file --paid --ceiling 110 --workers 4
~~~

If a first response reaches the token limit and the CLI records no usage, generation
pauses. Once the workers exit, inspect the local failure. Run
`"$HOTEND_PYTHON" -EBs cutoff.py tasks.json runs TASK_NAME` to record an empty
submission. This accepts only one failed request, no saved version, a logged cutoff
and no review. It cannot replace an existing submission. A resumed run reserves the
per-task allowance for an unmetered case. Its cost remains unknown and excluded from
reported totals.

If the CLI instead times out before review with an active passing build, no chat
history and partial usage, use the same command with the additional flag
`--timeout`. This packages the active version through the unchanged exporter.
Reported partial counters are preserved separately. They cover only part of the
conversation and omit the breakdown of cache writes. The total excludes this
case. Neither recovery command contacts a provider.

## Score without additional provider usage

Move only each case's final.py and metrics.json to the verifier under the corresponding task name in the answers directory. Keep databases, conversations and stderr private. Treat generated files as untrusted code. Only the isolated upstream verifier executes them.

~~~sh
export HOTEND_SUBMISSIONS="$work/answers"
export PYTHONPATH="$tools"
"$harbor" run --path "$work/upstream/dataset" --agent submit:Hotend \
  --model anthropic/claude-fable-5-2 --n-concurrent 3 \
  --jobs-dir "$work/jobs" --job-name full-17
python3 "$tools/score.py" "$work/upstream" "$work/jobs/full-17" "$work/answers" \
  > "$work/cad-bench.json"
~~~

The submission stage replays fixed artifacts. Harbor's submission timing excludes generation. Per-case seconds in the report measure the original Hotend conversation including review when enabled. The scalar benchmark score is continuous, so a count of successful builds alone is insufficient.
