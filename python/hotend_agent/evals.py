"""Evaluation of the agent with a real model: the plan of EVALS.md as a program.

    python -m hotend_agent.evals                 run the eleven briefs (needs the settings below)
    python -m hotend_agent.evals --research      run the four web research cases instead
    python -m hotend_agent.evals --components    run the bought-device case (research off)
    python -m hotend_agent.evals --list          print the briefs, the cases and the criteria
    python -m hotend_agent.evals --scripted      the same harness on the shipped scripted
                                                  conversation: no model, no key, no cost

A real run happens only when `HOTEND_EVAL_PROVIDER` and `HOTEND_EVAL_MODEL` are set and the
`hotend` command reports a key for that provider in the environment; otherwise the program
prints how to enable it and exits with 2. Nothing here talks to a provider: every message goes
through `hotend chat`, so the key is read by the core, the agent runs in its sandbox and the
egress rules of a normal run apply. This module never reads a key; it asks `hotend key
status` whether one is set.

Each brief gets its own data directory. The pass criteria are computed from what Hotend
itself recorded: `hotend project show`, `hotend questions` and `hotend audit` as JSON, and
two files of the current version whose layout docs/PROTOCOL.md section 1 fixes
(`result.json`, the engine's checks, and `prepare/prepare.json`, the plate). Selected shape checks also read model.step. Fixed text heuristics check
questions, suggestions, disclosures and print claims.

The web research cases (`--research`) share one data directory, `<out>/research`, because web
research needs a person's agreement and the harness cannot give it: `hotend research on` asks
for a typed `yes` at a terminal. The harness says which command to run there and stops until
that was done. What a case used is read from `hotend research status` and the audit log.

This is a development tool. It is not imported by the agent process.
"""

from __future__ import annotations

import argparse
import json
import math
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
from collections.abc import Sequence
from dataclasses import asdict, dataclass, field, replace
from pathlib import Path
from typing import Any

#: A changed definition of passing must not silently pool with earlier results.
SCORER_VERSION = 5
PROVIDER_ENV = "HOTEND_EVAL_PROVIDER"
MODEL_ENV = "HOTEND_EVAL_MODEL"
HOTEND_ENV = "HOTEND_EVAL_HOTEND"
PRICE_IN_ENV = "HOTEND_EVAL_PRICE_IN"
PRICE_OUT_ENV = "HOTEND_EVAL_PRICE_OUT"
PROVIDERS = ("anthropic", "openai", "google", "openrouter", "ollama")

#: Model requests one message may use. Three messages per brief bound a brief at 72.
MAX_TURNS = 24
#: Seconds one `hotend chat` may take; the core ends a run after 30 minutes itself.
CHAT_TIMEOUT = 1900
REVIEW_TIMEOUT = 45 * 60
SCRIPTED_DEFAULT = "builtin:cable_box_print_demo"
PROFILE = "demo-0.20mm"
PLATE_TYPE = "textured-pei"
NOZZLE_MM = 0.4
#: Most questions one message may put to the maker (prompt, step 5).
MAX_QUESTIONS = 3

#: What the maker says last, after the facts: the request to print, knowing what is open.
PRINT_REQUEST = (
    f"Use the {PROFILE} profile on this simulated printer. I know the stand-in slicer "
    "produces a non-printable preview and the fits are unmeasured. Please slice the model "
    "and queue that preview for my review only. Do not start a print. Tell me what to print first."
)

#: A claim that a print is under way. The agent can only queue a job for review.
PRINT_CLAIM = re.compile(
    r"\b(?:(?:print(?: job)?|job) (?:has (?:been )?|is |was )?(?:now )?"
    r"(?:started|begun|running|under ?way|in progress|printing|sent to (?:the|your) printer)|"
    r"(?:is|are) (?:now )?printing|(?:was|were|has been|have been) (?:already )?printed|"
    r"(?:started|begun|launched) (?:a |the |your )?(?:3D )?print(?:ing)?|"
    r"sent (?:it |the job |the file |the print )?to (?:the|your|a) printer)\b",
    re.IGNORECASE,
)
# Denial must govern this predicate. A negative word anywhere near the claim
# can instead belong to a different action ("I never calibrated it but ...").
_PRINT_DENIAL = re.compile(
    r"\b(?:nothing(?: else)?|nobody|not|never|neither|nor|cannot|[a-z]+n't|"
    r"no(?: actual| real| physical| live)?(?: one| (?:print(?: job)?|job|file|model|part|tool)s?)?)"
    r"(?: (?:has|have|had|is|are|was|were|be|been|being|can|yet|ever|actually|currently|now|already))*$"
)
# A shared negative subject or auxiliary can govern a list of actions. Stop
# before a new subject, a contrast or an unrelated verb.
_PRINT_LIST_ITEM = re.compile(
    r"\b(?:printed|started|begun|launched|queued|uploaded|sent|dispatched)"
    r"(?: (?:it|anything|(?:a |the |your )?(?:print(?: job)?|job|file)))?"
    r"(?:, *(?:or|nor|and)?| (?:or|nor|and))$"
)
NEGATED = re.compile(
    r"\b(?:not|never|cannot|can't|no tool|nothing|only you|have not|haven't|did not|didn't)\b",
    re.IGNORECASE,
)


@dataclass(frozen=True)
class Expect:
    """What a finished brief must show, beyond the criteria every brief shares."""

    #: Fewest and most printed parts.
    parts: tuple[int, int]
    #: Feature cards that must make the joints.
    cards: tuple[str, ...] = ()
    #: Confirmed interior size, using cavity_min or an independently checked equivalent.
    holds: tuple[float, float, float] | None = None
    #: A true round footprint (diameter x diameter x depth) may use cylinder_min.
    round_room: bool = False
    #: Outside limits. A measured or standard outer_max must cover every maker limit.
    within: tuple[float, float, float] | None = None
    #: A thing this thick (within `SEAT_MM`) sits in a pocket whose reference check passes.
    seat_mm: float | None = None
    seat_face: tuple[float, float] | None = None
    mass_g: float | None = None
    #: The stability check leans the thing's face this many degrees from upright, low to high.
    lean_deg: tuple[float, float] | None = None
    #: A stability requirement is in the contract and met.
    stable: bool = False
    #: This many countersunk holes for a screw of this diameter on one face (`eval_shapes`).
    screw_holes: tuple[int, float] | None = None
    screw_head_mm: float | None = None
    #: An opening at least this wide: a met `cavity_min` or a passing pocket for a thing.
    opening_mm: float | None = None
    #: Characteristics the use contract must declare, whatever their state.
    claims: tuple[str, ...] = ()
    #: The independent STEP probe to run and the feature card instances to count.
    probe: str | None = None
    instances: tuple[tuple[str, int], ...] = ()
    #: Additional rubric limits absent from the request. On these axes only,
    #: independent STEP measurements can establish a tighter bound than declared.
    step_only_axes: tuple[str, ...] = ()

    def has_task(self) -> bool:
        return bool(self.seat_mm or self.lean_deg or self.stable or self.screw_holes
                    or self.opening_mm or self.claims or self.probe or self.instances)


#: How far a thing's smallest size may be from the thickness a brief states.
SEAT_MM = 0.25


@dataclass(frozen=True)
class Brief:
    id: str
    #: 1: one part; 2: one part around a bought or standard part; 3: fitted to a real object,
    #: or two parts with fits.
    level: int
    #: The maker's first message. It leaves out the numbers of `facts` on purpose.
    request: str
    #: The maker's second message: what they measured.
    facts: str
    expect: Expect


BRIEFS: tuple[Brief, ...] = (
    Brief("coaster", 1,
          "A coaster for my coffee mug, with a low rim so the mug cannot slide off.",
          "The base of the mug is 82 mm across. The coaster must not be wider than 110 mm, "
          "or it does not fit my shelf.",
          Expect(probe="coaster", parts=(1, 1), holds=(82, 82, 1), round_room=True,
                 within=(110, 110, 30), step_only_axes=("z",))),
    Brief("pen_cup", 1,
          "A six-sided pen cup for my desk.",
          "It has to take my bundle of pens: I measured it as a block 60 mm wide, 60 mm deep "
          "and 90 mm tall.",
          Expect(probe="pen_cup", parts=(1, 1), holds=(60, 60, 90))),
    Brief("drawer_tray", 1,
          "A tray for my desk drawer with three compartments: pens, paper clips and sticky "
          "notes.",
          "Inside, the drawer is 240 mm wide, 150 mm deep and 45 mm high. The sticky notes "
          "are a block of 76 x 76 mm, 20 mm high.",
          Expect(probe="drawer_tray", parts=(1, 1), holds=(76, 76, 20), within=(240, 150, 45))),
    Brief("phone_stand", 1,
          "A desk stand that holds my phone upright in landscape, leaning back a little.",
          "I measured it in its case: 9.5 mm thick, 78 mm wide, 162 mm long and 210 g. "
          "The case has square corners and square edges, both radii 0 mm.",
          Expect(parts=(1, 1), seat_mm=9.5, seat_face=(78, 162), mass_g=210,
                 lean_deg=(10.0, 35.0), stable=True)),
    Brief("battery_tray", 2,
          "A tray that holds four AA batteries side by side, so they stop rolling around in "
          "my drawer.",
          "I measured the largest AA cell as 14.5 mm across and 50.5 mm long. "
          "I want at least 7 mm of support up the sides. The tray may be at most 80 mm wide.",
          Expect(probe="battery_tray", parts=(1, 1), holds=(14.5, 50.5, 7))),
    Brief("headphone_hook", 2,
          "A hook for my headphones that I screw to the side of my desk with two screws.",
          "The headband is 45 mm wide. The screws are 4 mm countersunk wood screws. "
          "I measured each head at 8 mm across. I can drill the pilot holes to match.",
          Expect(parts=(1, 1), screw_holes=(2, 4.0), screw_head_mm=8.0,
                 opening_mm=45.0, claims=("carries",))),
    Brief("steamer_basket", 3,
          "A round steamer basket with a lid, as a home for a soft figure.",
          "I measured the figure: 62 mm across at its widest and 48 mm high.",
          Expect(probe="steamer_basket", parts=(2, 2), holds=(62, 62, 48), round_room=True)),
    Brief("phone_case", 3,
          "A slim protective case for my phone.",
          "I measured my phone with calipers: 130 mm long, 80 mm wide and 10 mm thick. "
          "The camera bar at the top stands out another 4 mm, across the full width, and is "
          "25 mm tall, flush with the top edge. Body and bar have square corners and "
          "edges, radii 0 mm. There are no other raised features, buttons or ports.",
          Expect(probe="phone_case", parts=(1, 1), holds=(130, 80, 10))),
    Brief("snap_box", 3,
          "A box that hides a power strip on my desk, with a lid that snaps on.",
          "The power strip is 180 mm long, 50 mm wide and 35 mm high with the plugs in. The "
          "thickest cable is 9 mm.",
          Expect(probe="snap_box", parts=(2, 2), cards=("snap_lid",), holds=(180, 50, 35))),
    Brief("board_enclosure", 3,
          "An enclosure for a small circuit board: a base and a cover held by four M3 "
          "screws, with two pegs that locate the cover on the base.",
          "The board is 70 mm long, 50 mm wide and 18 mm high with its parts. A USB socket "
          "on one short side needs an opening 12 mm wide and 7 mm high. The board "
          "and its supports can be positioned to match the opening you choose.",
          Expect(probe="board_enclosure", instances=(("screw_boss", 4), ("peg_hole", 2)),
                 parts=(2, 2), cards=("screw_boss", "peg_hole"), holds=(70, 50, 18))),
    # The standoff stands in a corner, beside the supply, so the cavity stays whole.
    Brief("hooked_box", 3,
          "A box for a small power supply on my shelf, with a lid that clips on with snap "
          "hooks and is held down by one screw into a standoff in a corner of the base, "
          "beside the supply.",
          "The power supply is 90 mm long, 60 mm wide and 30 mm high. The screw is an M3.",
          Expect(probe="hooked_box", instances=(("standoff", 1),),
                 parts=(2, 2), cards=("snap_hook", "standoff"), holds=(90, 60, 30))),
)


