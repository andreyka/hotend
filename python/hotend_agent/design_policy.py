"""Guidance specific to a design turn. No model or geometry calls are made here."""

from __future__ import annotations

import re
from typing import Any

from .portability import SourceTarget

# Only these calls can precede an empty-response recovery. New tools opt in.
LOOKUPS = frozenset({"list_kinds", "list_components", "list_cards", "read_docs"})


def available_tools(specs: Any, target: SourceTarget | None) -> Any:
    """The export validator needs a full module. Don't advertise partial edits."""
    if not target or not isinstance(specs, list):
        return specs
    return [s for s in specs if not isinstance(s, dict) or s.get("name") != "edit_features"]


def design_checks(request: str) -> str:
    """Small, fixed guidance for interfaces the maker names. No source or tool
    output is interpolated. These hints grant no permissions to build or print.
    """
    terms = set(re.findall(r"[a-z]+", request[:16000].lower()))
    notes = []
    if terms & {"gear", "gears", "gearing", "gearbox", "gearboxes", "pinion", "sprocket"}:
        notes.append(
            'For meshing gears, read "spur train" or "bevel pair" before laying out the '
            'axes. Work from the requested input and output, including direction. Derive '
            'pitch and phase for each mesh. Use conjugate flanks with root clearance. '
            'Minimize lost motion without binding. Check shared face width, contact '
            'simulation and travel ripple. Trace the physical load path through each '
            'coupling. A shared axis or a motion declaration alone transfers no torque.')
    if terms & {"thread", "threaded", "threads", "screw", "screws", "nut", "bolt"}:
        notes.append(
            'For working threads read "threaded pair". Check lead, handedness, radial '
            'play, entry and engagement at both ends. Keep plain mounting holes plain.')
    if terms & {"hinge", "hinges", "latch", "lever", "joint", "linkage", "slider", "pivot"}:
        notes.append(
            'For moving joints identify the fixed side, what retains the moving side, '
            'how it assembles and the usable limits. Check intermediate travel and stops.')
    return " ".join(notes)


def brief(turns: int, seconds: int, target: SourceTarget | None, *, allow_estimates: bool,
          request: str = "") -> str:
    sizing = ("Estimate missing sizes and mounting sides, state them and keep them editable."
              if allow_estimates else
              "Do not estimate missing sizes or mounting sides. Respect any request to ask first.")
    # Permanent modeling and verification rules live in the system prompt.
    # Only the current request's limits and choices belong in the maker turn.
    text = (
        f"[Hotend: {seconds}s for this message. {turns} model requests maximum, including "
        f"tool follow-ups. Reserve time for checks. {sizing}]"
    )
    if checks := design_checks(request):
        text += f"\n[Hotend design checks. {checks}]"
    if target:
        text += (
            "\n[Hotend export: use write_model_code with a complete self-contained module. "
            "Partial feature edits are unavailable. Export restrictions take precedence over "
            "library recipes. Where a card or ctx helper is unavailable, model the actual "
            "interface with permitted geometry and declare independent checks. Keep nominal "
            "dimensions separate from any assumed fabrication allowances. "
            "Use read_docs with portable assembly, portable profile or portable shaft for "
            "standalone patterns. Follow the requested datum and pose. Avoid unrequested "
            "changes to functional surfaces. Verify built geometry against the original "
            "requirements before completing the design.]"
        )
    return text


class Progress:
    """Track real gateway calls separately from model requests and skipped tools."""

    def __init__(self) -> None:
        self.only_lookups = True
        self.requests = 0
        self.limit = 0
        self._nudged = False
        self._ending = False

    def attempted(self, name: str) -> None:
        # Mark before dispatch. A failed RPC does not prove absence of side effects.
        self.only_lookups &= name in LOOKUPS

    def reminder(self, name: str) -> str:
        if not self.limit:
            return ""
        left = self.limit - self.requests
        if 0 < left <= 2 and not self._ending:
            self._ending = True
            return (f"Hotend: {left} model request(s) left. Finish with the best verified "
                    "version. Report unfinished work and any failed checks.")
        if self.requests >= 2 and self.only_lookups and name in LOOKUPS and not self._nudged:
            self._nudged = True
            return ("Hotend: if the maker requested a build, use the information already "
                    "available to save a first working version before optional research.")
        return ""
