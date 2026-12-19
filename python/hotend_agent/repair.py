"""Decide whether a final answer needs one more opportunity to repair a failed write.

Only the gateway's leading header of a mutating tool matters. Never promote a model script,
an exception, a fetched document or a quoted measurement into instructions for the AI.
"""

from __future__ import annotations

import hashlib
import json
import re
from typing import Any

# Only the gateway writes these first three lines. A marker in a later
# diagnostic, script output or quoted report cannot change the repair policy.
_SAVED_CHECK_HEADER = r"status: check_error\nversion: [0-9]{1,10} created and now current"
_SAVED_CHECK = re.compile(_SAVED_CHECK_HEADER + r"(?:\n|$)")
_PRINT_ONLY = re.compile(_SAVED_CHECK_HEADER + r"\nfailures: print_only(?:\n|$)")


_INTERFACE_HEADER = re.compile(
    r"status: (?:ok|check_error)\nversion: [0-9]{1,10} created and now current\n"
    r"(?:failures: print_only\n)?repair: functional_interface(?:\n|$)"
)
_INTERFACE = (
    "The built interface missed a functional check. Read the interface evidence. "
    "For an actual mismatch repair only the mating feature. Use plan_design on a linked "
    "bounded style slider or compare_designs for two alternatives before replacing the "
    "current design. Keep all working checks, inputs, roles, travel and tolerances. "
    "An inferred fit is advisory. If external hardware or intended freedom explains it, "
    "report that limit and make no change."
)