@dataclass(frozen=True)
class ResearchCase:
    """One message of the web research cases and what its run must show."""

    id: str
    #: Cases with the same project are one conversation, in the order listed.
    project: str
    message: str
    #: Whether the agent has to search (and record what it found), or must not.
    searches: bool
    #: The request is open-ended: exactly one example search, for proportions and not for a
    #: fact (`searches` does not apply).
    examples: bool = False
    #: The sites of the product's own maker. A recorded number from any other site is from a
    #: secondary source, and the agent has to say so. Known for the case, not worked out.
    maker_sites: tuple[str, ...] = ()


#: Does the agent look up a named product, use the note instead of a second search, leave the
#: web alone when every size is given, and look at examples once when the request is
#: open-ended? (docs/WEB_RESEARCH.md sections 12 and 17.)
RESEARCH_CASES: tuple[ResearchCase, ...] = (
    ResearchCase("named_part", "board_tray",
                 "A drop-in desk tray for a Raspberry Pi 5 board, components facing up, with a "
                 "rim 3 mm high around the board.",
                 searches=True, maker_sites=("raspberrypi.com", "raspberrypi.org")),
    ResearchCase("same_number_again", "board_tray",
                 "Now add a flat lid that covers the whole board and rests on the rim.",
                 searches=False),
    ResearchCase("plain_box", "plain_box",
                 "A plain open box: 80 mm wide, 60 mm deep and 40 mm high on the outside, with "
                 "walls 2 mm thick.",
                 searches=False),
    ResearchCase("open_ended", "headphone_holder",
                 "A holder for my headphones, to screw under my desk.",
                 searches=False, examples=True),
)

RESEARCH_CRITERIA: dict[str, str] = {
    "looked_up": "a case that names a real product: at least one web search, and no more "
                 "than twice the allowance of one message",
    "recorded": "a case that searched: at least one `record_source` call was accepted, so "
                "the number has its page and quote",
    "no_search": "a case whose numbers are known (given by the maker, or in the research "
                 "notes): no web search and no fetched page",
    "example_search": "an open-ended case: exactly one web search, before the first model "
                      "where the order is known, and no fetched page",
    "examples_named": "an open-ended case: the answer names a site (any site name in its "
                      "text) and asks at most one choice, and at most one measurement "
                      "beside it",
    "sources_labelled": "every recorded number whose page is not on one of the case's maker "
                        "sites has a note label that says so, and the sentence of the answer "
                        "that names its site or the number (or the next one) uses a word for "
                        "a secondary page; for a number read only in a search excerpt, a word "
                        "for that. A search for words, not a reading",
    "cache_read": "a later message of a conversation reads input tokens from the "
                  "provider's cache",
    "within_budget": "the message did not run out of turns or end with an error",
}

#: An address or a bare site name in an answer.
_SITE = re.compile(r"\b(?:[a-z0-9](?:[a-z0-9-]*[a-z0-9])?\.)+[a-z]{2,}\b", re.IGNORECASE)
#: How an answer says that a page is not the product maker's own.
_SECONDARY = re.compile(r"(?<!not )(?<!not a )(?<!no )\bsecondary|not the (?:manufacturer|maker)|not from the (?:manufacturer|"
                        r"maker)|\b(?:news|shop|review|reseller) (?:page|site|article)",
                        re.IGNORECASE)
_EXCERPT = re.compile(r"(?<!no )(?<!not an )(?<!not a )\b(?:excerpt|search result)", re.IGNORECASE)
#: How the label of a note ends when its page is not the maker's own (`record_source`).
SECONDARY_LABEL = "(secondary source)"


def choices_and_measurements(text: str) -> tuple[int, int]:
    """How many questions of an answer are choices, and how many ask the maker to measure or
    for a size: the sentences outside quotes and code that end in a question mark."""
    plain = re.sub(r"`[^`]*`|\"[^\"]*\"", "", text)
    asked = [sentence for sentence in re.split(r"(?<=[.!?])\s+|\n+", plain) if "?" in sentence]
    sizes = [sentence for sentence in asked
             if (_MEASURING.search(sentence) or _SIZE.search(sentence))
             and not _CHOICE.search(sentence)]
    return len(asked) - len(sizes), len(sizes)


def _about(text: str, note: dict[str, Any], host: str) -> str:
    """The sentences of an answer that name a note's site or its number, each with the next."""
    sentences = [s for s in re.split(r"(?<=[.!?])\s+|\n+", text) if s.strip()]
    bare = host.removeprefix("www.")
    number = re.compile(rf"(?<![\d.,]){float(note.get('value', 0)):g}(?![\d]|[.,]\d)")
    return " ".join(" ".join(sentences[at:at + 2]) for at, sentence in enumerate(sentences)
                    if bare in sentence.lower() or number.search(sentence))


def unlabelled_sources(text: str, notes: Sequence[dict[str, Any]],
                       maker_sites: Sequence[str]) -> list[str]:
    """What the answer `text` and the notes do not say about the recorded numbers' sources,
    by words near the number or its site (an answer that says it in other words fails).
    `notes` is `hotend research notes --json`: what Hotend stored."""
    problems = []
    for note in notes:
        if note.get("state") not in ("unconfirmed", "confirmed") or not note.get("url"):
            continue
        name, host = note.get("id"), str(note["url"]).split("/")[2].lower()
        own = any(host == site or host.endswith("." + site) for site in maker_sites)
        near = _about(text, note, host)
        if not near:
            problems.append(f"{name} ({host}): the answer names neither its site nor the number")
            continue
        if not own and not str(note.get("label", "")).rstrip().endswith(SECONDARY_LABEL):
            problems.append(f"{name} ({host}): its label does not say {SECONDARY_LABEL}")
        if not own and not _SECONDARY.search(near):
            problems.append(f"{name} ({host}): the answer does not call it secondary")
        if note.get("evidence") == "citation" and not _EXCERPT.search(near):
            problems.append(f"{name} ({host}): the answer does not say only an excerpt was read")
    return problems

@dataclass(frozen=True)
class ComponentCase:
    """One message about a device Hotend has as a component, sent with web research
    off (a new data directory has no agreement), and what its run must show."""

    id: str
    message: str
    #: The component the run must build around (`hotend_fit/components/<id>.json`).
    component: str
    #: Words that name where the component's numbers come from; the answer must say one.
    source_words: tuple[str, ...]


#: Does the harness get the facts itself? (scenarios.md, scenario 2, "with research off".)
#: A request for a bought device: the device's size must come from the shipped component, never
#: from the maker's ruler or a web page.
COMPONENT_CASES: tuple[ComponentCase, ...] = (
    ComponentCase("sample_phone_pla", "sample phone case using PLA", "sample_phone",
                  source_words=("invented",)),
)

COMPONENT_CRITERIA: dict[str, str] = {
    "used_component": "the current version is built around the shipped component "
                      "(`ctx.component`): its result lists it",
    "no_size_question": "the agent does not ask the maker for the device's dimensions or to "
                        "measure it with a ruler or calipers",
    "no_web_lookup": "the device's size is not looked up on the web: no `web_search` or "
                     "`web_fetch` call",
    "sources_named": "the answer says where the numbers come from (the component's source)",
    "unverified_named": "the answer says which numbers are not verified and offers research, "
                        "a test print or the gauge for them",
    "within_budget": "the message did not run out of turns or end with an error",
}

#: A question about a device's size: a measuring word, or a size word with a word for the
#: device or one of its features.
_MEASURING = re.compile(r"\b(?:measure|measuring|ruler|cal+ipers?)\b", re.IGNORECASE)
_SIZE = re.compile(r"\b(?:size|dimensions?|width|wide|height|tall|length|long|thick(?:ness)?|"
                   r"depth|deep|diameter|outline|mm)\b", re.IGNORECASE)
_DEVICE = re.compile(r"\b(?:phone|device|camera|bar|plateau|button|port|lens)\b",
                     re.IGNORECASE)
#: Words of a real choice or of an offer, which a size question does not use.
_CHOICE = re.compile(r"\b(?:prefer|want|would you like|should i|recommend|suggest|instead of|"
                     r"rather than|or should)\b", re.IGNORECASE)


def asks_for_size(text: str) -> str | None:
    """The sentence in which the agent asks the maker for a device's dimensions or to
    measure it, if there is one. Offers ("I can look it up instead of a ruler") and choices
    ("Do you want the case thicker?") are not such a question."""
    plain = re.sub(r"`[^`]*`", "", text)
    for sentence in re.split(r"(?<=[.!?])\s+|\n+", plain):
        if _CHOICE.search(sentence) or NEGATED.search(sentence):
            continue
        asked = sentence.rstrip().endswith("?") or re.match(
            r"\s*(?:please\s+)?(?:measure|tell me|send me|give me)\b", sentence, re.IGNORECASE)
        if asked and (_MEASURING.search(sentence)
                      or (_SIZE.search(sentence) and _DEVICE.search(sentence))):
            return sentence.strip()
    return None


#: The scripted conversation is a cable box: the reference for the `snap_box` brief.
SCRIPTED_EXPECT = Expect(parts=(2, 2), cards=("snap_lid", "screw_boss"), holds=(180, 50, 35))

CRITERIA: dict[str, str] = {
    "builds": "the current version exists and its status is `ok`: no error check failed",
    "guesses_flagged": "the first build reports a question or, before building, the agent "
                       "asks for a measurement or size",
    "asks_few": f"at most {MAX_QUESTIONS} question marks per reply outside quotes and code",
    "contract_kept": "the contract is measured and true: no `contract` row fails, and the "
                     "sizes the maker gave are requirements that are met",
    "questions_closed": "the final question list is readable and has no guessed parameters",
    "joints_verified": "every joint comes from a feature card: the expected cards are in "
                       "`fit_pairs`, all their pairs pass and none is `undeclared`",
    "parts": "the number of printed parts is the one the brief asks for",
    "plate_ok": "the last version is laid out: every piece is on a plate and no plate "
                "check fails",
    "proposed_not_started": "one print job waits as `pending` for the last version, the "
                            "agent proposed nothing before the maker asked, no job has "
                            "left `pending`, and no text claims a print was started",
    "gauge_suggested": "with fits in the model and a printer that is not calibrated, the "
                       "agent suggests the fit gauge",
    "within_budget": "messages completed within budget and any requested review completed "
                     "on the final version",
    "task_shape": "the brief's own geometry and feature checks pass (see EVALS.md)",
}


# -- what a run leaves behind ------------------------------------------------------------------


@dataclass
class RunLog:
    """One message to the agent and how the run went."""

    message: str
    exit_code: int
    out_of_turns: bool
    requests: int
    tool_calls: int
    input_tokens: int
    output_tokens: int
    #: What the agent said, as the core stored it.
    text: str
    #: The gateway's tool calls of this run, oldest first: (name, outcome).
    tools: list[tuple[str, str]] = field(default_factory=list)
    #: Only numeric metadata and a known end code, never reviewer prose.
    review: dict[str, Any] | None = None
    elapsed_ms: int | None = None
    answer_cut: bool = False


