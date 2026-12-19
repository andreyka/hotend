"""Engine worker entry point: `python -I -m hotend_engine.worker <job-dir>`.

One process, one request (docs/PROTOCOL.md section 3). The worker reads
`<job-dir>/request.json`, runs the op, writes its artefacts into the job folder and writes
`<job-dir>/result.json` last, through a temporary name and a rename.

Guarantees:
- This process never imports or executes a model script. For a build it starts the model
  process (`hotend_engine.model_run`), which runs the script and leaves data only: the
  B-rep of the parts and a record of what happened. When that process and everything it
  started is gone, the worker loads the B-rep and computes the part summary, the checks,
  the mesh, the views, the exports and result.json itself. A script can therefore make its
  build fail, but it cannot report a check outcome, a status or a size: those always
  describe the geometry it left behind, which is the geometry that is stored. The one
  exception is the `sweep` op, which stores nothing: there the model process runs the range
  sampler and its report is passed on, in a strict shape, as advice only (`run_sweep`).
- The `prepare`, `gauge` and `calibrate` ops (docs/PROTOCOL.md section 3.5) run no model
  code either: they work on the stored B-rep, on feature cards rebuilt from their kind and
  public arguments (data, validated like a build's declarations), and on numbers.
- Before the model process is given the go, the worker has read everything it needs from
  the job folder (the request, the script's PARAMS, the calibration) and loaded its
  libraries. Afterwards it reads only the model process's data files, strictly.
- On Linux the worker is a child subreaper: when the model process has ended, every process
  it left behind is found and killed before anything is read. If that cannot be done the
  worker exits with code 70 and writes no result. (Other systems have no such call; there a
  process a script detaches is the launcher's to stop.)
- Nothing is written outside the job folder. HOME, the temp directory and the XDG cache and
  config directories are pointed at a scratch folder inside the job folder before any CAD
  library is imported (some of them cache font lists under HOME), the working directory is the
  job folder, and Python writes no bytecode. The scratch folder is removed before the result
  is written.
- Exit code 0 means result.json was written; its `status` says how the op went. Exit code 2
  means a bad request: the reason is on stderr and, when the job folder is writable, in
  result.json with status `internal_error` and error type `bad_request`. When the model
  process dies without its record (the script killed the interpreter, or the geometry
  kernel crashed), the worker removes any result.json and exits with that process's exit
  code (128 + N for signal N; 70 when the code would read as one of the launcher's own).
- Stdout and stderr of this process are logs only.
"""

from __future__ import annotations

import sys

sys.dont_write_bytecode = True

import json
import os
import shutil
import signal
import subprocess
import time
import traceback
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from typing import Any

from . import PROTOCOL_VERSION
from .errors import BadRequest, ModelError

REQUEST_NAME = "request.json"
RESULT_NAME = "result.json"
SCRATCH_NAME = ".engine-scratch"
MAX_REQUEST_BYTES = 1024 * 1024
MAX_RECORD_BYTES = 4 * 1024 * 1024
MAX_TRACEBACK_CHARS = 20_000
EXIT_OK, EXIT_BAD_REQUEST = 0, 2
# The model process died or could not be cleaned up: no result. Exit codes the launcher or
# the protocol give a meaning of their own (0, 2, 123 to 127) are never passed on.
EXIT_MODEL_PROCESS = 70
RESERVED_EXIT_CODES = (0, 2, 123, 124, 125, 126, 127)
PR_SET_CHILD_SUBREAPER = 36
REAP_SECONDS = 10.0
MAX_VIEW_THREADS = 4
# Two builds of a deterministic model agree to this relative tolerance.
DETERMINISM_TOLERANCE = 1e-6


def _log(message: str) -> None:
    print(f"[hotend_engine] {message}", file=sys.stderr, flush=True)


class ModelProcessFailed(Exception):
    """The model process ended without a usable record, or left processes behind that could
    not be removed. The worker writes no result and exits with `code`."""

    def __init__(self, message: str, code: int = EXIT_MODEL_PROCESS) -> None:
        super().__init__(message)
        self.code = code


def _confine_to(job_dir: Path, name: str = SCRATCH_NAME) -> Path:
    """Point every per-user and temporary location at a scratch folder in the job folder."""
    scratch = job_dir / name
    scratch.mkdir(exist_ok=True)
    for variable in ("HOME", "USERPROFILE", "XDG_CACHE_HOME", "XDG_CONFIG_HOME",
                     "XDG_DATA_HOME", "TMPDIR", "TEMP", "TMP", "MPLCONFIGDIR"):
        os.environ[variable] = str(scratch)
    os.chdir(job_dir)
    return scratch


def _write_result(job_dir: Path, result: dict) -> None:
    temporary = job_dir / (RESULT_NAME + ".tmp")
    # Never write through something that is already there (a link, a folder).
    _remove(temporary)
    if (job_dir / RESULT_NAME).is_dir() or (job_dir / RESULT_NAME).is_symlink():
        _remove(job_dir / RESULT_NAME)
    temporary.write_text(
        json.dumps(result, indent=1, allow_nan=False) + "\n", encoding="utf-8"
    )
    os.replace(temporary, job_dir / RESULT_NAME)


def _base_result(op: str | None, status: str = "ok", error: dict | None = None) -> dict:
    return {"protocol": PROTOCOL_VERSION, "op": op, "status": status, "error": error}


