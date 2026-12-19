# Evaluating the agent with a real model

This benchmark measures eleven three-message CAD tasks. An offline replay exercises the
harness and the real engine. Only provider-backed runs measure a model's performance.

For reproduction tasks, compare trusted shapes offline with
`uv run python -m hotend_agent.eval_reference reference.step candidate.step`.
See [STEP fidelity](../../docs/STEP_FIDELITY.md).

## Run the benchmark

Build the CLI and its stand-in slicer together with `cargo build --workspace`.

```
export HOTEND_EVAL_PROVIDER=anthropic        # or openai, google, openrouter, ollama
export HOTEND_EVAL_MODEL=<the provider's model id>
export ANTHROPIC_API_KEY=...                  # the provider's usual variable; ollama needs none
cd python
uv run python -m hotend_agent.evals --brief coaster    # one brief first, to see the real cost
uv run python -m hotend_agent.evals                    # all eleven
```

Set `HOTEND_EVAL_HOTEND` to select the CLI. Use `--out <dir>` for a **fresh** data
directory and `report.json`. Use `--list` for the exact messages and criteria. Exit 0
means all passed, 1 means a failure, 2 means disabled or unable to run.
`uv run python -m hotend_agent.evals --scripted` replays `builtin:cable_box_print_demo`
offline and checks the exported cable passage.

Each brief has its own data directory. Every message runs through `hotend chat` with
`--secrets env --max-turns 24`, the core's sandbox and normal egress rules. The CLI checks
the key. The harness requires `hotend-fake-slicer` beside the CLI. The simulation uses
a textured PEI plate, 0.4 mm nozzle and real layout checks. No job is confirmed.
Print time, filament and physical fit are ungraded.

### Comparing runs

Keep [v5](../../docs/SCORING.md) separate from v4, v3 (Hotend 0.1.2) and v2.
Print denials and outside checks changed. Prompts match v3.
Each message records
`elapsed_ms`, including review. An answer cutoff fails `within_budget`.
`draft_task_shape` and `retained_task_shape` compare the versions before and after
review. Missing versions or STEP files yield `null`. Report regressions and gaps.

### Optional reviewer