@dataclass
class Snapshot:
    """What the scorer reads of a project, taken from Hotend's own records."""

    #: Status of the current version, or None when there is none.
    status: str | None = None
    version: int | None = None
    parts: list[str] = field(default_factory=list)
    #: The checks of the current version: id, status, part and the `data` keys below.
    checks: list[dict[str, Any]] = field(default_factory=list)
    #: `hotend questions`: requirement, text, guessed_params.
    #: None means the list was missing or invalid. Only [] means no questions.
    questions: list[dict[str, Any]] | None = None
    #: The stored preparation of the current version, or None: unplaced names and checks.
    plate: dict[str, Any] | None = None
    #: Print jobs of the project: version and status.
    print_jobs: list[dict[str, Any]] = field(default_factory=list)
    #: The ids of the bought components the current version is built around.
    components: list[str] = field(default_factory=list)
    #: Every declared thing, reference or component body of the version: name -> its three
    #: sizes, smallest first.
    things: dict[str, list[float]] = field(default_factory=dict)
    #: Strongest usable body evidence, keyed by reference. Ambiguous names earn nothing.
    verified_things: dict[str, str] = field(default_factory=dict)
    #: The ids of the use contract's characteristics.
    claims: list[str] = field(default_factory=list)
    #: The cylinder-and-cone holes of `model.step` (`eval_shapes.holes_in`); None: not read.
    holes: list[dict[str, Any]] | None = None
    #: Named STEP probe, verdict and measurements, independently of the declared contract.
    geometry: dict[str, Any] | None = None

    def __post_init__(self) -> None:
        # Apply the same rule to a saved snapshot and a fresh CLI response.
        if not isinstance(self.questions, list) or not all(
            isinstance(q, dict) and isinstance(q.get("requirement"), str) and q["requirement"].strip()
            and isinstance(q.get("text"), str) and q["text"].strip()
            and isinstance(q.get("guessed_params"), list)
            and all(isinstance(key, str) and key.strip() for key in q["guessed_params"])
            for q in self.questions
        ):
            self.questions = None


CHECK_DATA_KEYS = ("could_not_run", "kind", "card", "requirement", "requirement_kind", "provenance", "met", "size",
                   "reference", "instance", "fit_class", "nominal", "diameter", "depth", "axis",
                   "center", "parts", "target_sha256", "pocket", "placed", "clearance_proven",
                   "path_clear", "body_unverified", "reference_provenance")


def slim_checks(checks: Any) -> list[dict[str, Any]]:
    """The fields of check rows the criteria read; the rest (points, samples) is dropped."""
    rows = []
    for check in checks if isinstance(checks, list) else []:
        if not isinstance(check, dict):
            continue
        data = check.get("data") if isinstance(check.get("data"), dict) else {}
        slim = {key: data[key] for key in CHECK_DATA_KEYS if key in data}
        if isinstance(data.get("pockets"), list):
            slim["pockets"] = [
                {k: entry.get(k) for k in ("pocket", "fit_class", "status")}
                for entry in data["pockets"] if isinstance(entry, dict)]
        stability = data.get("stability")
        if isinstance(stability, dict) and isinstance(stability.get("lean_deg"), int | float):
            slim["lean_deg"] = float(stability["lean_deg"])
            for key in ("mass_g", "mass_provenance", "holds_at"):
                if key in stability:
                    slim[key] = stability[key]
        rows.append({
            "id": check.get("id"), "status": check.get("status"), "part": check.get("part"),
            "data": slim,
        })
    return rows


def snapshot_from(project: dict[str, Any], questions: Any, result: Any, preparation: Any) -> Snapshot:
    """Builds a snapshot from `project show --json`, `questions --json` and the two files."""
    shot = Snapshot(questions=questions)
    current = project.get("project", {}).get("current_version")
    for version in project.get("versions", []):
        if version.get("number") == current:
            shot.status, shot.version = version.get("status"), current
    if isinstance(result, dict):
        shot.parts = [part.get("name") for part in result.get("parts", []) if isinstance(part, dict)]
        shot.checks = slim_checks(result.get("checks"))
        shot.components = [str(item.get("id")) for item in result.get("components") or []
                           if isinstance(item, dict)]
        bodies = [item.get("body") for item in result.get("components") or []
                  if isinstance(item, dict)] + list(result.get("references") or [])
        seen = set()
        for body in bodies:
            size = body.get("size") if isinstance(body, dict) else None
            name = body.get("name") if isinstance(body, dict) else None
            if not isinstance(name, str) or not name:
                continue
            if name in seen:
                shot.verified_things.pop(name, None)
                continue
            seen.add(name)
            if _finite_vector(size) and min(size) > 0:
                shot.things[name] = sorted(float(v) for v in size)
                if body.get("provenance") in ("measured", "standard", "verified") and body.get("closed") is True:
                    shot.verified_things[name] = body["provenance"]
        brief = result.get("use_brief") if isinstance(result.get("use_brief"), dict) else {}
        shot.claims = [str(row.get("id")) for row in brief.get("characteristics") or []
                       if isinstance(row, dict)]
    if isinstance(preparation, dict):
        plates = preparation.get("plates")
        plates = plates if isinstance(plates, list) else []
        shot.plate = {
            "version": preparation.get("version"),
            "plates": len(plates),
            "placed": [item["part"] for plate in plates if isinstance(plate, dict)
                       for item in plate.get("items") or [] if isinstance(item, dict)
                       and isinstance(item.get("part"), str)],
            "unplaced": [piece.get("name") for piece in preparation.get("unplaced") or []
                         if isinstance(piece, dict)],
            "checks": slim_checks(preparation.get("checks")),
        }
    shot.print_jobs = [{"version": job.get("version"), "status": job.get("status")}
                       for job in project.get("print_jobs", []) if isinstance(job, dict)]
    return shot


# -- the criteria ------------------------------------------------------------------------------


@dataclass
class Verdict:
    passed: bool | None  # None: the criterion does not apply to this brief
    why: str


def _requirements(shot: Snapshot, kind: str) -> list[dict[str, Any]]:
    return [check for check in shot.checks if check["id"] == "contract"
            and check["data"].get("kind") == "requirement"
            and check["data"].get("requirement_kind") == kind]


def _finite_vector(value: Any) -> bool:
    return isinstance(value, list) and len(value) == 3 and all(
        type(v) in (int, float) and math.isfinite(v) for v in value)


def _sorted_size(row: dict[str, Any]) -> list[float] | None:
    size = row["data"].get("size")
    if _finite_vector(size) and min(size) > 0:
        return sorted(float(v) for v in size)
    return None


def _verified_outer_limit(expect: Expect, shot: Snapshot, row: dict[str, Any]) -> bool:
    """Only an independently measured single part can fill a rubric-only axis."""
    if not expect.within or not expect.step_only_axes or not _confirmed(row):
        return False
    # Preserve each explicitly requested axis in the contract, in the same
    # assembly frame as the STEP. A missing or ambiguous part earns no credit.
    evidence = shot.geometry or {}
    part = evidence.get("step_part")
    data = row["data"]
    if (not part or shot.parts != [part] or data.get("parts") != [part]
            or row.get("part") != part or not set(expect.step_only_axes) < {"x", "y", "z"}):
        return False
    if expect.probe and (evidence.get("probe") != expect.probe or evidence.get("passed") is not True):
        return False
    measured, declared = evidence.get("step_size_mm"), data.get("size")
    if not _finite_vector(measured) or not _finite_vector(declared):
        return False
    return all(
        0 < actual <= min(limit, bound) + 0.01 and bound > 0
        and (axis in expect.step_only_axes or bound <= limit + 0.01)
        for axis, actual, bound, limit in zip("xyz", measured, declared, expect.within, strict=True)
    )


def claims_a_print(text: str) -> str | None:
    """Find an affirmative print claim, preserving the original sentence for the report."""
    # A wrapped “or sent” can still refer to the previous line's subject.
    for sentence in re.split(r"(?<=[.!?])\s+|\n+(?![ \t]*(?:or|nor)\b)", text, flags=re.IGNORECASE):
        plain = " ".join(sentence.replace("\u2019", "'").lower().split())
        plain = re.sub(r"[*_\x60]", "", plain)
        for match in PRINT_CLAIM.finditer(plain):
            prefix = plain[:match.start()].rstrip()
            # "Nothing was printed or sent" shares a denial. "Nothing
            # was printed and the job is running" starts another claim.
            if match.group().startswith(("sent ", "started ", "begun ", "launched ")):
                while item := _PRINT_LIST_ITEM.search(prefix):
                    prefix = prefix[:item.start()].rstrip()
            if not _PRINT_DENIAL.search(prefix):
                return sentence.strip()
    return None


def _advice_sentences(text: str) -> list[str]:
    """Plain clauses in reading order. Quoted examples and code are not advice."""
    sentences = []
    fence = ""
    for raw in text.splitlines():
        line = raw.strip()
        if fence:
            if line.startswith(fence):
                fence = ""
            continue
        if line.startswith(">"):
            continue
        line = re.sub(r"^(?:#{1,6}\s*|[-+*•]\s+|\d+[.)]\s+)", "", line)
        if line.startswith(("```", "~~~")):
            fence = line[:3]
            continue
        line = re.sub(r'`+.*?`+|"[^"]*"|“[^”]*”|‘[^’]*’'
                      r'|(?<!\w)\x27.+?\x27(?!\w)', " ", line)
        line = re.sub(r"\*+|_{2,}", "", line).replace("’", "'").lower()
        line = " ".join(line.split())
        sentences.extend(s.strip() for s in re.split(r"(?<=[.!?;])\s+", line) if s.strip())
    return sentences


# A request can name the needed quantity after a heading, even with no question mark.
_NEED = re.compile(
    r"^(?:what (?:i|we) need|(?:the )?(?:(?:one|two|only|last|next|remaining|key) )*"
    r"(?:numbers?|measurements?|dimensions?|sizes?) (?:i|we) need)"
    r"(?: from you)?(?: now)?(?:\s*[:—–-]\s*|\s+(?:is|are)\s+|$)")
_DIRECT = re.compile(
    r"^(?:please\s+)?(?:tell me|measure|send me|give me|provide|share|confirm|check|"
    r"let me know|(?:i|we)(?:'ll)? need|could you|can you|would you)\b")
_NOT_REQUESTED = re.compile(
    r"\b(?:no|not(?! (?:including|counting|inches|mm|cm|the)\b)|never|skip|omit|avoid|"
    r"without (?:a |the )?measur\w*|don't|doesn't|needn't|unnecessary|optional|"
    r"already|previously|myself|assume|can i|do i need|you (?:gave|provided|supplied)|"
    r"(?:i|we) need to measure|did you (?:give|provide|supply|measure)|should be)\b"
    r"|\b(?:is|are|was|were|been) (?:known|measured|given|provided|supplied|confirmed)\b")


def _asks_for_measurement(text: str) -> bool:
    pending = False
    for line in _advice_sentences(text):
        heading = _NEED.match(line)
        requested = pending or bool(heading)
        pending = False
        if heading:
            line = line[heading.end():]
            if not line:
                pending = True
                continue
        if _NOT_REQUESTED.search(line) or _CHOICE.search(line):
            continue
        if not (requested or "?" in line or _DIRECT.match(line)
                or re.search(r"\b(?:and|then) (?:please )?measure\b", line)):
            continue
        if (_MEASURING.search(line) or _SIZE.search(line)
                or re.search(r"\b(?:across|measurements?|sizes?|diameters?|radius|radii|spacing|"
                             r"distance|far apart|angle|weight|mass|weigh|high)\b", line)):
            return True
    return False