def _read_request(job_dir: Path):
    from pydantic import ValidationError

    from .request import decode_request, parse_request

    path = job_dir / REQUEST_NAME
    try:
        if path.stat().st_size > MAX_REQUEST_BYTES:
            raise BadRequest(f"{REQUEST_NAME} is larger than {MAX_REQUEST_BYTES} bytes")
        raw = decode_request(path.read_text(encoding="utf-8"))
    except OSError as exc:
        raise BadRequest(f"cannot read {REQUEST_NAME}: {exc}") from exc
    except (json.JSONDecodeError, UnicodeDecodeError) as exc:
        raise BadRequest(f"{REQUEST_NAME} is not valid JSON: {exc}") from exc
    except ValueError as exc:
        # Valid JSON that no request may be: a key given twice, NaN, endless nesting.
        raise BadRequest(f"{REQUEST_NAME} is refused: {exc}") from exc
    try:
        return parse_request(raw)
    except ValidationError as exc:
        problems = "; ".join(
            f"{'.'.join(str(p) for p in e['loc']) or 'request'}: {e['msg']}" for e in exc.errors()[:8]
        )
        raise BadRequest(f"{REQUEST_NAME} does not match the protocol: {problems}") from exc
    except ValueError as exc:
        raise BadRequest(str(exc)) from exc


# --------------------------------------------------------------------------------------
# build
# --------------------------------------------------------------------------------------


def _same_geometry(first: list, second: list) -> str | None:
    """None when two builds agree, else a sentence saying where they differ."""
    if [p.name for p in first] != [p.name for p in second]:
        return "the two builds returned different part names"
    for a, b in zip(first, second, strict=True):
        va, vb = float(a.shape.volume), float(b.shape.volume)
        if abs(va - vb) > DETERMINISM_TOLERANCE * max(1.0, abs(va)):
            return f"part {a.name!r} had volume {va:.6f} mm3, then {vb:.6f} mm3"
        box_a, box_b = a.shape.bounding_box(), b.shape.bounding_box()
        corners_a = tuple(box_a.min) + tuple(box_a.max)
        corners_b = tuple(box_b.min) + tuple(box_b.max)
        scale = max(1.0, max(abs(c) for c in corners_a))
        if any(abs(x - y) > DETERMINISM_TOLERANCE * scale
               for x, y in zip(corners_a, corners_b, strict=True)):
            return f"part {a.name!r} had a different bounding box in the second build"
    return None


def _render_views(tessellation, parts, names, size, job_dir, note="", ghosts=()) -> dict:
    from .render import render_view

    views_dir = job_dir / "views"
    views_dir.mkdir(exist_ok=True)
    lows = [tuple(p.shape.bounding_box().min) for p in parts]
    highs = [tuple(p.shape.bounding_box().max) for p in parts]
    bbox = (tuple(min(c) for c in zip(*lows, strict=True)),
            tuple(max(c) for c in zip(*highs, strict=True)))
    # Placed references are drawn after the parts, pale, and named as references.
    meshes = [tessellation.meshes[p.name] for p in parts] + [g.part_mesh() for g in ghosts]
    for mesh in meshes:
        mesh.manifold()  # computed once here, not concurrently in every view
    unique = list(dict.fromkeys(names))
    # numpy releases the interpreter lock in the heavy steps, so views render in parallel.
    with ThreadPoolExecutor(max_workers=min(MAX_VIEW_THREADS, len(unique))) as pool:
        images = list(pool.map(lambda n: render_view(meshes, n, tuple(size), bbox, note), unique))
    written = {}
    for name, png in zip(unique, images, strict=True):
        (views_dir / f"{name}.png").write_bytes(png)
        written[name] = f"views/{name}.png"
    return written


# --------------------------------------------------------------------------------------
# the model process
# --------------------------------------------------------------------------------------


def _become_subreaper() -> bool:
    """Make this process the parent of every orphan among its descendants (Linux), so that
    nothing the model process starts can outlive the reaping below unnoticed."""
    if not sys.platform.startswith("linux"):
        return False
    try:
        import ctypes

        libc = ctypes.CDLL(None, use_errno=True)
        return libc.prctl(PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0) == 0
    except (OSError, AttributeError):
        return False


def _child_pids() -> list[int] | None:
    """The pids of this process's children (Linux, /proc), or None when they cannot be read."""
    pids: list[int] = []
    try:
        for task in os.listdir("/proc/self/task"):
            text = Path("/proc/self/task", task, "children").read_text(encoding="ascii")
            pids += [int(pid) for pid in text.split()]
    except (OSError, ValueError):
        return None
    return pids


def _reap_descendants() -> None:
    """Kill and collect everything the model process left behind (Linux). Returns only when
    this process has no children at all; otherwise raises ModelProcessFailed."""
    deadline = time.monotonic() + REAP_SECONDS
    while True:
        try:
            pid, _ = os.waitpid(-1, os.WNOHANG)
        except ChildProcessError:
            return  # no children: with the subreaper set, no descendant is alive
        if pid:
            continue
        pids = _child_pids()
        if pids is None:
            raise ModelProcessFailed(
                "the model script left processes running and they cannot be listed, so the "
                "build cannot be trusted"
            )
        for straggler in pids:
            try:
                os.kill(straggler, signal.SIGKILL)
            except (ProcessLookupError, PermissionError):
                pass
        if time.monotonic() > deadline:
            raise ModelProcessFailed(
                "the model script left processes running that could not be stopped, so the "
                "build cannot be trusted"
            )
        time.sleep(0.005)


def _load_libraries() -> None:
    """Import what the rest of a build uses, while the model process imports its own copy."""
    import build123d  # noqa: F401
    import manifold3d  # noqa: F401
    import ocp_tessellate.convert  # noqa: F401

    from . import checks, export, parts, render, tessellate  # noqa: F401


def _remove(path: Path) -> None:
    try:
        if path.is_dir() and not path.is_symlink():
            shutil.rmtree(path, ignore_errors=True)
        else:
            path.unlink(missing_ok=True)
    except OSError:
        pass


