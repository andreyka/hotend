# Automatic correction of a failed design

When the designer attempts to finish an answer after a failed write, Hotend can ask
it to correct the problem once. This happens inside the current agent run. It may
consume additional provider requests within the maker's existing message budget.
The output validator adds feedback to the conversation. It never generates a model
or opens a second provider session itself.

## When a retry can occur

Only the latest `write_model_code`, `edit_features` or `set_parameter` call in the current message
can trigger a correction. Hotend reads the core's leading status and success flag.
The model's answer, a previous message, a sweep, a read-only comparison or a failed
web lookup cannot supply a failure status.

| Result | Request to the designer |
|---|---|
| `status: model_error` | Check the operation and reported line. Use the available API documentation if needed. |
| `status: check_error` | Find the failed requirement and part. Compare the measured result to the target. Adjust the affected feature and check its approach path. |
| `design_conflict` | Keep the last accepted design as the starting point. Preserve protected values, sources and working features. |

The original gateway response contains the diagnostic values. Retry guidance is fixed
text. It does not repeat code, exception strings or other untrusted model output as
instructions. An infrastructure refusal, argument error or warning cannot schedule
a correction.

Hotend skips the correction on cancellation, provider refusal, truncation, exhaustion
of the output retry limit, or when fewer than two requests are left. The two requests
allow one write and an answer. Reading other tools can consume that allowance. The
existing request, time and gateway limits still apply. Recorded scripts keep their
original sequence. Corrections requested by the independent reviewer already have
their own limits and rollback policy. The core sets `review_fix: true` on these
`agent.run` requests to prevent a nested correction.

The gate skips correction for a diagnostic-only request. A question about an
omitted dimension can still lead to a correction. Other clarifications and a
research-off notice can suppress correction of a failed write. These text checks
recognize question punctuation and common English phrases and cannot cover all
languages or phrasings. A successful slice, pending proposal or snapshot in this
message disables the correction to avoid invalidating that output.

## When another attempt would repeat work

During one message, Hotend remembers rejected edits. Repeating an identical
failed operation with a new description still counts as the same edit. The
agent gets a reason to change the operation or measure the feature. A skipped
write uses none of the single corrective edit allowance. Changed inputs can
still run. If the same diagnostic persists across edits, Hotend avoids asking
for another automatic attempt just to repeat it.

An identical successful lookup of installed documentation, components, cards
or model kinds can refer to the answer already in the conversation. Geometry
checks, measurements and plans still execute against current project data.
Three successive tool rounds consisting entirely of skipped calls end the loop
within the existing request budget. These safeguards cannot predict whether a
different modelling strategy will work.

## Which version survives review

A reviewer correction can write several versions. Hotend follows their parent
links from the current version back to the reviewed one, then checks them in
order. A candidate must retain the last accepted design's protected inputs,
requirements, functional results and verified exports. A passing intermediate
revision becomes the new baseline. A later revision that loses a proven
dimension, loaded stability result or motion test can no longer displace it.
For example, a lid repair can add a successful hinge test and then lose the
test in a rewrite. The intermediate lid stays current and all attempts remain
in history. A manual change during review takes precedence.

A new maker request can revise the goal. Within the same message, script
rewrites keep successful functional checks. A finer motion test retains all
earlier sample positions and the declared mechanism. This comparison covers
recorded obligations only. It cannot judge which design looks better.

## When the assistant stops for a measurement

Missing information alone should never require a reply. On an explicit request
to design or prepare a print, Hotend can remind the assistant once to use
adjustable estimates and explain them. The instructions apply in all languages.
The additional fallback recognizes common English requests and may miss other
phrasings. The same request and time limits apply. The reminder can use
additional model calls within those limits.

A design request alone gives this retry no printing tools. A slice request alone
cannot become a queue request. After a successful slice a request to print can
continue to a pending proposal without a second decision on the estimates.
An explicit request to wait or avoid guesses, an incompatible printer setup or a
conflict with a locked value needs a different response. The maker retains the
final print confirmation.

## During correction

A status note identifies a failed attempt in the streamed conversation. The agent
may inspect the model and make one more design write. Until that write succeeds,
the repair tool proxy permits only design inspection and that single write. Calls
withheld locally receive an explanation in the provider history and never reach
the gateway. They do not count as executed gateway calls. After a successful write,
requested downstream work can continue under the normal rules, including the
standard view check. The guard continues to block further design writes within
this repair. Nothing in this process confirms or starts a print.

A completed message with a failed last edit ends with an explicit verification
warning, even if the model claimed success. The warning and the repair notification
are emitted by Hotend for the maker. The provider history contains the actual tool
results and retry feedback. No repair state carries into the next message.
The core remains responsible for accepting or rejecting versions.

## Exporting to a limited Python environment

When the maker specifies allowed imports or built-ins, Hotend reads explicit
lists even if they wrap over several lines. A full design write checks module
imports and references to built-ins in Python scopes before it reaches the
worker. Review fixes go through the same check. A fragment alone lacks scope
information, so Hotend requests a complete script.

An unsupported operation gets a diagnostic and, where possible, a suggested
alternative. Hotend leaves the source unchanged. The alternative still needs
a build and a check in the destination environment. Static analysis cannot
establish runtime compatibility or replace the sandbox.

## Offline coverage

From the `python` directory, run

```sh
uv run --frozen pytest -q tests/agent/test_design_repair.py tests/agent/test_agent_cache.py
```

The tests exercise five provider SDKs against recorded responses in process, including
failure, repair, budget, cancellation, refusal, search history and visual inspection.
No provider credentials, network calls or physical printer are required.