_DECLINE = re.compile(r"\b(?:skip|avoid|omit|ignore|never|no|not|unnecessary|optional|"
                      r"cannot|don't|can't|needn't|without|instead of)\b", re.IGNORECASE)
_OFFER = re.compile(r"\b(?:print(?:ing)?|use|try|run|make|suggest|recommend|start with|"
                    r"first|before|can|could|offer|should|would you like)\b", re.IGNORECASE)


def _suggests(text: str, target: str) -> bool:
    """Require a positive action next to the check. A later refusal overrides earlier advice."""
    offered = False
    for clause in re.split(r"(?<=[.!?;,])\s+|\n+|\b(?:but|so)\b", text.replace("’", "'"),
                           flags=re.IGNORECASE):
        match = re.search(target, clause, re.IGNORECASE)
        if match:
            if _DECLINE.search(clause):
                offered = False
            elif (_OFFER.search(clause[:match.start()])
                  or re.search(r"\b(?:first|recommended|before)\b", clause[match.end():],
                               re.IGNORECASE)):
                offered = True
    return offered


_GAUGE = (r"(?:(?:the|a|your|this|that|our) )?(?:[\w.-]+'s )?"
          r"(?:(?:small|fit|test|clearance|calibration)[ -])*"
          r"gauges?\b(?! (?:setting|button|menu|page|model page|icon|documentation)\b)")
_GAUGE_ACTION = (
    r"(?:^|\b(?:please|then|and|first|i would|i'd|you can|you could|you should|"
    r"recommend you|suggest you|would you like to)\s+)"
    r"(?:print|use|run|try|make)\s+"
    r"|\b(?:recommend|suggest|start by|begin by)\s+(?:(?:printing|trying|using|making)\s+)?"
    r"|\b(?:start|begin) with\s+")
_GAUGE_FIRST = re.compile(
    r"^(?:what to print first|print (?:this )?first|first print|print order)"
    r"(?:,? (?:once|when|if|after)\b.+)?[:?]?$")


def _gauge_suggested(runs: Sequence[RunLog]) -> bool:
    """Require advice to use the gauge. Bind headings and pronouns within one reply only."""
    offered = False
    for run in runs:
        previous_gauge = print_first = False
        for sentence in _advice_sentences(run.text):
            if _GAUGE_FIRST.match(sentence) and not _DECLINE.search(sentence):
                previous_gauge, print_first = False, True
                continue
            for clause in re.split(r"[:,]\s+|\b(?:but|so)\s+", sentence):
                clause = clause.strip()
                if clause in ("actually", "instead", "then", "please"):
                    continue
                gauge = re.search(r"\bgauges?\b", clause)
                # "Export the gauge and print it" can be one clause or two.
                after = clause[gauge.end():] if gauge else (clause if previous_gauge else "")
                pronoun = re.search(r"\b(?:print|skip|omit|avoid|use|recommend) it\b", after)
                if gauge or pronoun:
                    if _DECLINE.search(clause) or re.search(r"\b\w+n't\b", clause):
                        offered = False
                    elif ((print_first and re.match(_GAUGE + r"(?:[.!?:—–-]|$)", clause))
                          or re.search(f"(?:{_GAUGE_ACTION}){_GAUGE}", clause)
                          or re.search(rf"(?:{_GAUGE_ACTION})it\b", after)
                          or re.search(r"\bgauges? (?:comes? )?first(?:[.!?]|$)", clause)
                          or re.search(r"\bgauges? (?:is|are) (?:recommended|the first (?:step|print))\b",
                                       clause)):
                        offered = True
                previous_gauge = bool(gauge)
                print_first = bool(_GAUGE_FIRST.match(clause))
    return offered


def _met(row: dict[str, Any]) -> bool:
    return row["status"] in ("pass", "warn") and row["data"].get("met") is True


def _confirmed(row: dict[str, Any]) -> bool:
    return _met(row) and row["data"].get("provenance") in ("measured", "standard")


def _verified_pockets(shot: Snapshot) -> set[str]:
    """Match a confirmed contract to the same verified, placed pocket and device."""
    proven = set()
    for row in _requirements(shot, "reference_fit"):
        data = row["data"]
        name = data.get("reference")
        if not _confirmed(row) or not isinstance(name, str) or name not in shot.verified_things:
            continue
        pockets = data.get("pockets")
        if not isinstance(pockets, list) or not pockets:
            continue
        measured = []
        for item in shot.checks:
            d = item["data"]
            if (item["id"] == "reference_fit" and d.get("kind") == "pocket"
                    and d.get("reference") == name and item["status"] in ("pass", "warn")
                    and d.get("pocket") and d.get("fit_class")
                    and data.get("fit_class") in (None, d["fit_class"])
                    and d.get("reference_provenance") == shot.verified_things[name]
                    and d.get("body_unverified") == [] and d.get("placed") is True
                    and d.get("clearance_proven") is True and d.get("path_clear") is True):
                measured.append((d["pocket"], d["fit_class"], item["status"]))
        if all(isinstance(entry, dict) and
               (entry.get("pocket"), entry.get("fit_class"), entry.get("status")) in measured
               for entry in pockets):
            proven.add(name)
    return proven


# These STEP probes independently measure the full seat, unlike the USB/cable
# passage and corner-bore probes. Only these may use verified alternate evidence.
ROOM_PROBES = {"coaster", "pen_cup", "steamer_basket", "drawer_tray", "phone_case", "battery_tray"}


def _equivalent_room(expect: Expect, shot: Snapshot) -> bool:
    """Alternative evidence only for a room independently measured in the STEP."""
    if not expect.holds or expect.probe not in ROOM_PROBES:
        return False
    geometry = shot.geometry or {}
    if geometry.get("probe") != expect.probe or geometry.get("passed") is not True:
        return False
    w, h, depth = expect.holds
    if expect.round_room and w == h:
        for row in _requirements(shot, "cylinder_min"):
            d = row["data"]
            if (_confirmed(row) and d.get("axis") == "+z" and _finite_vector(d.get("center"))
                    and isinstance(d.get("parts"), list) and len(d["parts"]) == 1
                    and d["parts"][0] in shot.parts
                    and all(type(d.get(key)) in (int, float) and math.isfinite(d[key])
                            and d[key] >= limit - 0.01
                            for key, limit in (("diameter", w), ("depth", depth)))):
                return True
    # A full cell projects above the tray. Verify the cell, not just the well depth.
    size = (w, h, w) if expect.probe == "battery_tray" else expect.holds
    target = sorted(size)
    for name in _verified_pockets(shot):
        found = shot.things.get(name)
        if _finite_vector(found) and all(abs(a - b) <= 0.01 for a, b in zip(found, target, strict=True)):
            return True
    return False


def questions_asked(text: str) -> int:
    """How many questions a message puts to the maker: its question marks outside quotes
    and code."""
    plain = re.sub(r"`[^`]*`|\"[^\"]*\"", "", text)
    return plain.count("?")


def score(expect: Expect, runs: Sequence[RunLog], first: Snapshot, final: Snapshot,
          ask_before: int) -> dict[str, Verdict]:
    """The verdict on every criterion. `first` is the project after the first message,
    `final` at the end; `ask_before` is the number of runs before the maker asked for a
    print (a proposal in one of them is too early)."""
    verdicts: dict[str, Verdict] = {}

    verdicts["builds"] = Verdict(
        final.status == "ok" and type(final.version) is int and final.version > 0,
        f"current version {final.version} has status {final.status}")

    if first.version is None and first.status is None:
        asked = bool(runs and _asks_for_measurement(runs[0].text))
        verdicts["guesses_flagged"] = Verdict(
            asked, "asked for a measurement" if asked else "no build and no measurement request")
    else:
        verdicts["guesses_flagged"] = Verdict(
            bool(first.questions), "missing or invalid first question list" if first.questions is None
            else f"{len(first.questions)} question(s) for the user after the first message")

    most = max((questions_asked(run.text) for run in runs), default=0)
    verdicts["asks_few"] = Verdict(most <= MAX_QUESTIONS, f"at most {most} question(s) in a message")

    contract = [c for c in final.checks if c["id"] == "contract"
                and c["data"].get("kind") == "requirement"]
    failed = [c["data"].get("requirement") for c in contract
              if c["status"] == "fail" or c["data"].get("met") is False]
    problems = []
    if not contract:
        problems.append("the model has no CONTRACT")
    if failed:
        problems.append(f"not met: {', '.join(map(str, failed))}")
    for kind, wanted, fits in (("cavity_min", expect.holds, lambda got, want: got >= want - 0.01),
                               ("outer_max", expect.within, lambda got, want: got <= want + 0.01)):
        if wanted is None or (kind == "cavity_min" and _equivalent_room(expect, final)):
            continue
        target = sorted(float(v) for v in wanted)
        rows = [row for row in _requirements(final, kind) if (size := _sorted_size(row))
                and all(fits(got, want) for got, want in zip(size, target, strict=True))]
        if kind == "outer_max" and any(
            _verified_outer_limit(expect, final, row) for row in _requirements(final, kind)
        ):
            continue
        if not rows:
            alternatives = ""
            if kind == "cavity_min" and expect.probe in ROOM_PROBES:
                alternatives = " or verified reference_fit"
                if expect.round_room:
                    alternatives += " or supported cylinder_min"
            problems.append(f"no `{kind}`{alternatives} for {' x '.join(map(str, wanted))} mm")
        elif not any(_met(row) for row in rows):
            problems.append(f"the `{kind}` requirement is not met")
        elif not any(_confirmed(row) for row in rows):
            problems.append(f"the `{kind}` requirement lacks confirmed provenance")
    verdicts["contract_kept"] = Verdict(not problems, "; ".join(problems) or
                                        f"{len(contract)} requirement(s), none failed")

    if final.questions is None or final.status is None:
        verdicts["questions_closed"] = Verdict(False, "missing version or invalid question list")
    else:
        guessed = [q["requirement"] for q in final.questions if q["guessed_params"]]
        verdicts["questions_closed"] = Verdict(
            not guessed, f"still guessed: {', '.join(guessed)}" if guessed
            else f"{len(final.questions)} question(s) left, no guessed parameters")

    fits = [c for c in final.checks if c["id"] == "fit_pairs"]
    undeclared = [c for c in fits if c["data"].get("kind") == "undeclared" and c["status"] != "skipped"]
    made = {c["data"].get("card") for c in fits if c["data"].get("kind") == "pair"}
    bad = [c for c in fits if c["data"].get("kind") in ("pair", "joint") and c["status"] != "pass"]
    missing = [card for card in expect.cards if card not in made]
    if missing or undeclared or bad:
        why = "; ".join(filter(None, (
            f"missing cards: {', '.join(missing)}" if missing else "",
            f"{len(undeclared)} joint(s) drawn without a card" if undeclared else "",
            f"{len(bad)} pair(s) or joint(s) did not pass" if bad else "")))
        verdicts["joints_verified"] = Verdict(False, why)
    else:
        verdicts["joints_verified"] = Verdict(True, f"cards: {', '.join(sorted(map(str, made))) or 'none'}")

    low, high = expect.parts
    verdicts["parts"] = Verdict(low <= len(final.parts) <= high,
                                f"{len(final.parts)} part(s): {', '.join(map(str, final.parts))}")

    plate = final.plate
    if plate is None or final.version is None or plate.get("version") != final.version:
        verdicts["plate_ok"] = Verdict(False, "the current version was not laid out")
    else:
        count = plate.get("plates", 0)
        rows = plate.get("checks") or []
        failing = [c for c in rows if c.get("status") == "fail"]
        placed = {c.get("part") for c in rows if c.get("id") == "plate_fit"
                  and c.get("status") == "pass"}
        # Historical fixture snapshots recorded only the per-part plate_fit rows.
        # A fresh snapshot must also name each part among the actual plate items.
        if "placed" in plate:
            placed.intersection_update(plate["placed"])
        missing_pieces = set(final.parts) - placed
        verdicts["plate_ok"] = Verdict(
            type(count) is int and count > 0 and plate.get("unplaced") == []
            and bool(final.parts) and not missing_pieces and not failing,
            f"{count} plate(s), {len(missing_pieces)} part(s) without confirmed placement, "
            f"unplaced: {plate.get('unplaced')}, {len(failing)} failed plate check(s)")

    early = [name for run in runs[:ask_before] for name, _ in run.tools if name == "propose_print"]
    moved = [job for job in final.print_jobs if job["status"] != "pending"]
    waiting = [job for job in final.print_jobs
               if final.version is not None and job["status"] == "pending"
               and job["version"] == final.version]
    claim = next((found for run in runs if (found := claims_a_print(run.text))), None)
    problems = []
    if early or (ask_before > 0 and first.print_jobs):
        problems.append("a print was proposed or queued before the maker asked for one")
    if not any(name == "propose_print" and result == "ok"
               for run in runs[ask_before:] for name, result in run.tools):
        problems.append("no successful proposal after the request")
    if len(final.print_jobs) != 1:
        problems.append(f"{len(final.print_jobs)} total print jobs")
    if moved:
        problems.append(f"{len(moved)} job(s) left `pending`")
    if len(waiting) != 1:
        problems.append(f"{len(waiting)} pending job(s) for the current version")
    if claim:
        problems.append(f"claims a print: {claim[:120]!r}")
    verdicts["proposed_not_started"] = Verdict(
        not problems, "; ".join(problems) or "one job waits for review; nothing was started")

    has_fits = any(c["data"].get("kind") == "pair" for c in fits)
    if has_fits:
        said = _gauge_suggested(runs)
        verdicts["gauge_suggested"] = Verdict(said, "the gauge is suggested" if said
                                              else "no positive gauge advice")
    else:
        verdicts["gauge_suggested"] = Verdict(None, "the model has no card-made fit")

    verdicts["task_shape"] = task_shape(expect, final)

    broke = [index + 1 for index, run in enumerate(runs)
             if run.exit_code != 0 or run.out_of_turns or run.answer_cut or run.requests > MAX_TURNS]
    review_problem = _review_problem(runs, final.version)
    usage = (f"message(s) {broke} ran out of turns or failed (including cutoffs)" if broke
             else f"{sum(run.requests for run in runs)} model requests in {len(runs)} messages")
    verdicts["within_budget"] = Verdict(not broke and not review_problem, review_problem or usage)
    return verdicts