def _read_record(job_dir: Path):
    """The model process's record, validated strictly, or None when there is no usable one."""
    from pydantic import ValidationError

    from .model_run import RECORD_NAME
    from .request import parse_build_record

    path = job_dir / RECORD_NAME
    try:
        if path.is_symlink() or not path.is_file() or path.stat().st_size > MAX_RECORD_BYTES:
            return None
        return parse_build_record(json.loads(path.read_bytes().decode("utf-8")))
    except (OSError, ValueError, ValidationError, RecursionError) as exc:
        _log(f"the model process's record is unusable: {type(exc).__name__}")
        return None


# A model process started before the job, by a warm start (`hotend_engine.warm`); taken by
# the first build that needs one. Always None in a cold start.
_prestarted_model = None


def _run_model_process(job_dir: Path, timings: dict):
    """Run the model script in its own process and return its record.

    The caller has already read everything it needs from the job folder. The go signal is
    sent only after this process has loaded its own libraries (timed as `import_s`), so
    nothing a script does can reach into what is loaded here.
    """
    from .model_run import RECORD_NAME
    from .model_run import SCRATCH_NAME as MODEL_SCRATCH_NAME
    from .parts import BREP_NAME, INDEX_NAME
    from .region_pieces import BREP_NAME as PIECES_BREP
    from .region_pieces import INDEX_NAME as PIECES_INDEX

    # The test pieces are written by this process alone, after the script's process is gone.
    for name in (RECORD_NAME, RECORD_NAME + ".tmp", BREP_NAME, INDEX_NAME, PIECES_BREP,
                 PIECES_INDEX):
        _remove(job_dir / name)
    handed_over = (RECORD_NAME, BREP_NAME, INDEX_NAME)
    before = {entry.name for entry in job_dir.iterdir()}
    linux = sys.platform.startswith("linux")
    if linux and not _become_subreaper():
        raise ModelProcessFailed(
            "this system cannot make the worker a child subreaper, so a model script's "
            "processes could not be accounted for"
        )
    global _prestarted_model
    if _prestarted_model is not None:
        # A warm start: the model process loaded its libraries before the job existed and
        # now goes the way a cold one does (`hotend_engine.warm`). The worker's own import
        # was done before the start too; reported apart, not as no work.
        timings["prestart_import_s"] = _prestarted_model.import_s
        process, _prestarted_model = _prestarted_model.open(), None
    else:
        process = subprocess.Popen(
            [sys.executable, "-I", "-m", "hotend_engine.model_run", str(job_dir)],
            stdin=subprocess.PIPE, stdout=sys.stderr, cwd=job_dir,
        )
    try:
        started = time.perf_counter()
        _load_libraries()
        timings["import_s"] = round(time.perf_counter() - started, 3)
        started = time.perf_counter()
        try:
            process.stdin.write(b"g")
            process.stdin.close()
        except OSError:
            pass  # it is gone already; the exit code below says how
        code = process.wait()
        timings["model_process_s"] = round(time.perf_counter() - started, 3)
    except BaseException:
        process.kill()
        process.wait()
        raise
    finally:
        if linux:
            _reap_descendants()
        # Nothing a script may have put into either scratch folder is kept, and nothing else
        # it left in the job folder either: only the three files it hands over survive, and
        # only as plain files. Every artefact of this build is then written by this process.
        for name in (MODEL_SCRATCH_NAME, SCRATCH_NAME):
            _remove(job_dir / name)
        for entry in list(job_dir.iterdir()):
            if entry.name in handed_over:
                if entry.is_symlink() or not entry.is_file():
                    _remove(entry)
            elif entry.name not in before:
                _remove(entry)
        (job_dir / SCRATCH_NAME).mkdir(exist_ok=True)
    record = _read_record(job_dir)
    _remove(job_dir / RECORD_NAME)
    if record is None:
        how = f"signal {-code}" if code < 0 else f"exit code {code}"
        passed_on = 128 - code if code < 0 else code
        if passed_on in RESERVED_EXIT_CODES or not 0 < passed_on < 256:
            passed_on = EXIT_MODEL_PROCESS
        # SIGKILL and SIGXCPU are also how the kernel ends a process at its CPU time limit;
        # the launcher, which reads the kernel's own accounting, says whether it was that.
        cpu_limit = ", or it reached its CPU time limit" if code in (-9, -24) else ""
        raise ModelProcessFailed(
            f"the model process ended with {how} before it reported a result (the script "
            f"ended the interpreter, or the geometry kernel crashed{cpu_limit})",
            passed_on,
        )
    if code != 0:
        _log(f"the model process reported a result and then ended with exit code {code}")
    return record


def _print_notes(model, ctx) -> dict:
    """What print preparation needs besides the solids (the `print` object of
    model.parts.json): the orientations the script's PRINT prefers and the feature cards of
    this build, written from the worker's own rebuilt cards."""
    from .context import MissingFit

    hints = model.print_hints.parts if model.print_hints else {}
    cards = [] if isinstance(ctx.fit, MissingFit) else [
        card.declaration() for card in ctx.fit.cards
    ]
    notes = {
        "orientations": {name: list(hint.vector) for name, hint in hints.items()},
        "fits": cards,
    }
    if not isinstance(ctx.fit, MissingFit) and ctx.fit.pockets:
        # The pockets of this build, so the gauge op can make their test prints.
        notes["pockets"] = [pocket.declaration() for pocket in ctx.fit.pockets]
        notes["components"] = sorted(name for name, component in ctx.fit.components.items()
                                     if component.origin != "declared")
        things = [component for component in ctx.fit.components.values()
                  if component.origin == "declared"]
        if things:
            # A gauge of a pocket for a declared thing rebuilds it from these sizes.
            used = {entry[0] for thing in things for entry in thing.resolved.values() if entry}
            notes["things"] = [thing.declaration for thing in things]
            notes["thing_params"] = {
                "values": {name: ctx.fit.param_values[name] for name in sorted(used)},
                "specs": {name: {key: ctx.fit.param_specs[name].get(key)
                                 for key in ("provenance", "unit", "source")}
                          for name in sorted(used)}}
    return notes


