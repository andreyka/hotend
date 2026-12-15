"""Run offline product regressions with project dependencies already installed."""

from __future__ import annotations

import hashlib
import json
import os
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ET
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
PYTHON = ROOT / "python"
STEAMER = "tests/scenarios/test_scenario_dumpling_steamer.py"
FAMILY = "tests/engine/test_parametric_family.py"
MOTION = "tests/engine/test_engine_motion.py"
LAWS = "tests/engine/test_engine_design_laws.py"
PLAN = "tests/engine/test_engine_planning.py"
RELEASE = "tests/fit/test_fit_release.py"
FIT = "tests/fit/test_fit_resolver.py"
ESTIMATED = "crates/hotend-core/tests/estimated_print.rs"
FEATURES = "crates/hotend-core/tests/feature_edits.rs"
BOX = "docs/examples/modular_cable_box.py"
STUDY = "crates/hotend-core/tests/read_only_tools.rs"
FLOW = "crates/hotend-core/src/review_cycle_flow_tests.rs"

# All scenario cases share the same seven synthetic builds. Select explicitly
# so a local reference library can never enter the evaluation.
GROUPS = {
    "creative_variants": (STEAMER, [
        "the_count_makes_one_basket_for_several_dumplings",
        "the_depth_is_a_slider_and_the_closed_holder_does_not_change_with_it",
        "the_cover_can_be_set_aside_for_a_picture_of_the_open_basket",
    ]),
    "reference": (STEAMER, [
        "the_reference_is_shown_as_a_ghost_and_is_in_no_export",
        "swapping_the_reference_for_another_dumpling_re_fits_the_holder",
    ]),
    "fit": (STEAMER, [
        "the_dumpling_fits_its_room_with_the_declared_clearance_measured_on_the_solids",
        "the_lid_joint_is_reported_as_not_card_verified_and_the_knob_as_verified",
        "every_piece_prints_without_support_on_one_plate",
    ]),
    "parametric": (FAMILY, [
        "step_matches_analytic_dimensions_and_volume[compact]",
        "step_matches_analytic_dimensions_and_volume[nominal]",
        "step_matches_analytic_dimensions_and_volume[long]",
        "a_shifted_key_is_caught_on_build_and_again_on_export",
        "sweep_exposes_a_disconnected_floor_parameter[live]",
        "sweep_exposes_a_disconnected_floor_parameter[frozen]",
    ]),
    "dimension_rules": (LAWS, [
        "rule_suggests_an_edit_that_rebuilds_without_changing_measurements",
        "incompatible_enclosure_explains_the_conflict_without_a_fake_fix",
        "passing_rules_cannot_hide_a_wrong_solid",
        "sweep_rejects_bad_sliders_before_geometry",
    ]),
    "planning": (PLAN, [
        "plan_before_code_keeps_room_at_all_eight_tolerance_corners",
        "nominal_fit_cannot_hide_incompatible_tolerances",
        "unselected_and_saved_sliders_cannot_be_silently_adjusted",
        "solid_extent_catches_a_disconnected_width_even_below_report_precision",
    ]),
    "release": (RELEASE, [
        "a_fused_roof_stops_release_even_when_the_perimeter_stretches",
        "a_web_between_slot_probes_still_ties_the_two_walls_together",
    ]),
    "mixed_fit": (FIT, ["a_printed_peg_can_bind_in_a_bought_sleeve_at_mixed_bounds"]),
    "motion": (MOTION, [
        "worker_uses_the_literal_and_real_solids_for_a_static_clear_midpoint_collision",
        "parameter_sampler_rechecks_the_path_at_each_setting",
        "a_hinge_sweeps_around_its_own_origin_without_moving_the_model",
        "turn_then_translate_in_world_coordinates_and_include_endpoint",
        "two_moving_parts_against_one_another_and_a_third_fixed_part",
        "a_pin_inside_a_tube_clears_despite_overlapping_bounds",
        "continuous_slide_catches_a_thin_obstacle_between_samples",
    ]),
}
TURNS = [
    "a_rewrite_retains_an_active_slider_across_a_new_script",
    "changing_a_measured_size_rolls_back_even_when_both_versions_pass",
    "maker_dimensions_survive_new_messages_and_failed_drafts",
]