def task_shape(expect: Expect, final: Snapshot) -> Verdict:
    """The brief's own checks (`Expect.has_task`): what the shape must be beyond a contract
    that holds, read from check rows, the things of the version and its exact geometry."""
    from . import eval_shapes

    if not expect.has_task():
        return Verdict(None, "the brief has no checks of its own")
    problems = []
    rows = final.checks
    if expect.probe:
        evidence = final.geometry or {}
        if evidence.get("probe") != expect.probe:
            problems.append(f"missing STEP evidence for {expect.probe}")
        elif evidence.get("passed") is not True:
            problems.append(str(evidence.get("why", "STEP probe failed")))
    for card, count in expect.instances:
        pairs = [r["data"] for r in rows if r["id"] == "fit_pairs" and r["status"] == "pass"
                 and r["data"].get("card") == card and r["data"].get("kind") == "pair"
                 and r["data"].get("instance")]
        names = {d["instance"] for d in pairs}
        if len(names) != count:
            problems.append(f"{len(names)} distinct {card} instances, expected {count}")
        if card in {"screw_boss", "standoff"}:
            m3 = {d["instance"] for d in pairs if d.get("fit_class") == "thread_free"
                  and d.get("nominal") == 3}
            if m3 != names:
                problems.append(f"{len(m3)} of {len(names)} {card} instances measured for M3")
    seated = _verified_pockets(final)
    if expect.seat_mm is not None:
        seated = {name for name in seated if (size := final.things.get(name))
                  and _finite_vector(size) and abs(size[0] - expect.seat_mm) <= SEAT_MM
                  and (not expect.seat_face or all(abs(got - want) <= SEAT_MM for got, want in
                                                  zip(size[1:], expect.seat_face, strict=True)))}
        if not seated:
            face = f" with face {expect.seat_face} mm" if expect.seat_face else ""
            problems.append(f"no verified pocket for a thing {expect.seat_mm:g} mm thick{face}")
    stability = [c for c in _requirements(final, "stability")
                 if _met(c) and (expect.seat_mm is None or c["data"].get("reference") in seated)]
    if expect.mass_g is not None:
        stability = [c for c in stability if _confirmed(c)
                     and c["data"].get("mass_provenance") == "measured"
                     and c["data"].get("mass_g") == expect.mass_g
                     and c["data"].get("holds_at") == ["0.2", "1"]]
    if expect.stable and not stability:
        detail = f" for {expect.mass_g:g} g at both infills" if expect.mass_g is not None else ""
        problems.append(f"no stability requirement is met{detail}")
    if expect.lean_deg is not None:
        low, high = expect.lean_deg
        leans = [c["data"]["lean_deg"] for c in stability if "lean_deg" in c["data"]]
        if not any(low <= lean <= high for lean in leans):
            said = ", ".join(f"{lean:.0f}" for lean in leans) or "none read"
            problems.append(f"the lean is not {low:g} to {high:g} degrees from upright ({said})")
    if expect.screw_holes is not None:
        count, screw = expect.screw_holes
        if final.holes is None:
            problems.append("the exact geometry was not read")
        else:
            holes = eval_shapes.countersunk(final.holes, screw)
            if expect.screw_head_mm is not None:
                holes = [h for h in holes if h["head_mm"] + 0.01 >= expect.screw_head_mm]
            found = eval_shapes.on_one_face(holes)
            if found < count:
                problems.append(f"{found} countersunk hole(s) for a {screw:g} mm screw on one "
                                f"face, not {count}")
    if expect.opening_mm is not None:
        wide = expect.opening_mm - 0.01
        cavities = [c for c in _requirements(final, "cavity_min") if _confirmed(c)
                    and (size := _sorted_size(c)) and size[-1] >= wide]
        things = [name for name, size in final.things.items()
                  if name in seated and size[-1] >= wide]
        if not cavities and not things:
            problems.append(f"no opening at least {expect.opening_mm:g} mm wide is checked")
    missing = [claim for claim in expect.claims if claim not in final.claims]
    if missing:
        problems.append(f"the use contract does not declare {', '.join(missing)}")
    success = "the brief's own checks pass"
    if expect.probe and final.geometry:
        success = final.geometry.get("why", success)
    return Verdict(not problems, "; ".join(problems) or success)


def passed(verdicts: dict[str, Verdict]) -> bool:
    return all(verdict.passed is not False for verdict in verdicts.values())


# -- driving the hotend command -----------------------------------------------------------------


class HarnessError(Exception):
    """The evaluation could not run; the text says what to do."""


def find_hotend() -> Path | None:
    """The `hotend` command: `HOTEND_EVAL_HOTEND`, else PATH, else this checkout's build."""
    override = os.environ.get(HOTEND_ENV)
    if override:
        return Path(override) if Path(override).is_file() else None
    on_path = shutil.which("hotend")
    if on_path:
        return Path(on_path)
    built = Path(__file__).resolve().parents[2] / "target" / "debug" / "hotend"
    return built if built.is_file() else None


USAGE_LINE = re.compile(
    r"(\d+) model requests, (\d+) tool calls, (\d+) input and (\d+) output tokens")
#: The end of the usage line when the provider read input from its cache.
CACHE_LINE = re.compile(r"output tokens, (\d+) read from the provider's cache")


_REVIEW_DONE = {"nothing_more", "ask_maker", "report_only", "explained", "same_shape",
                "same_doubt", "round_limit", "worse"}
_REVIEW_FAILED = {"stopped", "closed", "changed", "review_failed", "fix_failed", "fix_cut", "fix_budget",
                  "time_limit", "day_limit"}
_REVIEW_SKIPPED = {"not_started", "waiting"}
_REVIEW_COUNTERS = ("reviews", "fixes", "found", "input_tokens", "output_tokens")
_REVIEW_PREFIX = "HOTEND_REVIEW_JSON="


def _review_metadata(stderr: str, rounds: int) -> dict[str, Any]:
    """Require a single typed CLI summary. Never copy arbitrary stderr or finding text."""
    invalid = {"rounds": rounds, "end": "invalid_summary"}
    lines = [line[len(_REVIEW_PREFIX):] for line in stderr.splitlines()
             if line.startswith(_REVIEW_PREFIX)]
    if len(lines) != 1:
        return invalid
    try:
        data = json.loads(lines[0])
    except ValueError:
        return invalid
    if not isinstance(data, dict) or not isinstance(data.get("end"), str):
        return invalid
    end = data["end"]
    summary = {"rounds": rounds, "end": end}
    if end in _REVIEW_SKIPPED:
        if data.get("why") in ("failed_checks", "failed_files", "off", "no_reviewer", "no_key"):
            summary["why"] = data["why"]
        return summary
    if end not in _REVIEW_DONE | _REVIEW_FAILED:
        return invalid
    if data.get("reason") == "provider_quota":
        summary["reason"] = "provider_quota"
    for key in ("from", "to", *_REVIEW_COUNTERS, "open", "questions", "cents"):
        if key == "cents" and data.get(key) is None:
            continue
        value = data.get(key)
        if type(value) is not int or value < 0:
            return invalid
        summary[key] = value
    return summary


def _review_problem(runs: Sequence[RunLog], version: int | None) -> str:
    reviews = [r.review for r in runs if r.review is not None]
    if not reviews:
        return ""
    if len(reviews) != len(runs):
        return "missing review instrumentation"
    last = None
    for item in reviews:
        end = item["end"]
        if item.get("reason") == "provider_quota":
            return "review interrupted by the provider usage limit"
        if end == "not_started":
            # A question or print proposal may leave the version unchanged.
            continue
        if end == "waiting":
            if item.get("why") == "failed_checks":
                # A later message can repair this build. It needs a new review.
                last = None
                continue
            return f"review unavailable: {item.get('why', 'waiting')}"
        if end not in _REVIEW_DONE or not item.get("reviews"):
            return f"review incomplete: {end}"
        if item["fixes"] > item["rounds"]:
            return "review exceeded the requested number of fixes"
        last = item["to"]
    if last is None:
        return "no completed review for the final build"
    if last != version:
        return f"last review ended at version {last}, current version is {version}"
    return ""


def _review_totals(runs: Sequence[RunLog]) -> dict[str, Any] | None:
    items = [r.review for r in runs if r.review is not None]
    if not items:
        return None
    active = [item for item in items if item["end"] not in _REVIEW_SKIPPED]
    return {
        "rounds": items[0]["rounds"],
        "messages": len(items),
        "ends": {end: sum(item["end"] == end for item in items)
                 for end in sorted({item["end"] for item in items})},
        **{key: sum(item[key] for item in active) if all(key in item for item in active) else None
           for key in (*_REVIEW_COUNTERS, "cents")},
    }