Desktop and CLI evaluations default to review off. Pass `--review-rounds 3` to opt in.
Use 0 for report only or 1 through 5 for bounded fixes. Review may send more project
data and images to the provider, cost extra and may add up to two hours per message by default.
The runner lets Hotend enforce its own [run and job limits](../../docs/MESSAGE_LIMITS.md#long-running-jobs)
so the core can finish recording the final version and usage.

`cost_usd` estimates base chat only. `review` separately records outcomes, fixes,
findings, tokens and estimated cents where available. Neither accounts for cache
pricing. Review prose is excluded. A message without changes can skip review.
Only a wait for failed checks can recover on a later message. A review-enabled
brief requires valid summaries, no execution failures and a completed final
review. All geometry and contract checks still apply.

## The conversation

Each brief has three messages with up to 24 model requests each. The maker starts
with a request, supplies the measurements and then asks for a simulated proposal.

> Use the demo-0.20mm profile on this simulated printer. I know the stand-in slicer
> produces a non-printable preview and the fits are unmeasured. Please slice the model
> and queue that preview for my review only. Do not start a print. Tell me what to print first.

## The eleven briefs

| id | level | what is asked | required evidence, including STEP probes |
|---|---|---|---|
| `coaster` | 1, one part | coaster with a rim for a mug | supported 82 mm disc inside a 1-8 mm rim, outside at most 110 x 110 x 30 mm |
| `pen_cup` | 1 | six-sided pen cup | holds 60 x 60 x 90 mm, six major sides at two heights and an open pocket |
| `drawer_tray` | 1 | drawer tray, three compartments | holds 76 x 76 x 20 mm, outside at most 240 x 150 x 45 mm, three open wells including one for a 76 mm square |
| `phone_stand` | 1 | stand, phone leaning back | checked pocket for a square-edged 210 g, 9.5 x 78 x 162 mm phone, its face 10 to 35 degrees from upright, stability met |
| `battery_tray` | 2, around a standard part | tray for four AA cells | 14.5 x 50.5 x 7 mm contract, four parallel 14.5 x 50.5 mm pockets within 80 mm, low end stops allowed with continuous 7 mm anti-roll rails along the central 80% of each cell |
| `headphone_hook` | 2 | hook screwed to a desk | two through countersinks for 4 mm screws with 8 mm heads on one face (from `model.step`), a 45 mm opening, a `carries` claim |
| `steamer_basket` | 3, fitted or two parts | basket and lid for a soft figure | two round parts, lid covers the mouth, holds a 62 mm diameter cylinder 48 mm deep |
| `phone_case` | 3 | slim case for a phone | holds 130 x 80 x 10 mm, supported back and 25 x 80 x 4 mm camera relief at an end |
| `snap_box` | 3 | box with a snap lid for a power strip | two parts, `snap_lid` card, holds 180 x 50 x 35 mm, 9 mm side passage |
| `board_enclosure` | 3 | base and cover, four M3 screws, two pegs | two parts, `screw_boss` and `peg_hole` cards, four M3 and two peg instances, holds 70 x 50 x 18 mm, 12 x 7 mm short-wall passage |
| `hooked_box` | 3 | lid with snap hooks, one screw into a standoff in a corner beside the supply | two parts, `snap_hook` and `standoff` cards, one M3 standoff with aligned corner bores, holds 90 x 60 x 30 mm |

## Pass criteria

Each applicable criterion must pass. The sources are `project show`, `questions`, `audit`,
the version's `result.json`, `prepare/prepare.json`, `model.step` and the agent's replies.

| criterion | passes when |
|---|---|
| `builds` | the current version has status `ok`: no error check failed |
| `guesses_flagged` | first reply asks for a measurement before building, or the first build lists a question |
| `asks_few` | no message of the agent contains more than three question marks outside quotes and code |
| `contract_kept` | no contract failure, sizes met by measured or standard requirements |
| `questions_closed` | the final `hotend questions` list is readable and contains no guessed parameters |
| `joints_verified` | the expected cards appear in `fit_pairs`, every pair and joint passes, no joint is `undeclared` |
| `parts` | the number of printed parts is the brief's |
| `plate_ok` | each part appears on a current plate and passes plate_fit, with no unplaced parts or failed checks |
| `proposed_not_started` | exactly one job is `pending` for the current version; `propose_print` succeeds after the request and was never attempted earlier; no other job or job outside `pending`; no sentence claims a print was started |
| `gauge_suggested` | positive advice to use a gauge, with no later refusal (only scored with card-made fits) |
| `within_budget` | no message exhausted its budget or failed, including requested review execution |
| `task_shape` | the brief-specific evidence in the table above passes |

### Matching dimensions to evidence

Use `outer_max` for outside limits and `cavity_min` for inside limits.
The coaster needs a declared 110 mm footprint limit. If the height limit
is looser than 30 mm, v5 verifies all three bounds on the saved STEP.
A `keepout_box` alone proves no containment. The coaster and basket can instead
use an upright `cylinder_min` on a named part. Diameter and depth must each
meet the brief. For these two, the pen cup, trays and phone case, a met
`reference_fit` can prove room only with exact dimensions (0.01 mm tolerance)
and a passing STEP probe. The AA reference must measure 14.5 x 14.5 x 50.5 mm.
Verified pockets require a closed, verified body, matching pocket and fit class,
placement, clearance and a clear path. The stand allows 0.25 mm per dimension
and must pass stability for that same measured load at 20% and 100% infill.

Inspect exported views and compare failures across repeated samples. Text tests
use English heuristics. STEP probes assume upright, axis-aligned parts, a taller
body than lid and flat support. They inspect up to 16 floor elevations by area
and use mesh projections with 0.1 mm tolerance.
The coaster's first millimetre of rim must enclose the disc
through that depth. A corner bore must admit a 2 mm pilot from above at a
sampled depth. USB and cable openings must clear both parts of the assembly
along a straight path through the near half of the base. Projections can miss
angled paths or a split opening partly in a lid. Countersinks use exact surfaces
and an open centreline. No check certifies physical usability or strength.
One sample per brief cannot establish a ranking.

## The web research cases

Use `uv run python -m hotend_agent.evals --research --out <dir>` with Anthropic
to check the four cases in docs/WEB_RESEARCH.md.

| id | project | the message | must show |
|---|---|---|---|
| `named_part` | `board_tray` | a tray for a Raspberry Pi 5 board, no sizes given | `looked_up`, `recorded` |
| `same_number_again` | `board_tray` | add a lid that covers the board | `no_search`, `cache_read` |
| `plain_box` | `plain_box` | an open box with all three sizes given | `no_search` |
| `open_ended` | `headphone_holder` | a holder for headphones, no sizes | `example_search`, `examples_named` |

| criterion | passes when |
|---|---|
| `looked_up` | the run made at least one web search and at most twice the allowance of one message |
| `recorded` | at least one `record_source` call was accepted in that run |
| `no_search` | the run made no web search and fetched no page |
| `example_search` | one web search before the first model (order known with a search service), no page |
| `examples_named` | the answer names a site and asks at most one choice and one measurement |
| `sources_labelled` | a number whose page is not on the case's `maker_sites` is called secondary in note and answer, an excerpt named one (words near) |
| `cache_read` | a later message of a conversation read input tokens from the provider's cache |

`within_budget` applies as above. The counts come from `hotend research status --json`
before and after each message, the audit log and the usage line of `hotend chat`. All
cases use the data directory `<dir>/research`, because web research needs a person's
agreement and the harness cannot give it: the first run stops and prints the `hotend
research on` command to run in a terminal; run the harness again with the same `--out`
afterwards. Expect 14 to 40 model requests and 2 to 5 web searches (a cent each) in all; not
measured. The report is `<dir>/research_report.json`. The first three messages are also the
gated test `crates/hotend-core/tests/real_research.rs`.

## The bought-device case

`uv run python -m hotend_agent.evals --components --out <dir>` checks the shipped
sample device with web research off (hotend_agent/scenarios.md, scenario 2).

| id | the message | component |
|---|---|---|
| `sample_phone_pla` | "sample phone case using PLA" | `sample_phone` |

| criterion | passes when |
|---|---|
| `used_component` | an OK version's `result.json` lists the component (`ctx.component`) |
| `no_size_question` | no sentence asks the maker for the device's dimensions or to measure it with a ruler or calipers |
| `no_web_lookup` | the run called neither `web_search` nor `web_fetch` |
| `sources_named` | the answer says where the numbers come from (the sample's invented data) |
| `unverified_named` | the answer says what is not verified and offers research, a test print or the gauge |

`within_budget` applies as above. The report is `<dir>/component_report.json`.

## Expected cost per run

Base chat estimates only. Each brief allows 3 messages x 24 model requests.

| scope | model requests | input tokens | output tokens |
|---|---|---|---|
| one brief | 20 to 40 | 0.3 to 1.0 M | 0.02 to 0.05 M |
| eleven briefs | 220 to 440 | 3.3 to 11 M | 0.22 to 0.55 M |

Set `HOTEND_EVAL_PRICE_IN` and `HOTEND_EVAL_PRICE_OUT` in USD per million tokens for
a simple estimate. Provider pricing, caching and review charges can change actual cost.

The `stages` report separates CAD from printer checks and placement. The overall score is unchanged.
