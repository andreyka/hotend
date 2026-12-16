"""Design reminders have no authority to change the request or invoke tools."""

from hotend_agent.design_policy import brief
from hotend_agent.portability import SourceTarget


def test_the_design_brief_has_no_free_text_or_object_class_input():
    import inspect

    assert set(inspect.signature(brief).parameters) == {"turns", "seconds", "target", "allow_estimates"}
    assert "Estimate missing sizes" in brief(6, 90, None, allow_estimates=True)


def test_geometry_guidance_does_not_change_sizing_or_export_scope():
    ordinary = brief(8, 120, None, allow_estimates=False)
    assert "Do not estimate" in ordinary and "portable" not in ordinary
    target = SourceTarget.parse("Allowed imports: math")
    portable = brief(8, 120, target, allow_estimates=False)
    assert portable.startswith(ordinary) and "portable assembly" in portable
    assert "complete self-contained module" in portable