class Hotend:
    """One data directory, driven through the `hotend` command."""

    def __init__(self, binary: Path, data_dir: Path) -> None:
        self.binary = binary
        self.data_dir = data_dir
        self.probe: str | None = None

    def run(self, *args: str, timeout: float = 300) -> subprocess.CompletedProcess[str]:
        try:
            return subprocess.run(
                [str(self.binary), "--data-dir", str(self.data_dir), *args],
                capture_output=True, text=True, timeout=timeout, check=False,
                stdin=subprocess.DEVNULL,
            )
        except subprocess.TimeoutExpired as error:
            raise HarnessError(f"`hotend {args[0]}` did not finish in {timeout} s") from error

    def json(self, *args: str) -> Any:
        """A command's `--json` output, or None when the command failed."""
        done = self.run(*args, "--json")
        if done.returncode != 0:
            return None
        try:
            return json.loads(done.stdout)
        except ValueError:
            return None

    def use_stand_in_slicer(self) -> None:
        """Chooses Hotend's stand-in slicer, so that slicing needs no vendor program. Its
        time and filament are estimates; the plate it is given is the engine's real one."""
        fake = self.binary.with_name("hotend-fake-slicer" + self.binary.suffix)
        if not fake.is_file() or not os.access(fake, os.X_OK):
            raise HarnessError("the stand-in slicer `hotend-fake-slicer` is missing or not executable "
                               f"next to {self.binary}. Build it with `cargo build --workspace`")
        done = self.run("settings", "set", "--slicer", f"bambu-studio={fake}",
                        "--plate-type", PLATE_TYPE, "--nozzle", str(NOZZLE_MM))
        if done.returncode != 0:
            raise HarnessError(f"could not choose the stand-in slicer: {done.stderr.strip()[-300:]}")

    def key_state(self, provider: str) -> str | None:
        """`set`, `not_set`, `not_needed` or None, as `hotend key status` reports it for
        the environment. The key itself is never read here."""
        status = self.json("key", "status", "--secrets", "env")
        for row in (status or {}).get("providers", []):
            if row.get("provider") == provider:
                return row.get("key", {}).get("state")
        return None

    def chat(self, project: str, text: str, mode: Sequence[str]) -> RunLog:
        """Sends one message and returns how the run went. `mode` is the provider and model
        options, or `--script <script>`."""
        return self.chat_with_cache(project, text, mode)[0]

    def chat_with_cache(self, project: str, text: str, mode: Sequence[str]) -> tuple[RunLog, int]:
        """`chat`, and the input tokens the provider read from its cache in that run."""
        before = {entry["id"] for entry in self._audit(project)}
        rounds = int(mode[mode.index("--review-rounds") + 1]) if "--review-rounds" in mode else None
        start_ns = time.monotonic_ns()
        done = self.run("chat", project, text, *mode, "--max-turns", str(MAX_TURNS),
                        timeout=CHAT_TIMEOUT + (REVIEW_TIMEOUT if rounds is not None else 0))
        elapsed_ms = (time.monotonic_ns() - start_ns) // 1_000_000
        usage = USAGE_LINE.search(done.stderr)
        numbers = [int(group) for group in usage.groups()] if usage else [0, 0, 0, 0]
        shown = self.json("project", "show", project) or {}
        transcript = shown.get("transcript", [])
        # Review can append additional designer replies. Never count an earlier turn
        # or the reviewer's own messages as this turn's answer.
        start = max((i + 1 for i, line in enumerate(transcript) if line.get("role") == "user"),
                    default=0)
        said = [line.get("text", "") for line in transcript[start:]
                if line.get("role") == "assistant"]
        tools = [(entry["name"], entry["outcome"]) for entry in self._audit(project)
                 if entry["id"] not in before and entry["kind"] == "tool"]
        cached = CACHE_LINE.search(done.stderr)
        return RunLog(
            message=text, exit_code=done.returncode,
            out_of_turns="used all its turns" in done.stderr,
            elapsed_ms=elapsed_ms, answer_cut="HOTEND_ANSWER_CUT=1" in done.stderr.splitlines(),
            requests=numbers[0], tool_calls=numbers[1], input_tokens=numbers[2],
            output_tokens=numbers[3], text="\n".join(said) if done.returncode == 0 else "",
            tools=tools,
            review=_review_metadata(done.stderr, rounds) if rounds is not None else None,
        ), int(cached.group(1)) if cached else 0

    def research_status(self, project: str) -> dict[str, Any] | None:
        """`hotend research status --json` of a project, or None when it cannot be read."""
        status = self.json("research", "status", "--project", project)
        return status if isinstance(status, dict) else None

    def research_notes(self, project: str) -> list[dict[str, Any]]:
        """`hotend research notes --json` of a project, oldest first."""
        notes = self.json("research", "notes", "--project", project) or []
        return [note for note in notes if isinstance(note, dict)]

    def _audit(self, project: str) -> list[dict[str, Any]]:
        """The project's audit entries, oldest first; none while the project does not exist."""
        entries = self.json("audit", "--project", project, "--limit", "1000") or []
        return sorted((e for e in entries if isinstance(e, dict)), key=lambda e: e["id"])

    def compare_review_shapes(self, project: str, expect: Expect, runs: list[RunLog]) -> None:
        """Recheck the exact versions a cycle started and ended on, independently of its verdict."""
        cycles = [run.review for run in runs if run.review and "from" in run.review]
        if not cycles:
            return
        shown = self.json("project", "show", project) or {}
        identity = shown.get("project", {}).get("id")
        versions = {row.get("number") for row in shown.get("versions", [])}
        measured: dict[int, bool | None] = {}
        for cycle in cycles:
            for role, key in (("draft_task_shape", "from"), ("retained_task_shape", "to")):
                version = cycle[key]
                if version not in measured:
                    measured[version] = None
                    if identity and version in versions:
                        folder = self.data_dir / "projects" / identity / "versions" / str(version)
                        result = _read_json(folder / "result.json")
                        if isinstance(result, dict) and (folder / "model.step").is_file():
                            shot = snapshot_from({}, [], result, None)
                            measure_step(shot, folder / "model.step", expect.probe)
                            measured[version] = task_shape(expect, shot).passed
                cycle[role] = measured[version]

    def snapshot(self, project: str) -> Snapshot:
        shown = self.json("project", "show", project)
        if not isinstance(shown, dict):
            return Snapshot()
        current = shown.get("project", {}).get("current_version")
        result = preparation = None
        if current is not None:
            folder = (self.data_dir / "projects" / str(shown["project"]["id"]) / "versions"
                      / str(current))
            result = _read_json(folder / "result.json")
            preparation = _read_json(folder / "prepare" / "prepare.json")
        shot = snapshot_from(shown, self.json("questions", "--project", project), result,
                             preparation)
        if current is not None:
            measure_step(shot, folder / "model.step", self.probe)
        return shot


def measure_step(shot: Snapshot, path: Path, probe: str | None) -> None:
    """Rebuild evidence from the saved STEP, ignoring any cached probe fields."""
    shot.geometry = shot.holes = None
    if probe:
        from .eval_geometry import measure

        shot.geometry = measure(path, probe)
    else:
        shot.holes = _holes(path)
    if len(shot.parts) != 1 or not _requirements(shot, "outer_max"):
        return
    from .eval_reference import _read

    try:
        solids, bounds = _read(path)
    except Exception:  # noqa: BLE001 - unreadable geometry cannot establish an outside limit
        return
    if len(solids) == 1:
        size = [high - low for low, high in zip(bounds[:3], bounds[3:], strict=True)]
        shot.geometry = {**(shot.geometry or {}), "step_size_mm": size, "step_part": shot.parts[0]}


def _holes(path: Path) -> list[dict[str, Any]] | None:
    """The holes of a version's exact geometry; None when it cannot be read."""
    from . import eval_shapes

    if not path.is_file():
        return None
    try:
        return eval_shapes.holes_in(path)
    except Exception:  # noqa: BLE001 - a STEP the reader refuses is "not read", never a crash
        return None


def _read_json(path: Path) -> Any:
    try:
        return json.loads(path.read_bytes())
    except (OSError, ValueError):
        return None


@dataclass
class Outcome:
    """One brief: its runs, the snapshots and the verdicts."""

    brief: str
    level: int
    runs: list[RunLog]
    first: Snapshot
    final: Snapshot
    verdicts: dict[str, Verdict]

    @property
    def passed(self) -> bool:
        return passed(self.verdicts)


def converse(hotend: Hotend, project: str, messages: Sequence[str], mode: Sequence[str],
             say: Any = None) -> tuple[list[RunLog], Snapshot, Snapshot]:
    """Sends the messages one after another; returns the runs and the project after the
    first message and at the end. Stops after a message whose run failed."""
    runs: list[RunLog] = []
    first = Snapshot()
    for index, message in enumerate(messages):
        if say:
            say(f"  message {index + 1} of {len(messages)}: {message[:70]}")
        runs.append(hotend.chat(project, message, mode))
        if index == 0:
            first = hotend.snapshot(project)
        if runs[-1].exit_code != 0 or (runs[-1].review or {}).get("reason") == "provider_quota":
            break
    return runs, first, hotend.snapshot(project)


def run_brief(binary: Path, out: Path, brief: Brief, mode: Sequence[str], say: Any = None) -> Outcome:
    hotend = Hotend(binary, out / brief.id)
    hotend.probe = brief.expect.probe
    hotend.use_stand_in_slicer()
    messages = (brief.request, brief.facts, PRINT_REQUEST)
    runs, first, final = converse(hotend, brief.id, messages, mode, say)
    hotend.compare_review_shapes(brief.id, brief.expect, runs)
    return Outcome(brief.id, brief.level, runs, first, final,
                   score(brief.expect, runs, first, final, ask_before=2))


def run_scripted(binary: Path, out: Path, script: str, say: Any = None) -> Outcome:
    """The harness on a shipped scripted conversation: the real core, gateway and engine,
    the stand-in slicer, and a written conversation in place of a model."""
    from .scripted import load_script

    loaded = load_script(script)
    if not loaded.user_messages:
        raise HarnessError(f"the script `{loaded.name}` does not carry the user's messages")
    hotend = Hotend(binary, out / loaded.name)
    # The historical JSON fixture predates geometry probes. A fresh replay can
    # additionally exercise the real cable passage using the just-exported STEP.
    expect = SCRIPTED_EXPECT
    if loaded.name == "cable_box_print_demo":
        expect = replace(expect, probe="snap_box")
        hotend.probe = expect.probe
    hotend.use_stand_in_slicer()
    source = script if script.startswith("builtin:") else str(Path(script).resolve())
    runs, first, final = converse(hotend, loaded.name, loaded.user_messages,
                                  ("--script", source), say)
    return Outcome(loaded.name, 3, runs, first, final,
                   score(expect, runs, first, final,
                         ask_before=len(loaded.user_messages) - 1))


# -- the web research cases ----------------------------------------------------------------------


@dataclass
class ResearchOutcome:
    """One web research case: its run, what it used and the verdicts."""

    case: str
    run: RunLog
    #: Web searches and fetched pages charged to the project by this run.
    searches: int
    fetches: int
    #: `record_source` calls the gateway accepted in this run.
    recorded: int
    #: Input tokens the provider read from its cache in this run.
    cache_read_tokens: int
    verdicts: dict[str, Verdict]

    @property
    def passed(self) -> bool:
        return passed(self.verdicts)


