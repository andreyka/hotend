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

## Offline coverage

From the `python` directory, run

```sh
uv run --frozen pytest -q tests/agent/test_design_repair.py tests/agent/test_agent_cache.py
```

The tests exercise five provider SDKs against recorded responses in process, including
failure, repair, budget, cancellation, refusal, search history and visual inspection.
No provider credentials, network calls or physical printer are required.