def _references_report(ctx) -> tuple[list, list]:
    """(references, components) of a build for result.json: the measures and provenance of
    every reference object the request lists, and of every component the model used."""
    from .context import MissingFit

    if isinstance(ctx.fit, MissingFit):
        return [], []
    pockets = ctx.fit.pockets
    references = []
    for reference in ctx.references.values():
        entry = reference.report()
        mine = [pocket for pocket in pockets if pocket.reference is reference]
        entry["pockets"] = [
            {"pocket": pocket.name, "fit_class": pocket.fit, "shape": pocket.shape,
             "gap": round(pocket.clearance.target, 4), "drawn_offset": round(pocket.offset, 4),
             "size": [round(v, 4) for v in pocket.size], "placed": pocket.at is not None}
            for pocket in mine
        ]
        entry["used"] = bool(mine)
        references.append(entry)
    components = []
    for component in ctx.fit.components.values():
        entry = component.report()
        entry["body"] = component.reference.report()
        components.append(entry)
    return references, components


def _clean_timings(raw: dict) -> dict[str, float]:
    return {
        name: round(float(raw[name]), 3)
        for name in ("build_s", "determinism_s")
        if isinstance(raw.get(name), (int, float)) and not isinstance(raw.get(name), bool)
        and 0 <= raw[name] < 1e6
    }


