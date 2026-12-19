# Message limits and recovery

Open **Settings → AI** to set a request limit, a token reservation in US
dollars, or both. Leave a field empty to turn that limit off. Both are off
by default. Changes take effect on the next message. A message includes
the designer, any automatic reviews and replies to those reviews, including
retries. A new message or an explicit manual review starts a new allowance.

## Command line

This example allows up to 12 model requests and up to $5 in estimated model
token reservations per message. A large request can use the entire allowance.

```sh
hotend settings set --max-message-requests 12 --max-message-cents 500
hotend settings show
```

Both flags also work on `hotend chat` and persist just like `--max-turns`.
Set a limit to `0` on the command line to clear it. The ranges are 1 to 1,000
requests and 1 to 1,000,000 US cents. The normal per-run turn, time and size
limits still apply. CLI review runs when `--review-rounds` is supplied.

## What the dollar amount measures

The core checks each model request before sending it. It counts the serialized
request bytes including history and images as an estimate of input tokens,
uses twice the bundled input rate to allow for cache writes, and reserves
the entire requested output limit. It uses the higher rate for tiered
models. The reservation is kept even if the stream fails or actual usage
is lower. The audit stores cumulative requests and, when enabled, the
reservation in billionths of a dollar.

Only the exact Anthropic model IDs in the [bundled price table](../crates/hotend-core/src/review.rs)
have rates. With a dollar limit on, an unpriced designer or reviewer is
blocked before the request. The request count works with every provider.

**Provider invoices can differ.** The estimate excludes taxes, provider
tool fees, web services and camera monitoring. Updated rates, tokenization
and caching also affect actual charges. Use the provider's billing controls
for an account-wide spending limit.

## Long-running jobs

No configuration is needed. A geometry job, including a STEP import, normally
gets 15 minutes. On smaller machines or when available memory is low it gets
30 minutes. The window and each CLI process run at most two geometry jobs
at once. A second slot needs eight logical CPUs and, where memory information
is available, 10 GiB free. Linux also considers cgroup v2 memory limits.
Independent CLI processes have separate queues.

Waiting for a slot does not consume the job's time. The overall conversation
clock keeps running. Look for `queue_ms` and `wall_limit_s` in the job audit
entry to distinguish a long wait from slow geometry. You can cancel a chat
while its job waits or runs.

For a very large model you can set a local limit in seconds before launching
Hotend. This example gives the import one hour.

```sh
HOTEND_GEOMETRY_SECONDS=3600 hotend project import-step assembly.step --name Assembly
```

Use a positive whole number up to 21600 (six hours). Hotend caps larger
values at six hours and uses automatic timing for zero or invalid input.
The override affects jobs using the standard geometry budget. Parameter
sweeps get at least 30 minutes and stop starting more settings after ten
minutes. Feature parsing and parameter planning get 90 seconds each.
A full plate has a separate one-hour slicer limit.

A designer run and an optional review cycle each have a two-hour backstop.
For a geometry override longer than one hour, these rise to twice the job
limit. An individual review gets an hour or the geometry budget plus ten
minutes, whichever is longer. A stalled worker still stops inside the sandbox.
Request, token, memory, file and process limits remain in effect. Print
confirmation and printer status checks keep their existing expiry times.

## What happens at a limit

A successful model write saves a version. As the deadline approaches,
Hotend uses recent build times to estimate the cost in seconds of a
parameter sweep or comparison. It can skip a long test and ask the
designer to say what remains unchecked. Earlier versions stay in history.
Estimates can be wrong, so a long operation can still time out.

If the first model response consumes its output tokens before returning
text or making a tool call, Hotend may make one shorter, more focused attempt
within the same limits. This requires at least two minutes left. It skips
scripted runs, automatic fixes, enabled web searches, cancellations and
explicit retry opt-outs. A partial answer or a completed tool call is never
replayed by this recovery. An interrupted conversation can continue from
the version saved in the same project. Inspect that version before printing.

## Restricted Python destinations

If a downstream Python environment accepts only a subset of modules or
builtins, include one or both lines in the maker message, outside code blocks.

```text
Allowed imports: build123d, math
Allowed builtins: abs, float, int, len, list, range, sum
```

Use `none` for an empty list. The agent checks direct imports and uses of
Python builtins before forwarding a script write. It shows the unsupported
names and can try a compatible implementation. The lists also apply during
automatic corrections for the same message. This static check cannot
establish runtime compatibility, enforce permissions or validate packages.
Run the exported script in the destination's own test environment.