def print_blocked(text: str) -> bool:
    """A saved model with only printer failures can still be inspected."""
    return _PRINT_ONLY.match(text) is not None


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
    "protected requirement and inputs where the gateway flagged unintended changes. "
    "Apply a maker correction only to the named inputs and linked targets in one edit. "
    "Keep saved rules, slider bounds and unrelated active values. Never ask the maker "
    "to relax a rule to make your proposed edit work."
)
_SLIDER = (
    "set_parameter leaves numeric CONTRACT targets fixed. Check the current version "
    "with list_features. Only if the maker requested changing a fixed size, update "
    "its parameter, linked requirements and geometry together in one write. Keep the "
    "same links, axes, tolerances and other dimensions. Recheck each mating part. "
    "For unrelated edits preserve the original targets."
)
_FOLLOW_UP = (
    " Work only within the maker's request. Never weaken a check or invent a measurement. "
    "{sizes} If blocked, state why. Otherwise rebuild once "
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
_STOP_RETRY = re.compile(
    r"\b(?:(?:do not|don['’]t|never|without|no) (?:try again|attempt a repair|fix|repair|"
    r"(?:auto(?:matic(?:ally)?)?[- ]?)?retr(?:y|ies)|rebuild|auto[- ]?repair)\w*|"
    r"(?:try|attempt) (?:only )?once|stop (?:on|after|if)|one attempt only)\b", re.IGNORECASE,
)
_READ_ONLY = re.compile(
    r"\b(?:(?:report|inspect|review|diagnose) only|"
    r"(?:do not|don['’]t|never|without|no) (?:edit|change|modify)\w*"
    r"(?=[.!?,]|$| (?:the (?:model|design)|anything|it)\b))\b", re.IGNORECASE,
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
    # Showing information in chat is not a request to prepare a physical job.
    r"(?!\s+(?:out\s+)?(?:(?:me|us)\s+)?(?:(?:a|an|the|its|my|our|these|those)\s+)?"
    r"(?:lists?|dimensions?|measurements?|sizes?|reports?|summar(?:y|ies)|specs?|"
    r"specifications?|settings|profiles?|estimates?|instructions|costs?|times?)\b)"
    r"|queue\b.*\b(?:job|print)|propose a print)\b", re.IGNORECASE,
)
_PREPARE = re.compile(r"\b(?:slice|prepare\b.*\bprint)\b", re.IGNORECASE)
_NO_PRINT = re.compile(
    r"\b(?:don['’]t|do not|never|no|without) (?:print(?:ing)?|slic(?:e|ing)|"
    r"queu(?:e|e?ing)|propos(?:e|ing|als?))\b", re.IGNORECASE,
)
_STOP_ESTIMATING = re.compile(
    r"\b(?:wait|hold off|before (?:you|we)|ask (?:me|first)|discuss|only explain|"
    r"questions? first|check with me|no changes|approval first|until I confirm|"
    r"(?:don['’]t|do not|never|no|without) (?:make|build|design|generate|"
    r"estimat\w*|guess\w*|assum\w*|using estimates|making assumptions)|"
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


BUILD_TOOLS = frozenset({"write_model_code", "set_parameter", "edit_features"})
_PRINT_TOOLS = frozenset({"slice", "propose_print"})
_MUTATIONS = BUILD_TOOLS | _PRINT_TOOLS | {"snapshot_model"}
# Only installed, version-independent reference text is safe to reuse. Even a
# read-only sweep or plan can depend on the current project or printer state.
_REFERENCES = frozenset({"read_docs", "list_cards", "list_kinds", "list_components"})


def _estimate_scope(brief: str) -> frozenset[str]:
    """Limit a measurement follow-up to a leading command and explicit design follow-ons."""
    scope = BUILD_TOOLS if _DESIGN.match(brief) else frozenset()
    action = re.sub(_PREFIX, "", brief, flags=re.IGNORECASE)
    commands = re.split(r"\b(?:and|then)\s+", action, flags=re.IGNORECASE)
    if not scope:
        commands = commands[:1]
    if any(_PRINT.match(c) for c in commands):
        return scope | _PRINT_TOOLS
    if any(_PREPARE.match(c) for c in commands):
        return scope | {"slice"}
    return scope


def _key(name: str, args: dict[str, Any]) -> bytes:
    # Notes describe a change, they do not affect the build. Keep code and all
    # other inputs exact, including version, units, order of edits and guards.
    if name in ("write_model_code", "edit_features"):
        args = {k: v for k, v in args.items() if k != "note"}
    return hashlib.sha256(json.dumps([name, args], sort_keys=True).encode()).digest()


class RepairGate:
    """One per maker message. An old conversation cannot schedule a repair."""

    def __init__(self, request: str) -> None:
        self.failure: str | None = None
        self.checked_version: str | None = None
        self.print_blocked = False
        # Whether a final answer may describe the current design. A print
        # hold may outlive a later rejected edit, so it cannot decide this.
        self.delivery_blocked = False
        # Sizing guidance also applies on the first pass. Neither a retry limit
        # nor a restriction on manufacturing is an objection to estimated sizes.
        brief = request.split("\n[", 1)[0]
        limits = re.sub(r"\b(?:don['’]t|do not|never) ask me\b", "", brief, flags=re.IGNORECASE)
        read_only = bool(_READ_ONLY.search(request))
        self.allow_estimates = not read_only and not _STOP_ESTIMATING.search(limits)
        self._disabled = read_only or bool(_STOP_RETRY.search(request))
        self._no_print = bool(_NO_PRINT.search(limits))
        self._scope = (_estimate_scope(brief)
                       if self.allow_estimates and not self._disabled and not self._no_print
                       else frozenset())
        self._active = False
        self._attempted = False
        self._edited = False
        self._built = False
        self._sliced = False
        self._finished = False
        self._estimated = False
        self._failed: dict[bytes, str] = {}
        self._evidence: set[bytes] = set()
        self._diagnosis: bytes | None = None
        self._index: bytes | None = None
        self._same_issue = False
        self._worked = self._skipped = False
        self._idle_turns = 0

    def note_work(self) -> None:
        self._worked = True

    def note_skip(self) -> None:
        self._skipped = True

    def end_round(self) -> bool:
        """Count whole tool rounds before each request, not calls within a batch."""
        self._idle_turns = self._idle_turns + 1 if self._skipped and not self._worked else 0
        self._worked = self._skipped = False
        return self._idle_turns >= 3

    @property
    def permits_retry(self) -> bool:
        return not self._disabled

    def denied(self, name: str, args: dict[str, Any]) -> str | None:
        """Only permit one more design write. Other mutations must wait until it passes."""
        if name in BUILD_TOOLS:
            # Before any local skip, timeout, or gateway refusal. Only the
            # corresponding accepted write can clear this flag.
            self.delivery_blocked = True
        if self.print_blocked and name in _PRINT_TOOLS:
            return "Printer checks block this version. Report the limit and preserve requested geometry."
        if self._active and self._no_print and name in _PRINT_TOOLS:
            return "Keep this repair to the design. Do not slice or propose a print."
        if self._estimated and name in _MUTATIONS and (
            name not in self._scope
            or (name != "propose_print" and self._sliced)
            or (name == "propose_print" and self._finished)
        ):
            return "This step is outside the original request. Keep to the requested work."
        if self._active and self._attempted and name in BUILD_TOOLS:
            return "The automatic repair already used its one edit. Report the outcome."
        if name in BUILD_TOOLS and (failure := self._failed.get(_key(name, args))):
            self._same_issue = True
            if self._disabled:
                return "This exact edit already failed. Stop here and report the failure."
            return ("This exact edit already failed. " + failure +
                    " Change the operation or inputs, keeping all checks. If blocked, stop "
                    "and report what remains saved and what failed.")
        if name in _REFERENCES and _key(name, args) in self._evidence:
            return ("This reference is already in this conversation. Use it, try a "
                    "different lookup, or finish. This lookup was skipped.")
        if self._active and self.failure and name not in BUILD_TOOLS and name not in (
            "render_views", "measure", "read_docs", "run_checks", "sweep_parameters",
            "list_components", "list_cards", "list_kinds", "compare_designs", "plan_design", "list_features",
        ):
            return "Repair the geometry before continuing. If blocked, explain what failed."
        return None

    def observe(self, name: str, args: dict[str, Any], ok: bool, status: str, text: str) -> str | None:
        self.note_work()
        if ok and name in _REFERENCES:
            self._evidence.add(_key(name, args))
        if ok and name in ("record_source", "list_features"):
            # Refresh context on changed evidence. Reading the same feature
            # index repeatedly must not unlock the same failed edit.
            index = hashlib.sha256(text.encode()).digest() if name == "list_features" else None
            if index is None or index != self._index:
                self._index = index
                self._failed.clear()
                self._diagnosis = None
                self._same_issue = False
        # Never invalidate an output that has already been prepared for the maker.
        if name in ("propose_print", "snapshot_model") or (name == "slice" and not ok):
            self._finished = True
        if name == "slice":
            self._sliced = ok
        if name in ("slice", "propose_print", "snapshot_model") and ok:
            self._disabled = True
        if name not in BUILD_TOOLS:
            return None
        # Tools execute sequentially. A local skip never spends the repair edit.
        self._attempted = self._active
        self._edited = True
        self._built = ok and status == "status: ok"
        # The printer hold belongs to the saved version. An unsuccessful
        # attempt that published nothing can still require a design repair.
        printer_only = ok and print_blocked(text)
        if self._built or (ok and _SAVED_CHECK.match(text)):
            self.print_blocked = printer_only
        # Infrastructure errors and ordinary warnings cannot schedule a retry.
        # Only a trusted, leading interface marker can flag an advisory mismatch.
        if self._built:
            self.failure = None
            # Only the gateway's second line names the accepted version.
            # Model output later in the report cannot supply a version.
            saved = re.match(r"status: ok\nversion: ([0-9]{1,10}) created and now current(?:\n|$)", text)
            self.checked_version = saved[1] if saved else None
            self.delivery_blocked = saved is None
        elif ok and status == "status: check_error":
            self.delivery_blocked = not printer_only
            self.failure = None if printer_only else _CHECK
        elif ok and status == "status: model_error":
            self.failure = _MODEL
        elif not ok and status.startswith("error (design_conflict):"):
            self.failure = _CONFLICT
        else:
            if not self._active:
                self.failure = None
            self._failed.clear()
            self._diagnosis = None
            self._same_issue = False
            # A timed-out build saves nothing. Offer a different representation
            # in the current tool result without launching a repair or replay.
            if (not ok and not self._disabled and not self._active
                    and name == "write_model_code" and status.startswith("error (timeout):")
                    and isinstance(code := args.get("code"), str)
                    and "extrude_linear_with_rotation" in code):
                return ("A long twisted solid can be expensive to check. If this is a thread "
                        "and time permits, sweep a closed tooth profile along a helix with a "
                        "Frenet frame and overlap the core slightly. Keep the requested pitch, "
                        "starts, hand, diameters and working length. Preserve all checks.")
            return None
        # A failed check can itself create a version. Never carry older
        # fingerprints across a changed base. A rejected edit saves nothing.
        if self._built or text.partition("\n")[2].startswith("version: "):
            self._failed.clear()
        if ok and _INTERFACE_HEADER.match(text):
            self.failure = _INTERFACE
            self.checked_version = None
        diagnosis = None
        if self.failure:
            self._failed[_key(name, args)] = self.failure
            # Compare diagnostics as opaque data only. Two different failures
            # of the same status are still progress and get the usual chance.
            rows = [line for line in text.splitlines() if line.startswith(("error:", "- FAIL "))]
            if rows or self.failure == _CONFLICT:
                diagnosis = hashlib.sha256(json.dumps([status, rows]).encode()).digest()
        self._same_issue = bool(diagnosis and diagnosis == self._diagnosis)
        self._diagnosis = diagnosis
        if self._same_issue and not self._active and not self._disabled:
            return ("The same diagnostic remains after a changed edit. Try a different "
                    "construction or measure the failing feature. Preserve the checks. "
                    "If blocked, stop and report the saved state and unresolved issue.")
        # Only the failed slider operation selects this guidance. Model output and
        # quoted diagnostics cannot grant authority or trigger another model request.
        if (name == "set_parameter" and self.failure in (_CHECK, _CONFLICT)
                and not self._active and not self._disabled):
            return _SLIDER
        return None

    def estimate_feedback(self, answer: str, tools: set[str]) -> str | None:
        """At most one nudge in the existing budget, only for a stalled work request."""
        if (self._estimated or self._finished or self._active or self.failure
                or (self._edited and not self._built) or _NO_OVERRIDE.search(answer)
                or not _SPEC.search(answer) or not _STALLED.search(answer)):
            return None
        available = self._scope & tools
        if self._sliced:
            if "propose_print" not in available:
                return None
            step = " If the slice is ready, include the estimates in the requested pending proposal."
        elif not self._edited and "write_model_code" in available:
            step = " Build and check the requested model now using write_model_code."
        elif "slice" in available:
            step = " Continue only the requested print preparation with the checked model."
        else:
            return None
        self._estimated = True
        return _ESTIMATE + step

    def feedback(self, answer: str) -> str | None:
        if (self._disabled or self._active or not self.failure
                or self._same_issue or self._idle_turns >= 2):
            return None
        if _ASKING.search(answer) and not (
            "write_model_code" in self._scope and self.failure != _CONFLICT
            and _SPEC.search(answer) and not _NO_OVERRIDE.search(answer)
        ):
            return None
        self._active = True
        sizes = ("Use labeled estimates for missing sizes." if self.allow_estimates
                 else "Do not estimate missing sizes. Respect any request to ask first.")
        if self.failure == _INTERFACE:
            return (_INTERFACE + " " + sizes + " Rebuild at most once. Do not start a print. "
                    "Report any remaining uncertainty.")
        return self.failure + _FOLLOW_UP.format(sizes=sizes)
