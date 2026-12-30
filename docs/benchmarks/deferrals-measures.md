# Measures of the deferred Postgres issues

The record of two measurements the deferred issues ask for. **Pending the benchmark rig: no figure below is measured yet.**

## How this record is taken

The method of [the optimisation record](optimisation-2026-12.md): the Hetzner benchmark box of [m12](m12.md), nothing else running on it, `ostrel` built with its `profiling` feature in the release profile, the Postgres of the bench held to 2 vCPUs and 3 GiB, a fresh database for every run, five runs of each row, every figure `median [min-max]`.

Each section states the machine, the commit, the command and the date it was taken on.

## #141: the group advisory lock taken only where a limit can be in play

Before `290702500^` (the claim takes the group lock whether or not a call carries a group limit), after `cb5823c71` ([ADR 1329](../adr/1329-the-group-lock-is-taken-only-where-a-limit-can-be-in-play-and-a-claim-that-took-none-leaves-a-limited-call-for-the-next.md)).

Command: `just bench --backend postgres --only unary --only claim-cost`, five runs for each commit.

| Row | Before | After |
|---|---|---|
| unary 1 in flight, p50 ms | pending rig | pending rig |
| unary 64 in flight, p50 ms (rate /s) | pending rig | pending rig |
| unary 256 in flight, p50 ms (rate /s) | pending rig | pending rig |
| claim-cost | pending rig | pending rig |

Machine, date: pending rig.

## #160: the cost of the wake from every holder of a call row

Measured with a throwaway patch that publishes `Enqueued` from the completion path. **The patch is never committed**: the figures state what a wake on that path would cost, and the tree keeps the wake on the claim alone ([ADR 1328](../adr/1328-the-windows-between-a-read-and-the-write-after-it-are-closed-by-the-time-of-the-write-a-sweep-margin-a-wider-floor-and-a-wake-from-the-claim-that-held-the-row.md)).

Command: as above, on the commit without the patch and on the same commit with it.

| Row | Without | With |
|---|---|---|
| unary 1, 64 and 256 in flight | pending rig | pending rig |

Machine, commit, date: pending rig.