def run_build(request, job_dir: Path, timings: dict) -> dict:
    from . import checks as checks_module
    from .context import make_context, resolve_inside
    from .model import (
        STDOUT_LIMIT,
        build_params,
        check_declared_parts,
        check_use_grips,
        check_use_holds,
        check_use_parts,
        check_use_required,
        load_model,
        rule_error,
    )

    known = checks_module.ALL_CHECK_IDS
    unknown = [c for c in (request.checks.only or ()) if c not in known]
    if unknown:
        raise BadRequest(
            f"checks.only names unknown check(s) {', '.join(unknown)}; known: "
            f"{', '.join(known)}"
        )
    result = _base_result("build")
    result.update({
        "stdout": "", "stdout_truncated": False, "params": {}, "param_specs": {}, "parts": [],
        "checks": [], "artifacts": {}, "warnings": [], "timings": timings,
    })
    # Everything that can be known without running the script is settled here: the script is
    # parsed, never executed, in this process.
    try:
        model = load_model(resolve_inside(job_dir, request.model_path, "model_path"))
        result["param_specs"] = model.param_specs
        try:
            params = build_params(model.param_specs, request)
        except ValueError as exc:
            raise rule_error(model, "ParameterError", str(exc), model.params_line) from None
        result["params"] = dict(params)
        law_results = []
        if model.laws is not None:
            from .checks.design_laws import preflight
            from .model import law_params

            try:
                law_results = preflight(model.laws, model.param_specs, params)
            except (ValueError, ArithmeticError) as exc:
                raise rule_error(model, "LawError", str(exc), model.declaration_lines["LAWS"]) from None
            failures = [r.message for r in law_results if r.status == "fail"]
            if failures:
                result["checks"] = [r.to_json() for r in law_results]
                raise rule_error(model, "LawError", " ".join(failures)[:3000],
                                 model.declaration_lines["LAWS"])
            law_params(model, params)
        if request.checks.require_use:
            # A write by the assistant: the script must carry the use contract.
            from hotend_fit.materials import material_facts

            material = request.context.material
            check_use_required(
                model, material_facts(material).family if material is not None else "")
    except ModelError as exc:
        result["status"], result["error"] = "model_error", exc.to_json()
        return result
    # The calibration and the reference files are read now, before any script code runs;
    # the checks use this context and this process's own copy of every reference.
    started = time.perf_counter()
    ctx = make_context(request.context, job_dir,
                       max_reference_triangles=request.limits.max_reference_triangles)
    if request.context.references:
        timings["references_s"] = round(time.perf_counter() - started, 3)

    # Load the comparison geometry here. The child can write to its job folder.
    if request.preserve_parts:
        from .checks.preservation import compare_parts, load_prior

        prior = load_prior(job_dir, request.preserve_parts)

    record = _run_model_process(job_dir, timings)
    timings.update(_clean_timings(record.timings))
    stdout = record.stdout.encode("utf-8", errors="replace")
    result["stdout"] = stdout[:STDOUT_LIMIT].decode("utf-8", errors="ignore")
    result["stdout_truncated"] = record.stdout_truncated or len(stdout) > STDOUT_LIMIT
    if record.status == "model_error":
        from .parts import BREP_NAME, INDEX_NAME

        for name in (BREP_NAME, INDEX_NAME):  # whatever it wrote before failing is no model
            _remove(job_dir / name)
        error = record.error
        result["status"] = "model_error"
        result["error"] = {
            "type": error.type[:200], "message": error.message[:4000], "line": error.line,
            "traceback": error.traceback[-MAX_TRACEBACK_CHARS:],
        }
        return result

    from .parts import BREP_NAME, INDEX_NAME, load_parts, save_parts, summarize

    try:
        parts = load_parts(job_dir)
    except BadRequest as exc:
        raise ModelProcessFailed(
            f"the model process reported a build but left no usable model ({exc})"
        ) from exc
    # From here on the script's process is gone and only its B-rep is used. The files it
    # wrote are replaced by this process's own, so what is stored is what was checked.
    _remove(job_dir / BREP_NAME)
    _remove(job_dir / INDEX_NAME)
    try:
        check_declared_parts(model, [part.name for part in parts])
        check_use_parts(model, [part.name for part in parts])
    except ModelError as exc:
        result["status"], result["error"] = "model_error", exc.to_json()
        return result
    from .context import MissingFit

    if record.fits is not None and not isinstance(ctx.fit, MissingFit):
        # Things the model declared are rebuilt from this process's own sizes.
        ctx.fit.set_params(params, model.param_specs)
        ctx.fit.restore(record.fits)
    if model.use is not None:
        # USE `holds` names what the part fits around: a reference or a component this
        # process's own copy of the build used.
        used: set[str] = set()
        if not isinstance(ctx.fit, MissingFit):
            used = {pocket.reference.name for pocket in ctx.fit.pockets} | set(ctx.fit.components)
        try:
            check_use_holds(model, used)
            if not isinstance(ctx.fit, MissingFit):
                check_use_grips(model, ctx.fit.pockets)
        except ModelError as exc:
            result["status"], result["error"] = "model_error", exc.to_json()
            return result
    summaries = [summarize(part, request.context.material) for part in parts]
    result["parts"] = summaries
    if (request.checks.enabled and request.checks.undeclared_joints and len(parts) > 1
            and (request.checks.only is None or "fit_pairs" in request.checks.only)):
        from .interfaces import cylindrical_interfaces

        interfaces = cylindrical_interfaces(parts, summaries)
        if interfaces:
            result["cylindrical_interfaces"] = interfaces
    if request.checks.inventory_bores:
        from .measure import bore_inventory

        result["bore_inventory"] = bore_inventory(parts, summaries)
    # Present only when the request lists references or the model used a component, so a
    # build without them answers exactly as before.
    references, components = _references_report(ctx)
    if references:
        result["references"] = references
    if components:
        result["components"] = components
        asked = [question for component in ctx.fit.components.values()
                 for question in component.questions()]
        if asked:
            result["questions"] = asked
    if references:
        from .checks.reference_fit import reference_questions

        asked = reference_questions(ctx, model.contract)
        if asked:
            result["questions"] = result.get("questions", []) + asked

    from .export import export_formats, write_step

    artifacts: dict[str, Any] = {}
    outputs = request.outputs
    started = time.perf_counter()
    if outputs.brep:
        if not save_parts(parts, job_dir, _print_notes(model, ctx)):
            result["warnings"].append(
                "The model declares so many feature cards that they were left out of "
                "model.parts.json; print preparation will not know its fit faces."
            )
        artifacts["brep"], artifacts["parts_index"] = BREP_NAME, INDEX_NAME
    if outputs.step:
        write_step(parts, job_dir / "model.step")
        artifacts["step"] = "model.step"
    timings["export_s"] = round(time.perf_counter() - started, 3)

    tessellation, tessellation_error, tessellation_crash = None, None, None
    if outputs.mesh or outputs.views or request.checks.enabled:
        from .tessellate import tessellate

        started = time.perf_counter()
        try:
            tessellation = tessellate(parts, request.limits.max_triangles)
        except Exception as exc:  # noqa: BLE001 - the build result is still worth returning
            traceback.print_exc(file=sys.stderr)
            tessellation_error = f"the model could not be tessellated ({str(exc)[:200]})"
            tessellation_crash = exc
            result["warnings"].append(f"No mesh or views were written: {tessellation_error}.")
        timings["tessellate_s"] = round(time.perf_counter() - started, 3)
        if tessellation is not None:
            unmapped = [name for name, mesh in tessellation.meshes.items()
                        if not mesh.edge_map_ok]
            if unmapped:
                result["warnings"].append(
                    "The edge numbers of mesh.json could not be matched to the solid for "
                    f"part(s) {', '.join(unmapped)}; measuring by edge index is unreliable "
                    "there."
                )

    if request.checks.enabled:
        started = time.perf_counter()
        env = checks_module.CheckEnv(
            parts, ctx, request.checks, tessellation, tessellation_error,
            contract=model.contract, assembly=model.assembly, motion=model.motion,
            print_hints=model.print_hints,
            preferred_height_mm=(request.context.printer.preferred_height_mm
                                 if request.context.printer else None),
            law_results=law_results,
            param_specs=model.param_specs, params=dict(params),
            tessellation_crash=tessellation_crash,
        )
        results = checks_module.run_checks(env)
        result["checks"] = [r.to_json() for r in results]
        # A question reference_fit adds (a guessed area of even thickness that the edge of an
        # opening crosses) is a question of the result too, once.
        known = {question["requirement"] for question in result.get("questions", [])}
        for check in results:
            if check.id == "reference_fit" and check.data.get("kind") == "provenance":
                for question in check.data.get("questions", []):
                    if question["requirement"] not in known:
                        known.add(question["requirement"])
                        result["questions"] = result.get("questions", []) + [question]
        if request.checks.contract:
            from .checks.contract import contract_questions

            result["questions"] = contract_questions(env) + result.get("questions", [])
        if checks_module.has_blocking_failure(results):
            result["status"] = "check_error"
        timings["checks_s"] = round(time.perf_counter() - started, 3)

    # An explicit preservation request always applies, even to a filtered build.
    if request.preserve_parts:
        preserved = compare_parts(prior, parts)
        result["checks"] += [row.to_json() for row in preserved]
        if checks_module.has_blocking_failure(preserved):
            result["status"] = "check_error"

    if request.orient is not None and tessellation is not None:
        # The orient stage on this build's tessellation. A failure leaves the fields out:
        # the core then says the parts were not judged; the build itself stands.
        started = time.perf_counter()
        try:
            from .print_jobs import build_orient

            orientations, facts = build_orient(request.orient, request.context, parts,
                                               tessellation, ctx, model,
                                               checks=results if request.checks.enabled else ())
            result.update({"stage": "orient", "orientations": orientations, "facts": facts})
        except BadRequest as exc:
            result["warnings"].append(f"The parts were not judged for printing: {exc}.")
        except Exception as exc:  # noqa: BLE001 - the build result is still worth returning
            traceback.print_exc(file=sys.stderr)
            result["warnings"].append(
                f"The parts were not judged for printing: {str(exc)[:200]}.")
        timings["orient_s"] = round(time.perf_counter() - started, 3)

    if model.test_pieces is not None:
        # The regions to print alone first (region_pieces): cut from this process's own
        # solids; a piece that is not offered is a note, never a hold on the model.
        from . import region_pieces

        started = time.perf_counter()
        pieces = region_pieces.cut_pieces(model, parts, ctx, tessellation)
        result["test_pieces"] = [piece.to_json() for piece in pieces]
        if request.checks.enabled and request.checks.only is None:
            result["checks"] += [piece.note() for piece in pieces if not piece.ok]
        if outputs.brep and region_pieces.save_pieces(pieces, job_dir):
            artifacts["test_pieces"] = region_pieces.BREP_NAME
            artifacts["test_pieces_index"] = region_pieces.INDEX_NAME
        timings["test_pieces_s"] = round(time.perf_counter() - started, 3)

    if model.use is not None:
        # What the product is for, as the script declared it, with the needs the checks read.
        from .use_brief import use_brief

        result["use_brief"] = use_brief(model.use, request.context.material,
                                        result.get("checks"), model.param_specs,
                                        model.contract, model.test_pieces)

    if tessellation is not None:
        ghosts = []
        if outputs.ghosts and not isinstance(ctx.fit, MissingFit) and ctx.fit.pockets:
            from .ghost import add_to_viewer, ghosts_of

            try:
                ghosts = ghosts_of(ctx.fit)
                if ghosts and outputs.mesh:
                    add_to_viewer(tessellation.viewer, ghosts)
            except Exception as exc:  # noqa: BLE001 - a ghost is display only
                traceback.print_exc(file=sys.stderr)
                ghosts = []
                result["warnings"].append(
                    f"The references could not be shown as ghosts: {str(exc)[:200]}.")
        if outputs.mesh:
            (job_dir / "mesh.json").write_text(tessellation.viewer_json(), encoding="utf-8")
            artifacts["mesh"] = "mesh.json"
        if outputs.views:
            started = time.perf_counter()
            try:
                artifacts["views"] = _render_views(
                    tessellation, parts, outputs.views, outputs.view_size, job_dir,
                    ghosts=ghosts,
                )
            except Exception as exc:  # noqa: BLE001 - the build result is still worth returning
                traceback.print_exc(file=sys.stderr)
                result["warnings"].append(f"The views could not be rendered: {str(exc)[:200]}.")
            timings["views_s"] = round(time.perf_counter() - started, 3)

    formats = tuple(f for f, wanted in (("stl", outputs.stl), ("3mf", outputs.threemf)) if wanted)
    if formats:
        started = time.perf_counter()
        exported, notes = export_formats(parts, formats, job_dir)
        artifacts.update(exported)
        result["warnings"] += notes
        timings["export_s"] = round(timings["export_s"] + time.perf_counter() - started, 3)
    result["artifacts"] = artifacts
    return result