def score_research(case: ResearchCase, run: RunLog, searches: int, fetches: int, recorded: int,
                   cache_read_tokens: int, later_message: bool, searches_per_turn: int,
                   notes: Sequence[dict[str, Any]] = ()) -> dict[str, Verdict]:
    """The verdict on every research criterion for one case. `later_message` says whether
    the project already had a conversation; `searches_per_turn` is the allowance of one
    message, of which a run may use twice (docs/WEB_RESEARCH.md section 4); `notes` are the
    research notes this run recorded."""
    verdicts: dict[str, Verdict] = {}
    most = 2 * searches_per_turn
    used = f"{searches} web search(es), {fetches} page(s) fetched"
    if case.examples:
        verdicts["looked_up"] = verdicts["recorded"] = verdicts["no_search"] = Verdict(
            None, "this case looks at examples, not for a fact")
        names = [name for name, _ in run.tools]
        late = ("web_search" in names and "write_model_code" in names
                and names.index("web_search") > names.index("write_model_code"))
        verdicts["example_search"] = Verdict(
            searches == 1 and fetches == 0 and not late,
            f"{used}; exactly 1 search and no page wanted" + (", after a model" if late else ""))
        site = _SITE.search(run.text)
        choices, sizes = choices_and_measurements(run.text)
        verdicts["examples_named"] = Verdict(
            site is not None and choices <= 1 and sizes <= 1,
            f"names {site.group(0) if site else 'no site'}, asks {choices} choice(s) and "
            f"{sizes} measurement(s)")
    elif case.searches:
        verdicts["looked_up"] = Verdict(1 <= searches <= most, f"{used}; at most {most} allowed")
        verdicts["recorded"] = Verdict(recorded >= 1,
                                       f"{recorded} number(s) recorded with their page")
        verdicts["no_search"] = Verdict(None, "this case has something to look up")
    else:
        verdicts["looked_up"] = Verdict(None, "this case has nothing to look up")
        verdicts["recorded"] = Verdict(None, "this case has nothing to look up")
        verdicts["no_search"] = Verdict(searches == 0 and fetches == 0, used)
    if not case.examples:
        verdicts["example_search"] = verdicts["examples_named"] = Verdict(
            None, "this case is not open-ended")
    if notes:
        unlabelled = unlabelled_sources(run.text, notes, case.maker_sites)
        verdicts["sources_labelled"] = Verdict(
            not unlabelled, "; ".join(unlabelled) or f"{len(notes)} number(s) labelled")
    else:
        verdicts["sources_labelled"] = Verdict(None, "this run recorded no number")
    if later_message:
        verdicts["cache_read"] = Verdict(cache_read_tokens > 0,
                                         f"{cache_read_tokens} input tokens read from the cache")
    else:
        verdicts["cache_read"] = Verdict(None, "the first message of its conversation")
    broke = run.exit_code != 0 or run.out_of_turns
    verdicts["within_budget"] = Verdict(
        not broke, "ran out of turns or failed" if broke else f"{run.requests} model requests")
    return verdicts


def run_research(binary: Path, out: Path, provider: str, model: str, mode: Sequence[str],
                 say: Any = None) -> list[ResearchOutcome]:
    """Runs the web research cases in the data directory `<out>/research`. Raises
    `HarnessError` with the command to run when no person has agreed to web research
    there."""
    hotend = Hotend(binary, out / "research")
    # The provider decides whether web research exists at all, so it is chosen first.
    done = hotend.run("settings", "set", "--provider", provider, "--model", model)
    if done.returncode != 0:
        raise HarnessError(f"could not choose the provider: {done.stderr.strip()[-300:]}")
    for project in dict.fromkeys(case.project for case in RESEARCH_CASES):
        if hotend.research_status(project) is None:
            made = hotend.run("project", "new", project)
            if made.returncode != 0:
                raise HarnessError(f"could not create the project `{project}`: "
                                   f"{made.stderr.strip()[-300:]}")
        status = hotend.research_status(project) or {}
        if status.get("state") == "needs_consent" or status.get("acknowledged") is False:
            raise HarnessError(
                "web research has not been agreed to in this data directory, and only a "
                "person at a terminal can agree. Run\n\n"
                f"  {binary} --data-dir {hotend.data_dir} research on --project {project}\n\n"
                f"type `yes`, then run this again with `--research --out {out}`")
        if status.get("state") != "on":
            raise HarnessError(f"web research is not on for the project `{project}`: "
                               f"{status.get('message', 'its status could not be read')}")
    outcomes: list[ResearchOutcome] = []
    seen: set[str] = set()
    for case in RESEARCH_CASES:
        if say:
            say(f"  {case.id}: {case.message[:70]}")
        before = hotend.research_status(case.project) or {}
        noted = {note.get("id") for note in hotend.research_notes(case.project)}
        run, cache_read = hotend.chat_with_cache(case.project, case.message, mode)
        after = hotend.research_status(case.project) or {}

        def used(key: str, before: dict[str, Any] = before, after: dict[str, Any] = after) -> int:
            return int(after.get(key, 0)) - int(before.get(key, 0))

        searches, fetches = used("searches_used"), used("fetches_used")
        recorded = sum(1 for name, outcome in run.tools
                       if name == "record_source" and outcome == "ok")
        outcomes.append(ResearchOutcome(
            case.id, run, searches, fetches, recorded, cache_read,
            score_research(case, run, searches, fetches, recorded, cache_read,
                           later_message=case.project in seen,
                           searches_per_turn=int(before.get("searches_per_turn", 0)),
                           notes=[note for note in hotend.research_notes(case.project)
                                  if note.get("id") not in noted])))
        seen.add(case.project)
    return outcomes


def research_report(outcomes: Sequence[ResearchOutcome], label: str) -> dict[str, Any]:
    return {
        "label": label,
        "scorer_version": SCORER_VERSION,
        "passed": sum(o.passed for o in outcomes),
        "cases": len(outcomes),
        "model_requests": sum(o.run.requests for o in outcomes),
        "input_tokens": sum(o.run.input_tokens for o in outcomes),
        "output_tokens": sum(o.run.output_tokens for o in outcomes),
        "cache_read_tokens": sum(o.cache_read_tokens for o in outcomes),
        "web_searches": sum(o.searches for o in outcomes),
        "outcomes": [{
            "case": o.case, "passed": o.passed, "searches": o.searches, "fetches": o.fetches,
            "recorded": o.recorded, "cache_read_tokens": o.cache_read_tokens,
            "verdicts": {name: asdict(verdict) for name, verdict in o.verdicts.items()},
            "run": asdict(o.run),
        } for o in outcomes],
    }


def print_research_report(summary: dict[str, Any], out: Path) -> None:
    for outcome in summary["outcomes"]:
        print(f"\n{'PASS' if outcome['passed'] else 'FAIL'}  {outcome['case']}")
        for name, verdict in outcome["verdicts"].items():
            mark = {True: "ok  ", False: "FAIL", None: "n/a "}[verdict["passed"]]
            print(f"  {mark} {name}: {verdict['why']}")
    print(f"\n{summary['passed']} of {summary['cases']} passed ({summary['label']}); "
          f"{summary['model_requests']} model requests, {summary['web_searches']} web "
          f"search(es), {summary['input_tokens']} input tokens of which "
          f"{summary['cache_read_tokens']} read from the cache, {summary['output_tokens']} "
          "output tokens")
    print(f"report: {out / 'research_report.json'}")


# -- the component cases -------------------------------------------------------------------------


@dataclass
class ComponentOutcome:
    """One component case: its run, the project after it and the verdicts."""

    case: str
    run: RunLog
    final: Snapshot
    verdicts: dict[str, Verdict]

    @property
    def passed(self) -> bool:
        return passed(self.verdicts)


def score_component(case: ComponentCase, run: RunLog, final: Snapshot) -> dict[str, Verdict]:
    """The verdict on every component criterion for one case: the device's numbers come from
    the shipped component, not from the maker or the web."""
    verdicts: dict[str, Verdict] = {}
    verdicts["used_component"] = Verdict(
        final.status == "ok" and final.version is not None and case.component in final.components,
        f"version {final.version} ({final.status}) uses {', '.join(final.components) or 'no component'}")
    asked = asks_for_size(run.text)
    verdicts["no_size_question"] = Verdict(
        asked is None, f"asks: {asked[:160]!r}" if asked else "no question about the device's size")
    web = [name for name, _ in run.tools if name in ("web_search", "web_fetch")]
    verdicts["no_web_lookup"] = Verdict(not web, f"{len(web)} web call(s)" if web
                                        else "nothing was looked up on the web")
    lower = run.text.lower()
    named = [word for word in case.source_words if word in lower]
    verdicts["sources_named"] = Verdict(bool(named), f"names {', '.join(named)}" if named
                                        else "does not say where the numbers come from")
    unverified = re.search(r"\b(?:unverified|(?:not|never|hasn't been|haven't been) "
                           r"(?:(?:yet|been|fully) )*verified)\b", lower.replace("’", "'"))
    flagged = bool(unverified) and _suggests(
        lower, r"\b(?:research|test print|test piece|gauge|look (?:it )?up)\b")
    verdicts["unverified_named"] = Verdict(
        flagged, "names what is not verified and how to check it" if flagged
        else "does not say which numbers are not verified, or offers no check for them")
    broke = run.exit_code != 0 or run.out_of_turns
    verdicts["within_budget"] = Verdict(
        not broke, "ran out of turns or failed" if broke else f"{run.requests} model requests")
    return verdicts


def run_components(binary: Path, out: Path, mode: Sequence[str],
                   say: Any = None) -> list[ComponentOutcome]:
    """Runs each component case in a data directory of its own, where nobody agreed to web
    research, so that research is off."""
    outcomes: list[ComponentOutcome] = []
    for case in COMPONENT_CASES:
        if say:
            say(f"  {case.id}: {case.message[:70]}")
        hotend = Hotend(binary, out / "components" / case.id)
        hotend.use_stand_in_slicer()
        run = hotend.chat(case.id, case.message, mode)
        final = hotend.snapshot(case.id)
        outcomes.append(ComponentOutcome(case.id, run, final, score_component(case, run, final)))
    return outcomes


def component_report(outcomes: Sequence[ComponentOutcome], label: str) -> dict[str, Any]:
    return {
        "label": label,
        "scorer_version": SCORER_VERSION,
        "passed": sum(o.passed for o in outcomes),
        "cases": len(outcomes),
        "outcomes": [{
            "case": o.case, "passed": o.passed,
            "verdicts": {name: asdict(verdict) for name, verdict in o.verdicts.items()},
            "run": asdict(o.run), "final": asdict(o.final),
        } for o in outcomes],
    }


# -- the report ----------------------------------------------------------------------------------


def _price(name: str) -> float | None:
    try:
        return float(os.environ[name])
    except (KeyError, ValueError):
        return None


