# 0514. A sweeper family has its own loop, interval, jitter draw and label

- Status: Accepted
- Date: 2026-12-15

## Context

`Sweepers` swept the nine record families one after another in one pass, so a family whose sweep was slow
delayed the rest, and the cluster harness moved time for one label, `sweeper`, for all of them.

## Decision

`Sweepers::run_kind_until(kind, stop)` sweeps one family on its own interval (the sweep interval, ten times that
on a Backend with native expiry) and its own jitter draw, announced as `sweeper:<family>`. The node starts one for
each family of `SWEPT`. `Sweepers::run_until` keeps sweeping all families in one loop under the label `sweeper`
for callers that want one loop. `ostrel_sweeper_passes_total` counts as before, at the Backend call. The e2e
harness moves time for the label of the family it waits on.

## Consequences

- Nine sweeper waits instead of one, each drawing its own jitter, so the families of a cluster's nodes do not
  align either.
