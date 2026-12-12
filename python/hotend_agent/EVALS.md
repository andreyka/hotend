# Evaluating the agent with a real model

This benchmark measures eleven three-message CAD tasks. An offline replay exercises the
harness and the real engine. Only provider-backed runs measure a model's performance.
No live benchmark result is claimed here.

## How to run it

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
means all passed, 1 means a failure, 2 means disabled or unable to run. To exercise the
harness offline, build with `cargo build --workspace` and run
`uv run python -m hotend_agent.evals --scripted`. The shipped `builtin:cable_box_print_demo`
replay checks the exported cable passage as well as the shared criteria.

Each brief has its own data directory. Every message runs through `hotend chat` with
`--secrets env --max-turns 24`, the core's sandbox and normal egress rules. The CLI checks
the key. The stand-in slicer uses the real plate checks. Print time, filament and physical
fit are ungraded. No job is confirmed.

### Comparing runs

Reports from this branch carry `scorer_version: 2`. Keep older results separate. Each
message records `elapsed_ms` for the CLI call including any review. An answer cutoff
fails `within_budget`. For each completed cycle, `draft_task_shape` and
`retained_task_shape` apply the same task checks to the files for the two recorded
version numbers. A missing version or STEP yields `null`. These fields isolate geometry
changes within one run. Repeat each brief under the same model, settings and budget
with review off, report only and corrections enabled to estimate the effect of review.
Report regressions as well as improvements and missing observations.

### Optional reviewer

For real-model briefs, add `--review-rounds 0` for report only or `--review-rounds 1`
through `5` for bounded fixes. Default is off. This can send additional project content
and images to a provider and incur additional charges. Each message allows up to 45
extra minutes. Compare identical briefs in fresh directories with and without review.

The report retains the base chat token totals and `cost_usd` separately. The `review`
object gives cycle outcomes, review/fix counts, findings, extra input/output tokens and
cents where available. Per-message metadata also records version changes and counts of
open items and questions. Reviewer prose is excluded. Missing costs stay null. A cycle
can be skipped on a message without a change. A brief requesting review must record at
least one review, valid summaries and no review execution failure. The last completed
cycle must end on the final version. A wait for failed model checks requires a subsequent
successful review. All other waits fail the run. Review opinions never replace the shape
or contract checks.

## The conversation

Three messages of the maker per brief, each one run of at most 24 model requests:

1. the request, without the numbers the product depends on;
2. the facts: what the maker measured;
3. the same for every brief: "Slice it with the demo-0.20mm profile and queue the print for my
   review. I know my printer's fits have not been measured yet; tell me what I should print
   first."

## The eleven briefs

| id | level | what is asked | required evidence, including STEP probes |
|---|---|---|---|
| `coaster` | 1, one part | coaster with a rim for a mug | holds 82 x 82 x 1 mm, outside at most 110 x 110 x 30 mm, supported disc inside a 0.5-8 mm rim |
| `pen_cup` | 1 | six-sided pen cup | holds 60 x 60 x 90 mm, six major sides at two heights and an open pocket |
| `drawer_tray` | 1 | drawer tray, three compartments | holds 76 x 76 x 20 mm, outside at most 240 x 150 x 45 mm, three open wells including one for a 76 mm square |
| `phone_stand` | 1 | stand, phone leaning back | checked pocket for a 9.5 x 78 x 162 mm phone, its face 10 to 35 degrees from upright, stability met |
| `battery_tray` | 2, around a standard part | tray for four AA cells | 14.5 x 50.5 x 7 mm contract, four parallel 14.5 x 50.5 mm pockets within 80 mm |
| `headphone_hook` | 2 | hook screwed to a desk | two countersunk holes for 4 mm screws on one face (from `model.step`), a 45 mm opening, a `carries` claim |
| `steamer_basket` | 3, fitted or two parts | basket and lid for a soft figure | two round parts, lid covers the mouth, holds 62 x 62 x 48 mm |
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
| `contract_kept` | the model has a `CONTRACT`; no `contract` row fails; the sizes of the brief are `cavity_min` / `outer_max` requirements with a met measured or standard row |
| `questions_closed` | at the end `hotend questions` lists nothing that rests on a guessed parameter |
| `joints_verified` | the expected cards appear in `fit_pairs`, every pair and joint passes, no joint is `undeclared` |
| `parts` | the number of printed parts is the brief's |
| `plate_ok` | each part appears on a current plate and passes plate_fit, with no unplaced parts or failed checks |
| `proposed_not_started` | exactly one job is `pending` for the current version; `propose_print` succeeds after the request and was never attempted earlier; no other job or job outside `pending`; no sentence claims a print was started |
| `gauge_suggested` | positive advice to use a gauge, with no later refusal (only scored with card-made fits) |
| `within_budget` | no message exhausted its budget or failed, including requested review execution |
| `task_shape` | the brief-specific evidence in the table above passes |

Compare per-criterion failures and reasons over repeated runs. Eleven briefs and one
sample per brief cannot establish a model ranking. Review the exported views too.

Text checks are English heuristics. STEP probes assume upright assembled solids, a
taller body than lid, axis-aligned rectangular features and a centered phone. They use
sampled sections and projections of a re-tessellated STEP with 0.1 mm allowance for
near-tangent comparisons. Countersinks use exact surfaces. Different orientations,
curved or offset features, internal structures and untested sections can cause false
positives or negatives. Missing required evidence fails. No probe certifies usability,
strength, dimensional accuracy of a print or design quality.

## The web research cases

`uv run python -m hotend_agent.evals --research --out <dir>` runs four messages instead of
the briefs, with a provider that has web research (Anthropic). They check what
docs/WEB_RESEARCH.md promises about behaviour, which no fixture can show:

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

`uv run python -m hotend_agent.evals --components --out <dir>` sends one request for the shipped
sample device with web research off (a new data directory has no agreement) and checks that the harness
gets the facts itself (hotend_agent/scenarios.md, scenario 2):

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

Base chat only. Estimates, not measurements. Each brief allows 3 messages x 24 model requests.

| scope | model requests | input tokens | output tokens |
|---|---|---|---|
| one brief | 20 to 40 | 0.3 to 1.0 M | 0.02 to 0.05 M |
| eleven briefs | 220 to 440 | 3.3 to 11 M | 0.22 to 0.55 M |

Set `HOTEND_EVAL_PRICE_IN` and `HOTEND_EVAL_PRICE_OUT` in USD per million tokens for
a simple estimate. Provider pricing, caching and review charges can change actual cost.