def run(args: list[str], cwd: Path) -> str:
    process = subprocess.run(args, cwd=cwd, text=True, stdout=subprocess.PIPE,
                             stderr=subprocess.STDOUT, timeout=1800, check=False)
    if process.returncode:
        sys.stderr.write(process.stdout[-12000:])
        raise SystemExit(process.returncode)
    return process.stdout


def evaluate() -> dict[str, list[str]]:
    owners = {"test_" + name: group for group, (_, cases) in GROUPS.items() for name in cases}
    nodes = [f"{path}::test_{name}" for path, cases in GROUPS.values() for name in cases]
    results = {group: [] for group in GROUPS}
    print("Checking synthetic CAD fixtures", file=sys.stderr)
    with tempfile.TemporaryDirectory() as tmp:
        report = Path(tmp) / "report.xml"
        run([sys.executable, "-m", "pytest", "-q", "-p", "no:cacheprovider",
             f"--junitxml={report}", *nodes], PYTHON)
        seen = set()
        for case in ET.parse(report).iter("testcase"):
            name = case.attrib["name"]
            if name not in owners or name in seen or any(
                case.find(tag) is not None for tag in ("failure", "error", "skipped")
            ):
                raise SystemExit(f"Unverified case {name}")
            seen.add(name)
            results[owners[name]].append(name)
        if set(owners) != seen:
            raise SystemExit(f"Missing cases {sorted(set(owners) - seen)}")
    print("Checking scripted conversations through the sandbox", file=sys.stderr)
    turns = [f"review_cycle_flow_tests::{name}" for name in TURNS]
    output = run(["cargo", "test", "--offline", "--locked", "-p", "hotend-core", "--lib",
                  "--", "--exact", "--test-threads=1", "--nocapture", *turns], ROOT)
    if "SKIPPED" in output or f"test result: ok. {len(turns)} passed" not in output:
        raise SystemExit(f"Missing or skipped conversation\n{output[-2000:]}")
    results["multi_turn"] = turns
    for target, group, test in (
        ("read_only_tools", "cad_study",
         "plan_design_rebuilds_independent_extent_counterexamples_without_saving"),
        ("feature_edits", "features",
         "a_lid_edit_preserves_the_body_and_slider_and_can_be_undone_in_isolation"),
        ("feature_edits", "linked_edits",
         "linked_parameter_and_requirement_updates_are_atomic"),
        ("estimated_print", "estimates",
         "estimated_dimensions_reach_a_pending_print_without_another_answer"),
    ):
        output = run(["cargo", "test", "--offline", "--locked", "-p", "hotend-core",
                      "--test", target, "--", "--exact", "--nocapture", test], ROOT)
        if "SKIPPED" in output or "test result: ok. 1 passed" not in output or test not in output:
            raise SystemExit(f"Missing or skipped {target} test\n{output[-2000:]}")
        results[group] = [test]
    return results


def main() -> None:
    if not __debug__:
        raise SystemExit("Run without Python optimization")
    for key in ("HOTEND_TEST_ALLOW_SKIP", "HOTEND_REFS_DIR", "PYTEST_ADDOPTS",
                "PYTHONOPTIMIZE", "PYTHONPATH"):
        os.environ.pop(key, None)
    os.environ.update(OPENBLAS_NUM_THREADS="1", OMP_NUM_THREADS="1", CARGO_BUILD_JOBS="2",
                      HOTEND_PYTHON=sys.executable, HOTEND_PYTHON_SRC=str(PYTHON),
                      PYTEST_DISABLE_PLUGIN_AUTOLOAD="1")
    fixtures = [PYTHON / name for name in (STEAMER, FAMILY, MOTION, LAWS, PLAN, RELEASE, FIT,
                "tests/scenarios/scenario_harness.py",
                "tests/models/scenarios/dumpling-steamer/model.py",
                "tests/models/scenarios/dumpling-steamer/reference.json")] + [ROOT / name for name in (FLOW, STUDY, ESTIMATED, FEATURES, BOX)]
    hashes = {str(p.relative_to(ROOT)): hashlib.sha256(p.read_bytes()).hexdigest() for p in fixtures}
    passed = evaluate()
    print(json.dumps({"suite": "product-v1", "fixture_sha256": hashes, "passed": passed,
                      "total": sum(map(len, passed.values()))}, sort_keys=True, indent=2))


if __name__ == "__main__":
    main()
