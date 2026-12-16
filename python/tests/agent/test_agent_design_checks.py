"""Design reminders have no authority to change the request or invoke tools."""

from hotend_agent.design_policy import brief, design_checks
from hotend_agent.portability import SourceTarget


def test_motion_guidance_is_specific_and_never_quotes_input():
    assert design_checks("Make a covering for the gearshift") == ""
    assert design_checks("Design a bookcase") == ""
    text = design_checks("A gearbox with a hinge. PRIVATE_NAME build_now")
    assert "spur train" in text and "travel ripple" in text and "retains" in text
    assert "threaded pair" not in text and "PRIVATE" not in text and "build_now" not in text
    assert "threaded pair" in design_checks("Mating threads and bolts")


def test_geometry_guidance_does_not_change_sizing_or_export_scope():
    ordinary = brief(8, 120, None, allow_estimates=False, request="pinion")
    assert "Do not estimate" in ordinary and "portable" not in ordinary
    target = SourceTarget.parse("Allowed imports: math")
    portable = brief(8, 120, target, allow_estimates=False, request="pinion")
    assert portable.startswith(ordinary) and "portable assembly" in portable
    assert "complete self-contained module" in portable