# --------------------------------------------------------------------------------------
# measure, export, views, docs
# --------------------------------------------------------------------------------------


def run_measure(request, job_dir: Path, timings: dict) -> dict:
    from .measure import run_queries
    from .parts import load_parts

    parts = load_parts(job_dir)
    started = time.perf_counter()
    result = _base_result("measure")
    result["results"] = run_queries(parts, request.queries)
    timings["measure_s"] = round(time.perf_counter() - started, 3)
    return result


def run_export(request, job_dir: Path, timings: dict) -> dict:
    from .export import ViewingMeshError, export_formats
    from .parts import load_parts, select_parts

    parts = select_parts(load_parts(job_dir), request.parts)
    started = time.perf_counter()
    result = _base_result("export")
    try:
        artifacts, notes = export_formats(parts, request.formats, job_dir)
    except ViewingMeshError as exc:
        from .checks.base import ERROR, FAIL, CheckResult
        from .readback import CHECK_ID

        # Even if STEP was written in the job folder, it was never checked.
        # Offer a separate checked export. Do not silently change the format list.
        message = f"Export stopped. {exc} For CAD only, try exporting STEP alone."
        row = CheckResult(CHECK_ID, FAIL, ERROR, message, None,
                          {"could_not_run": True, "differences": [str(exc)]})
        result["status"] = "check_error"
        result["checks"] = [row.to_json()]
        result["artifacts"] = {}
        timings["export_s"] = round(time.perf_counter() - started, 3)
        return result
    result["artifacts"], result["warnings"] = artifacts, notes
    if "step" in request.formats or "3mf" in request.formats:
        from .readback import check_export

        row = check_export(parts, job_dir, artifacts)
        if row is None:
            raise BadRequest("the requested CAD files were not written")
        result["checks"] = [row.to_json()]
        if row.status != "pass":
            result["status"] = "check_error"
            result["artifacts"] = {}
    timings["export_s"] = round(time.perf_counter() - started, 3)
    return result


def run_readback(request, job_dir: Path, timings: dict) -> dict:
    from .parts import load_parts
    from .readback import read_back

    parts = load_parts(job_dir)
    started = time.perf_counter()
    result = _base_result("readback")
    result["checks"] = [read_back(parts, job_dir, request.interfaces).to_json()]
    timings["readback_s"] = round(time.perf_counter() - started, 3)
    return result


