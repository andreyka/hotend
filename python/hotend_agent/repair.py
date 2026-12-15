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
    "protected requirement and inputs identified by the gateway. Keep saved rules, slider "
    "bounds and active values. Apply linked fixes together. Resolve your own estimates "
    "without asking the maker to change a rule or supply measurements."
)
_FOLLOW_UP = (
    " Work only within the maker's request. Never weaken a check or invent a measurement. "
    "Use labeled estimates for missing sizes. If blocked, state why. Otherwise rebuild once "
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


# This recovery supplements the normal instructions. Only recognize a request
# for work in the maker's own message. A question or a tool result cannot grant
# permission to create a model or prepare a job.
_PREFIX = (r"^\s*(?:(?:(?:can|could|would) you|I want you to|I['\u2019]d like you to)\s+)?"
           r"(?:please\s+)?(?:3d[- ])?")
_DESIGN = re.compile(
    _PREFIX + r"(?:make|build|create|design|model|draw|generate|redesign|resize|adapt)\b"
    r"(?!\s+(?:me )?(?:a |an )?(?:list|plan|guide|specifications?|recommendations?|"
    r"instructions|prompt|sense|sure|number|advice|ideas?|options?|review|tips?)\b)",
    re.IGNORECASE,
)
_PRINT = re.compile(
    r"\b(?:print(?![- ](?:profiles?|settings|quality|times?|advice|tips?|estimates?)\b)"
    r"|queue\b.*\b(?:job|print)|propose a print)\b", re.IGNORECASE,
)
_PREPARE = re.compile(r"\b(?:slice|prepare\b.*\bprint)\b", re.IGNORECASE)
_STOP_ESTIMATING = re.compile(
    r"\b(?:wait|hold off|before (?:you|we)|ask (?:me|first)|discuss|only explain|"
    r"questions? first|check with me|no changes|approval first|until I confirm|"
    r"(?:don['\u2019]t|do not|never|no|without) (?:make|build|design|generate|print|slice|"
    r"queue|propose|estimat\w*|guess\w*|assum\w*|using estimates|making assumptions)|"
    r"exact (?:measurements?|dimensions?) only|(?:need|want|require) my approval)\b", re.IGNORECASE,
)
_SPEC = re.compile(
    r"\b(?:measure\w*|sizes?|dimensions?|width|length|height|diameter|thickness|depth|"
    r"wide|long|tall|thick|offset|spacing|clearance|fit|specs?|specifications?|"
    r"preferences?|styles?|layouts?|colou?rs?|shape|finish|profile|estimates?|guesses?|"
    r"assumptions?)\b", re.IGNORECASE,
)
_STALLED = re.compile(
    r"[?？؟]|\b(?:please|I need|need (?:you|the|a|your)|before I|waiting for|let me know|"
    r"send me|provide|specify|tell me|measure (?:your|the))\b", re.IGNORECASE,
)
_NO_OVERRIDE = re.compile(
    r"\b(?:unsafe|hazard\w*|contradict\w*|conflict\w*|incompatible|permission|"
    r"not configured|printer setup|missing hardware|build plate|nozzle|credentials?)\b", re.IGNORECASE,
)
_ESTIMATE = (
    "Missing specifications alone do not block the requested work. No reply is needed. "
    "Use plausible defaults and mark estimated inputs and dependent requirements guessed. "
    "State the important values, uncertainty and optional edits. Keep all explicit "
    "constraints. Report real blockers. Never assume consent or hardware."
)


class RepairGate:
    """One per maker message. An old conversation cannot schedule a repair."""

    def __init__(self, request: str) -> None:
        self.failure: str | None = None
        self._disabled = bool(_STOP.search(request))
        self._active = False
        self._attempted = False
        brief = request.split("\n[", 1)[0]
        exceptions = re.sub(r"\b(?:don['\u2019]t|do not|never) ask me\b", "", brief, flags=re.IGNORECASE)
        allowed = not self._disabled and not _STOP_ESTIMATING.search(exceptions)
        self._design = allowed and bool(_DESIGN.match(brief))
        # Only a leading command or an explicit follow-on step counts.
        action = re.sub(_PREFIX, "", brief, flags=re.IGNORECASE)
        commands = re.split(r"\b(?:and|then)\s+", action, flags=re.IGNORECASE)
        if not self._design:
            commands = commands[:1]
        self._queue = allowed and any(_PRINT.match(c) for c in commands)
        self._prepare = self._queue or (allowed and any(_PREPARE.match(c) for c in commands))
        self._edited = False
        self._built = False
        self._sliced = False
        self._finished = False
        self._estimated = False

    @property
    def permits_retry(self) -> bool:
        return not self._disabled

    def denied(self, name: str) -> str | None:
        """Only permit one more design write. Other mutations must wait until it passes."""
        if self._estimated and (
            (name == "slice" and (not self._prepare or self._sliced))
            or (name == "propose_print" and (not self._queue or self._finished))
            or (name in ("write_model_code", "set_parameter", "edit_features") and (not self._design or self._sliced))
            or name == "snapshot_model"
        ):
            return "This step is outside the original request. Keep to the requested work."
        if not self._active:
            return None
        if name in ("write_model_code", "set_parameter", "edit_features"):
            if self._attempted:
                return "The automatic repair already used its one edit. Report the outcome."
            self._attempted = True
        elif self.failure and name not in (
            "render_views", "measure", "read_docs", "run_checks", "sweep_parameters",
            "list_components", "list_cards", "list_kinds", "compare_designs", "plan_design", "list_features",
        ):
            return "Repair the geometry before continuing. If blocked, explain what failed."
        return None

    def observe(self, name: str, ok: bool, status: str) -> None:
        # Never invalidate an output that has already been prepared for the maker.
        if name in ("propose_print", "snapshot_model") or (name == "slice" and not ok):
            self._finished = True
        if name == "slice":
            self._sliced = ok
        if name in ("slice", "propose_print", "snapshot_model") and ok:
            self._disabled = True
        if name not in ("write_model_code", "set_parameter", "edit_features"):
            return
        self._edited = True
        self._built = ok and status == "status: ok"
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

    def estimate_feedback(self, answer: str, tools: set[str]) -> str | None:
        """At most one nudge in the existing budget, only for a stalled work request."""
        if (self._estimated or self._finished or self._active or self.failure
                or (self._edited and not self._built) or _NO_OVERRIDE.search(answer)
                or not _SPEC.search(answer) or not _STALLED.search(answer)):
            return None
        if self._sliced:
            if not self._queue or "propose_print" not in tools:
                return None
            step = " If the slice is ready, include the estimates in the requested pending proposal."
        elif self._design and not self._edited and "write_model_code" in tools:
            step = " Build and check the requested model now using write_model_code."
        elif self._prepare and "slice" in tools:
            step = " Continue only the requested print preparation with the checked model."
        else:
            return None
        self._estimated = True
        return _ESTIMATE + step

    def feedback(self, answer: str) -> str | None:
        if self._disabled or self._active or not self.failure:
            return None
        if _ASKING.search(answer) and not (
            self._design and self.failure != _CONFLICT
            and _SPEC.search(answer) and not _NO_OVERRIDE.search(answer)
        ):
            return None
        self._active = True
        return self.failure + _FOLLOW_UP
