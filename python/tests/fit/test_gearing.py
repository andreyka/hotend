"""Cross-check the short gear sizing search with a small independent exhaustive search."""

import math
from itertools import product

import pytest

from hotend_fit.gearing import spur_options


@pytest.mark.parametrize(("centers", "target", "root"), [
    ([(0, 0), (0, 42)], -0.625, 0),
    ([(0, 0), (24, 0), (24, 36)], 0.5, 3),
    ([(0, 0), (30, 0), (70, 0)], 0.6, 6),
    ([(1, 2), (16, 22), (46, 22)], 0.72, 0),
])
def test_counts_and_error_frontier_match_all_small_trains(centers, target, root):
    actual = spur_options(centers, target, min_module=1.5, max_error=0.2, root_radius=root)
    solutions = []
    for counts in product(range(12, 45), repeat=len(centers)):
        module = 2 * math.dist(*centers[:2]) / sum(counts[:2])
        if module < 1.5 or module * (min(counts)/2 - 1.25) <= root:
            continue
        if len(counts) == 3:
            if not math.isclose(math.dist(*centers[1:]), module * sum(counts[1:]) / 2):
                continue
            if math.dist(centers[0], centers[-1]) <= module * (2 + (counts[0] + counts[-1]) / 2):
                continue
        ratio = (-1)**(len(centers)-1) * counts[0] / counts[-1]
        error = abs(ratio - target) / abs(target)
        if error <= 0.2:
            solutions.append((-module, error, counts))
    expected = []
    for negative, error, teeth in sorted(solutions):
        if not expected or error < expected[-1][1]:
            expected.append((-negative, error, teeth))
    assert expected and [(s["module_mm"], s["relative_error"], tuple(s["teeth"]))
                         for s in actual] == expected


def test_infeasible_pitch_or_interfering_nonadjacent_gears_return_no_candidates():
    assert spur_options([(0, 0), (5, 0)], -1) == []
    assert spur_options([(0, 0), (35, 0), (0, 1)], 1) == []
    assert spur_options([(0, 0), (30, 0), (30, 30.354)], 1) == []
    assert spur_options([(0, 0), (50, 0)], -1, root_radius=26) == []


@pytest.mark.parametrize(("centers", "target"), [
    ([(0, 0), (40, 0)], 1), ([(0, 0), (1, 0), (2, 0)], -1),
    ([(0, 0), (0, 0)], -1), ([(0, 0), (float("inf"), 2)], -1),
    ([(0, 0)], 1), ([(0, 0), (20, 0)], float("nan")),
])
def test_reject_bad_direction_and_dimensions(centers, target):
    with pytest.raises(ValueError):
        spur_options(centers, target)