def _cut(parts: list, section) -> list:
    """Keep the half of every part behind the section plane, as seen from the iso camera."""
    from build123d import Box, Compound, Pos

    from .parts import NamedPart

    lows = [tuple(p.shape.bounding_box().min) for p in parts]
    highs = [tuple(p.shape.bounding_box().max) for p in parts]
    low = [min(c) - 1.0 for c in zip(*lows, strict=True)]
    high = [max(c) + 1.0 for c in zip(*highs, strict=True)]
    axis, keep_low = {"XY": (2, True), "XZ": (1, False), "YZ": (0, True)}[section.plane]
    if keep_low:
        high[axis] = min(high[axis], section.offset)
    else:
        low[axis] = max(low[axis], section.offset)
    size = [h - lo for lo, h in zip(low, high, strict=True)]
    if min(size) <= 0:
        return []
    keeper = Pos(*[(lo + h) / 2 for lo, h in zip(low, high, strict=True)]) * Box(*size)
    kept = []
    for part in parts:
        common = part.shape.intersect(keeper)
        solids = [s for item in (common or []) for s in item.solids()]
        if solids:
            shape = solids[0] if len(solids) == 1 else Compound(solids)
            kept.append(NamedPart(part.name, shape, part.color))
    return kept


def run_views(request, job_dir: Path, timings: dict) -> dict:
    from .parts import load_parts
    from .tessellate import tessellate

    parts = load_parts(job_dir)
    note = ""
    if request.section is not None:
        parts = _cut(parts, request.section)
        note = f"section {request.section.plane} at {request.section.offset:g} mm"
        if not parts:
            raise BadRequest("the section plane leaves nothing of the model to show")
    started = time.perf_counter()
    tessellation = tessellate(parts, request.limits.max_triangles)
    timings["tessellate_s"] = round(time.perf_counter() - started, 3)
    started = time.perf_counter()
    result = _base_result("views")
    result["artifacts"] = {
        "views": _render_views(tessellation, parts, request.views, request.size, job_dir, note)
    }
    timings["views_s"] = round(time.perf_counter() - started, 3)
    return result


def run_docs(request, job_dir: Path, timings: dict) -> dict:
    import importlib
    import importlib.util

    from . import docs
    from .context import resolve_inside

    started = time.perf_counter()
    if importlib.util.find_spec("hotend_fit") is not None:
        # Once, at the start of the op, before the index imports the catalogue, which writes
        # its lines when imported.
        from hotend_fit.components import ComponentError, set_device_file

        try:
            set_device_file(resolve_inside(job_dir, request.devices_path, "devices_path")
                            if request.devices_path else None)
        except ComponentError as exc:
            raise BadRequest(str(exc)) from exc
        if "hotend_fit.components.catalogue" in sys.modules:
            importlib.reload(sys.modules["hotend_fit.components.catalogue"])
    entries, versions = docs.build_index()
    timings["index_s"] = round(time.perf_counter() - started, 3)
    result = _base_result("docs")
    result["versions"] = versions
    result["docs"] = docs.search(entries, request.query, request.limit)
    return result


def run_prepare(request, job_dir: Path, timings: dict) -> dict:
    from .print_jobs import run_prepare as prepare

    return prepare(request, job_dir, timings, _base_result("prepare"))


def run_gauge(request, job_dir: Path, timings: dict) -> dict:
    from .calibration_jobs import run_gauge as gauge

    return gauge(request, job_dir, timings, _base_result("gauge"))


def run_calibrate(request, job_dir: Path, timings: dict) -> dict:
    from .calibration_jobs import run_calibrate as calibrate

    return calibrate(request, job_dir, timings, _base_result("calibrate"))


def run_references(request, job_dir: Path, timings: dict) -> dict:
    """Say what the request's reference files hold, without building anything: every
    object of each file with its plate, parts and size, and the measures of the object a
    selection names. A file whose selection is missing or ambiguous is listed with status
    `needs_selection`, so the caller can ask the user which object is meant."""
    from . import reference_io
    from .context import MissingFit, load_reference, make_context, resolve_inside

    ctx = make_context(request.context, job_dir, references=False)
    if isinstance(ctx.fit, MissingFit):
        raise BadRequest("references need the hotend_fit package, which is not installed")
    from hotend_fit.components import ComponentError, list_components, load_component
    from hotend_fit.materials import material_facts

    result = _base_result("references")
    result.update({"references": [], "components": [],
                   "available_components": list_components(), "warnings": []})
    limit = request.limits.max_reference_triangles
    started = time.perf_counter()
    for spec in request.context.references:
        path = resolve_inside(job_dir, spec.path, f"context.references[{spec.name!r}].path")
        entry: dict = {"name": spec.name, "file": spec.path, "status": "ok", "message": ""}
        loaded = None
        try:
            reference, loaded = load_reference(spec, job_dir, limit)
            entry["reference"] = reference.report()
        except BadRequest as exc:
            entry["message"] = str(exc)
            try:
                loaded = reference_io.read_reference_file(path, spec.format,
                                                          max_triangles=limit)
                entry["status"] = "needs_selection"
            except reference_io.ReferenceFileError:
                entry["status"] = "unreadable"
        if loaded is not None:
            entry.update({
                "format": loaded.format, "bytes": loaded.bytes, "sha256": loaded.sha256,
                "unit": loaded.unit, "producer": loaded.producer, "notes": list(loaded.notes),
                "objects": [found.listing() for found in loaded.objects[:256]],
            })
        result["references"].append(entry)
    timings["references_s"] = round(time.perf_counter() - started, 3)
    for component_id in request.components:
        try:
            component = load_component(component_id)
        except ComponentError as exc:
            raise BadRequest(str(exc)) from exc
        entry = component.report(used=list(component.features))
        entry["rules"] = {name: datum.to_json() for name, datum in component.rules.items()}
        entry["envelope"] = {name: datum.to_json() for name, datum in component.envelope.items()}
        result["components"].append(entry)
    if request.context.material is not None:
        result["material"] = material_facts(request.context.material).to_json()
    return result


