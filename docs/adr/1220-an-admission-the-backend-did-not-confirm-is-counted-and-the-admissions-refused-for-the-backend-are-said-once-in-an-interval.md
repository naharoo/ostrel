# 1220. An admission the Backend did not confirm is counted, and the admissions refused for the Backend are said once in an interval

- Status: Accepted
- Date: 2026-12-23

## Context

During the first measurement on the deployed environment, three nodes refused tens of thousands of admissions because the Backend stopped confirming them, and their logs held no line about it. The refusals that are counted in `ostrel_calls_total` (`UNAVAILABLE`) showed in the metrics beside the Backend's own errors; `INTERNAL/BACKEND_AMBIGUOUS` showed nowhere, because the call it ends may exist and is counted when it ends (§28.3), and no line was written for either.

The spec leaves the log of this refusal and the counting of an unconfirmed admission to the node ([SD]), and pins neither.

## Decision

- **`ostrel_unconfirmed_admissions_total`** (counter, label `node`) counts each admission that ends `INTERNAL/BACKEND_AMBIGUOUS`, once per request, whichever step of the admission the Backend failed to confirm. It is exposed from the start at zero. It does not change what `ostrel_calls_total` counts: a refusal of that kind is still counted there, if at all, when its call ends.
- **One `WARN` line per interval** says that the node refuses admissions because the Backend does not confirm them, with `refusals_not_said`, how many such refusals (`UNAVAILABLE` and `BACKEND_AMBIGUOUS` together) it left unsaid since its last line. The interval is `REFUSAL_LOG_INTERVAL`, on the node's monotonic clock, and the line is of the existing `RefusalLog`, as a new kind of refusal that shares nothing with the user-token kinds. `RefusalLog` is therefore cloned with shared state, and the node hands one to its admission pipeline.
- No outcome, timeout or retry changes.

## Consequences

An operator sees a Backend that stops confirming admissions as one line per ten seconds and a counter, and can tell the ambiguous refusals from the Backend's errors. The counter has no `op` label, so it says nothing of which ops were refused; the call ids of ambiguous refusals stay with the callers. The metrics table of the spec, the expected table of the acceptance scenarios and the operations guide list the new counter.