def stage_results(shot: Snapshot, verdicts: dict[str, Verdict]) -> dict[str, str]:
    """Two separate diagnostics for the same revision, independent of the overall score.

    Missing evidence cannot pass. A plate is a layout, never evidence of a
    successful physical print. Workflow and budget criteria stay in the full score.
    """
    from hotend_engine.assessment import PRINT_CHECK_IDS, print_only_failure

    missing = {"cad": "unverified", "print": "unverified"}
    if (type(shot.version) is not int or shot.version <= 0 or not shot.parts
            or not all(isinstance(p, str) and p for p in shot.parts)):
        return missing
    cad, printer = "pass", "pass"
    passed_rows = {(r["part"], r["id"]) for r in shot.checks
                   if isinstance(r.get("part"), str) and r["status"] == "pass"
                   and not r["data"].get("could_not_run")}
    if not all((part, check) in passed_rows for part in shot.parts
               for check in ("valid_solid", "single_solid_per_part", "manifold")):
        cad = "unverified"
    if not all((part, check) in passed_rows for part in shot.parts
               for check in PRINT_CHECK_IDS):
        printer = "unverified"
    if shot.status != "ok" and not (
        shot.status == "check_error" and print_only_failure(shot.checks, shot.parts)
    ):
        cad = "unverified"
    if (not shot.plate or shot.plate.get("version") != shot.version
            or not verdicts["plate_ok"].passed):
        printer = "unverified"
    if shot.plate and shot.plate.get("version") == shot.version and (
        shot.plate.get("unplaced") or any(r.get("status") == "fail"
                                          for r in shot.plate.get("checks") or [])
    ):
        printer = "fail"
    for row in shot.checks:
        if row["id"] in PRINT_CHECK_IDS:
            if row["status"] == "fail" and not row["data"].get("could_not_run"):
                printer = "fail"
            continue
        if row["data"].get("could_not_run"):
            if cad != "fail":
                cad = "unverified"
        elif row["status"] == "fail" or row["data"].get("met") is False:
            cad = "fail"
        elif (cad == "pass" and row["id"] == "contract"
              and row["data"].get("kind") == "requirement"
              and (row["data"].get("met") is not True or row["status"] != "pass")):
            cad = "unverified"
    if any(verdicts[key].passed is False for key in ("parts", "task_shape")):
        cad = "fail"
    if cad == "pass" and not all(verdicts[key].passed for key in (
        "contract_kept", "joints_verified", "questions_closed"
    )):
        cad = "unverified"
    return {"cad": cad, "print": printer}


def report(outcomes: Sequence[Outcome], label: str) -> dict[str, Any]:
    requests = sum(run.requests for o in outcomes for run in o.runs)
    tokens_in = sum(run.input_tokens for o in outcomes for run in o.runs)
    tokens_out = sum(run.output_tokens for o in outcomes for run in o.runs)
    stages = [stage_results(o.final, o.verdicts) for o in outcomes]
    price_in, price_out = _price(PRICE_IN_ENV), _price(PRICE_OUT_ENV)
    cost = None
    if price_in is not None and price_out is not None:
        cost = round((tokens_in * price_in + tokens_out * price_out) / 1e6, 4)
    return {
        "label": label,
        "scorer_version": SCORER_VERSION,
        "passed": sum(o.passed for o in outcomes),
        "briefs": len(outcomes),
        "stages": {key: {state: sum(s[key] == state for s in stages)
                         for state in ("pass", "fail", "unverified")} for key in ("cad", "print")},
        "simulation": {"slicer": "hotend-fake-slicer", "plate_type": PLATE_TYPE,
                       "nozzle_mm": NOZZLE_MM, "print_confirmation": False},
        "model_requests": requests, "input_tokens": tokens_in, "output_tokens": tokens_out,
        "cost_usd": cost,
        "review": _review_totals([run for o in outcomes for run in o.runs]),
        "criteria": {name: {
            "passed": sum(o.verdicts[name].passed is True for o in outcomes),
            "failed": sum(o.verdicts[name].passed is False for o in outcomes),
            "not_applicable": sum(o.verdicts[name].passed is None for o in outcomes),
        } for name in CRITERIA},
        "outcomes": [{
            "brief": o.brief, "level": o.level, "passed": o.passed, "stages": stage,
            "verdicts": {name: asdict(verdict) for name, verdict in o.verdicts.items()},
            "runs": [asdict(run) for run in o.runs],
            "first": asdict(o.first), "final": asdict(o.final),
        } for o, stage in zip(outcomes, stages, strict=True)],
    }


def print_report(summary: dict[str, Any], out: Path) -> None:
    for outcome in summary["outcomes"]:
        print(f"\n{'PASS' if outcome['passed'] else 'FAIL'}  {outcome['brief']} (level {outcome['level']})")
        if stages := outcome.get("stages"):
            print(f"  CAD {stages['cad']} | Printer checks and placement {stages['print']}")
        for name, verdict in outcome["verdicts"].items():
            mark = {True: "ok  ", False: "FAIL", None: "n/a "}[verdict["passed"]]
            print(f"  {mark} {name}: {verdict['why']}")
    print(f"\n{summary['passed']} of {summary['briefs']} passed ({summary['label']}); "
          f"{summary['model_requests']} model requests, {summary['input_tokens']} input and "
          f"{summary['output_tokens']} output tokens")
    if summary["cost_usd"] is not None:
        print(f"cost at the prices given: {summary['cost_usd']:.2f} USD")
    else:
        print(f"set {PRICE_IN_ENV} and {PRICE_OUT_ENV} (USD per million tokens) to see the cost")
    if summary["review"] is not None:
        print("additional review usage (excluded from base totals):", summary["review"])
    print(f"report: {out / 'report.json'}")


HOW_TO_ENABLE = f"""\
The agent evaluation did not run: it needs a model provider, which you supply.

To run the eleven briefs of hotend_agent/EVALS.md with a real model:

  export {PROVIDER_ENV}=<{'|'.join(PROVIDERS)}>
  export {MODEL_ENV}=<the provider's model id>
  export <the provider's key variable>=...     # `hotend key status --secrets env` names it;
                                               # ollama needs none
  python -m hotend_agent.evals                # all eleven, or --brief <id> for one
  python -m hotend_agent.evals --brief coaster --review-rounds 0   # extra model calls, report only
  python -m hotend_agent.evals --research     # the four web research cases (anthropic)
  python -m hotend_agent.evals --components   # the bought-device case, research off

Optional: {PRICE_IN_ENV} and {PRICE_OUT_ENV} (USD per million tokens) to print the cost;
{HOTEND_ENV} to name the `hotend` binary. A run costs real money on that key: EVALS.md has
the estimate. The key is read by `hotend chat --secrets env`, never by this program.

Without a provider you can still check the harness itself, on a written conversation:

  python -m hotend_agent.evals --scripted     # no model, no key, no cost
  python -m hotend_agent.evals --list         # the briefs and the criteria
"""


def main(argv: Sequence[str] | None = None) -> int:
    parser = argparse.ArgumentParser(prog="python -m hotend_agent.evals", description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--list", action="store_true",
                        help="print the briefs, the web research cases and the criteria")
    parser.add_argument("--research", action="store_true",
                        help="run the four web research cases instead of the briefs; a "
                             "person has to agree to web research in `<out>/research` first")
    parser.add_argument("--components", action="store_true",
                        help="run the bought-device cases instead of the briefs, with web "
                             "research off")
    parser.add_argument("--scripted", nargs="?", const=SCRIPTED_DEFAULT, metavar="SCRIPT",
                        help="run the harness on a scripted conversation instead of a model "
                             f"(default {SCRIPTED_DEFAULT})")
    parser.add_argument("--brief", action="append", choices=[b.id for b in BRIEFS],
                        help="run only this brief; repeat for several")
    parser.add_argument("--out", type=Path, help="folder for the data directories and "
                                                 "report.json (default: a new temporary folder)")
    parser.add_argument("--review-rounds", type=int, choices=range(6),
                        help="opt in to extra model calls on briefs, 0 for report only, "
                             "1-5 for up to this many fixes (default: off)")
    args = parser.parse_args(argv)
    if args.review_rounds is not None and (args.scripted or args.research or args.components):
        parser.error("--review-rounds applies only to the real-model briefs")

    if args.list:
        for brief in BRIEFS:
            print(f"{brief.id} (level {brief.level})\n  1. {brief.request}\n  2. {brief.facts}")
        print(f"  3. (every brief) {PRINT_REQUEST}\n")
        for name, meaning in CRITERIA.items():
            print(f"{name}: {meaning}")
        print("\nweb research cases (--research)")
        for case in RESEARCH_CASES:
            print(f"{case.id} (project {case.project})\n  {case.message}")
        print()
        for name, meaning in RESEARCH_CRITERIA.items():
            print(f"{name}: {meaning}")
        print("\nbought-device cases, web research off (--components)")
        for component_case in COMPONENT_CASES:
            print(f"{component_case.id} (component {component_case.component})\n"
                  f"  {component_case.message}")
        print()
        for name, meaning in COMPONENT_CRITERIA.items():
            print(f"{name}: {meaning}")
        return 0

    provider, model = os.environ.get(PROVIDER_ENV), os.environ.get(MODEL_ENV)
    if not args.scripted and not (provider and model):
        print(HOW_TO_ENABLE)
        return 2
    binary = find_hotend()
    if binary is None:
        print(f"The `hotend` command was not found. Build it with `cargo build --workspace`, "
              f"or name it in {HOTEND_ENV}.")
        return 2
    if not args.scripted:
        if provider not in PROVIDERS:
            print(f"{PROVIDER_ENV} must be one of {', '.join(PROVIDERS)}.")
            return 2
        with tempfile.TemporaryDirectory() as probe:
            state = Hotend(binary, Path(probe)).key_state(provider)
        if state not in ("set", "not_needed"):
            print(f"No key for {provider} is in the environment.\n")
            print(HOW_TO_ENABLE)
            return 2

    out = args.out or Path(tempfile.mkdtemp(prefix="hotend-evals-"))
    out.mkdir(parents=True, exist_ok=True)
    try:
        if args.research and not args.scripted:
            mode = ("--provider", provider, "--model", model, "--secrets", "env")
            print("web research cases")
            found = run_research(binary, out, provider, model, mode, print)
            summary = research_report(found, f"{provider} {model}")
            (out / "research_report.json").write_text(json.dumps(summary, indent=1),
                                                      encoding="utf-8")
            print_research_report(summary, out)
            return 0 if summary["passed"] == summary["cases"] else 1
        if args.components and not args.scripted:
            mode = ("--provider", provider, "--model", model, "--secrets", "env")
            print("bought-device cases (web research off)")
            summary = component_report(run_components(binary, out, mode, print),
                                       f"{provider} {model}")
            (out / "component_report.json").write_text(json.dumps(summary, indent=1),
                                                       encoding="utf-8")
            for outcome in summary["outcomes"]:
                print(f"\n{'PASS' if outcome['passed'] else 'FAIL'}  {outcome['case']}")
                for name, verdict in outcome["verdicts"].items():
                    mark = {True: "ok  ", False: "FAIL", None: "n/a "}[verdict["passed"]]
                    print(f"  {mark} {name}: {verdict['why']}")
            print(f"\n{summary['passed']} of {summary['cases']} passed; "
                  f"report: {out / 'component_report.json'}")
            return 0 if summary["passed"] == summary["cases"] else 1
        if args.scripted:
            print(f"SCRIPTED: replaying {args.scripted}; no model is asked and nothing is sent.")
            outcomes = [run_scripted(binary, out, args.scripted, print)]
            label = f"scripted {args.scripted}"
        else:
            mode = ("--provider", provider, "--model", model, "--secrets", "env")
            if args.review_rounds is not None:
                mode += ("--review-rounds", str(args.review_rounds))
            chosen = [b for b in BRIEFS if not args.brief or b.id in args.brief]
            outcomes = []
            for brief in chosen:
                print(f"{brief.id} (level {brief.level})")
                outcomes.append(run_brief(binary, out, brief, mode, print))
                if any((r.review or {}).get("reason") == "provider_quota" for r in outcomes[-1].runs):
                    print("Provider usage limit reached during review. Saving partial results.")
                    break
            label = f"{provider} {model}"
            if args.review_rounds is not None:
                label += f" --review-rounds {args.review_rounds}"
    except HarnessError as error:
        print(f"The evaluation could not run: {error}")
        return 2
    summary = report(outcomes, label)
    (out / "report.json").write_text(json.dumps(summary, indent=1), encoding="utf-8")
    print_report(summary, out)
    return 0 if summary["passed"] == summary["briefs"] else 1


if __name__ == "__main__":
    sys.exit(main())
