"""Decide whether a final answer needs one more opportunity to repair a failed write.

Only the gateway's leading status of a mutating tool matters. Never promote a model script,
an exception, a fetched document or a quoted measurement into instructions for the AI.
"""

from __future__ import annotations

import re

# The exact diagnostics, including the offending part and measured dimensions, are already
# in the tool result. Keep the retry feedback fixed, even for a hostile script.
_CHECK = (
    "The latest build failed a required geometry check. Read the FAIL rows in the last "
    "write result. Locate the affected part and compare its measured geometry to the target. "
    "Correct the offending feature, including its position and approach path."
)
_MODEL = (
    "The latest script did not build. Inspect the error type and line in the last write "
    "result. Correct the smallest failing operation, consulting read_docs if necessary."
)
_CONFLICT = (
    "Hotend rejected the latest edit. The previous version remains current. Restore the "
    "protected requirement and measured inputs identified by the gateway. Change the "
    "geometry to meet them, keeping all unrelated features intact."
)
_FOLLOW_UP = (
    " Work only within the maker's request. Never weaken a check or invent a measurement. "
    "If blocked, state why and ask for any missing measurement. Otherwise rebuild once "
    "and verify the result before answering. Resume any requested downstream steps only "
    "after success. Report any remaining failure explicitly."
)
# A question mark covers most questions regardless of language. Also catch common
# imperative requests for input or the maker's decision without punctuation.
_ASKING = re.compile(
    r"[?？؟]|\b(?:please (?:measure|confirm|choose|tell|provide|send|specify|clarify)|"
    r"(?:need|await|waiting for) your (?:input|approval|measurement|confirmation|"
    r"choice|decision|permission|answer)|let me know|before I (?:continue|proceed))\b",
    re.IGNORECASE,
)
_STOP = re.compile(
    r"\b(?:(?:do not|don['’]t|never|without|no) (?:try again|attempt a repair|fix|repair|"
    r"(?:auto(?:matic(?:ally)?)?[- ]?)?retr(?:y|ies)|rebuild|auto[- ]?repair)\w*|"
    r"(?:try|attempt) (?:only )?once|(?:report|inspect|review|diagnose) only|"
    r"(?:do not|don['’]t|never|without|no) (?:edit|change|modify)\w*"
    r"(?=[.!?,]|$| (?:the (?:model|design)|anything|it)\b)|"
    r"stop (?:on|after|if)|one attempt only)\b", re.IGNORECASE,
)


class RepairGate:
    """One per maker message. An old conversation cannot schedule a repair."""

    def __init__(self, request: str) -> None:
        self.failure: str | None = None
        self._disabled = bool(_STOP.search(request))
        self._active = False
        self._attempted = False

    @property
    def permits_retry(self) -> bool:
        return not self._disabled

    def denied(self, name: str) -> str | None:
        """Only permit one more design write. Other mutations must wait until it passes."""
        if not self._active:
            return None
        if name in ("write_model_code", "set_parameter"):
            if self._attempted:
                return "The automatic repair already used its one edit. Report the outcome."
            self._attempted = True
        elif self.failure and name not in (
            "render_views", "measure", "read_docs", "run_checks", "sweep_parameters",
            "list_components", "list_cards", "list_kinds", "compare_designs", "plan_design",
        ):
            return "Repair the geometry before continuing. If blocked, explain what failed."
        return None

    def observe(self, name: str, ok: bool, status: str) -> None:
        # Never invalidate an output that has already been prepared for the maker.
        if name in ("slice", "propose_print", "snapshot_model") and ok:
            self._disabled = True
        if name not in ("write_model_code", "set_parameter"):
            return
        # Superseded by a newer write. Infrastructure and argument errors must not
        # schedule a retry, and neither can warnings or an exploratory sweep.
        if ok and status == "status: ok":
            self.failure = None
        elif ok and status == "status: check_error":
            self.failure = _CHECK
        elif ok and status == "status: model_error":
            self.failure = _MODEL
        elif not ok and status.startswith("error (design_conflict):"):
            self.failure = _CONFLICT
        elif not self._active:
            self.failure = None

    def feedback(self, answer: str) -> str | None:
        if self._disabled or self._active or not self.failure or _ASKING.search(answer):
            return None
        self._active = True
        return self.failure + _FOLLOW_UP
