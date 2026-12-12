# Reviewer cycle: left for the next version

Seen in scripted runs and in two paid runs on December 11, 2026, and left as it is for the
v0.1.0 pre-release. The following notes distinguish later development changes.

1. **A script cut at the output limit is sent back twice.** The model library answers half a
   `write_model_code` call with its JSON error, as for any call it cannot read, and the model
   tries again, at most twice. Each try may use the whole output limit again (32,000 tokens,
   about 1.30 dollars with `claude-fable-5-2` at the list price). The run then ends and the
   cycle ends with `fix_cut`. Half a script is never a version. Not done: telling the model that
   its answer was cut, or not asking again.
2. **Ordinary chat now displays a cutoff warning.** The CLI and desktop consume
   `answer_cut`. The desktop retains this flag in the local cache for recent runs.
   A correction that exhausts its turn budget ends with `fix_budget`.
3. **The count of an answer cut in its thinking alone.** When the last answer holds nothing but
   thinking up to the limit, the model library ends the run with an error, and the tokens of
   that answer were missing from the cycle's count in a scripted run. The counts are what the
   provider reported through the agent; the summary does not add what it did not hear. Not
   done: finding where those tokens are lost.