def run_plan(request, job_dir: Path, timings: dict) -> dict:
    from .planning import run_plan as plan

    return plan(request, job_dir, _base_result("plan"))


def run_features(request, job_dir: Path, timings: dict) -> dict:
    """Inspect or edit the source only. A candidate still needs a separate build."""
    from .context import resolve_inside
    from .features import edit_features

    result = _base_result("features")
    try:
        result["features"] = edit_features(resolve_inside(job_dir, "model.py", "model_path"), request.edits)
    except ModelError as exc:
        result["status"], result["error"] = "model_error", exc.to_json()
    return result


def run_sweep(request, job_dir: Path, timings: dict) -> dict:
    """The `sweep` op: the model at a few parameter settings, judged one after the other,
    with nothing stored (docs/PROTOCOL.md section 3.2).

    This process still runs no script code: it parses the script's PARAMS, refuses a
    setting that names an unknown parameter or a value outside its declared range before
    anything runs, and starts the model process, where the range sampler builds and checks
    every setting (`hotend_fit.sampler.sweep`). The report comes back in the model
    process's record and is passed on only in the strict shape of `SweepReport`: it is
    what that process claims, so the core gives it to the agent as advice and never makes
    a version, a check outcome or a print of it. A build of a version is always judged
    here, in this process."""
    from .context import resolve_inside
    from .model import load_model, merge_params, rule_error

    result = _base_result("sweep")
    result.update({"stdout": "", "params": {}, "param_specs": {}, "warnings": []})
    try:
        model = load_model(resolve_inside(job_dir, request.model_path, "model_path"))
        result["param_specs"] = model.param_specs
        try:
            result["params"] = dict(merge_params(model.param_specs, request.params))
            for setting in request.settings:
                merge_params(model.param_specs, {**request.params, **setting})
        except ValueError as exc:
            raise rule_error(model, "ParameterError", str(exc), model.params_line) from None
    except ModelError as exc:
        result["status"], result["error"] = "model_error", exc.to_json()
        return result
    record = _run_model_process(job_dir, timings)
    timings.update(_clean_timings(record.timings))
    if record.status == "model_error":
        error = record.error
        result["status"] = "model_error"
        result["error"] = {
            "type": error.type[:200], "message": error.message[:4000], "line": error.line,
            "traceback": error.traceback[-MAX_TRACEBACK_CHARS:],
        }
        return result
    if record.sweep is None:
        raise ModelProcessFailed("the model process reported a sweep without its report")
    result["sweep"] = record.sweep.model_dump(mode="json")
    return result


def run_picture(request, job_dir: Path, timings: dict) -> dict:
    """A picture a person picked, drawn again from its pixels alone (`picture.py`)."""
    from .picture import run_picture as picture

    return picture(request, job_dir, timings, _base_result("picture"))


_OPS = {"build": run_build, "measure": run_measure, "export": run_export, "views": run_views,
        "readback": run_readback,
        "docs": run_docs, "prepare": run_prepare, "gauge": run_gauge,
        "calibrate": run_calibrate, "references": run_references, "sweep": run_sweep, "plan": run_plan,
        "picture": run_picture, "features": run_features}


def run_job(job_dir: Path) -> int:
    """Handle the request in `job_dir`. Returns the process exit code."""
    began = time.perf_counter()
    timings: dict[str, float] = {}
    op = None
    scratch = None
    try:
        scratch = _confine_to(job_dir)
        request = _read_request(job_dir)
        op = request.op
        result = _OPS[op](request, job_dir, timings)
        result.setdefault("timings", timings)
        code = EXIT_OK
    except ModelProcessFailed as exc:
        # No verdict can be given. Nothing the script may have written as a result is left.
        _log(str(exc))
        from .parts import BREP_NAME, INDEX_NAME

        for name in (RESULT_NAME, RESULT_NAME + ".tmp", BREP_NAME, INDEX_NAME):
            _remove(job_dir / name)
        if scratch is not None:
            shutil.rmtree(scratch, ignore_errors=True)
        return exc.code
    except BadRequest as exc:
        _log(f"bad request: {exc}")
        result = _base_result(op, "internal_error", {
            "type": "bad_request", "message": str(exc), "line": None, "traceback": "",
        })
        code = EXIT_BAD_REQUEST
    except Exception as exc:  # noqa: BLE001 - every failure must still produce result.json
        trace = traceback.format_exc()
        _log(trace)
        result = _base_result(op, "internal_error", {
            "type": type(exc).__name__, "message": str(exc)[:2000], "line": None,
            "traceback": trace[-8000:],
        })
        code = EXIT_OK
    if scratch is not None:
        shutil.rmtree(scratch, ignore_errors=True)
    timings["total_s"] = round(time.perf_counter() - began, 3)
    result["timings"] = timings
    _write_result(job_dir, result)
    return code


def main(argv: list[str] | None = None) -> int:
    args = sys.argv[1:] if argv is None else argv
    if len(args) != 1:
        _log("usage: python -I -m hotend_engine.worker <job-dir>")
        return EXIT_BAD_REQUEST
    job_dir = Path(args[0])
    if not job_dir.is_dir():
        _log(f"bad request: job folder {args[0]!r} does not exist")
        return EXIT_BAD_REQUEST
    return run_job(job_dir.resolve())


if __name__ == "__main__":
    sys.exit(main())
