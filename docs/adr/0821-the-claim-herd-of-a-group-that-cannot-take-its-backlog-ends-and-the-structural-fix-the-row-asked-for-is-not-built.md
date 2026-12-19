# 0821. The claim herd of a group that cannot take its backlog ends, and the structural fix the row asked for is not built

- Status: Accepted. Amends [0652](0652-a-group-whose-registrations-cannot-take-a-backlog-claims-it-again-without-end.md) in what it leaves open
- Date: 2026-12-19

## Context

[ADR 0652](0652-a-group-whose-registrations-cannot-take-a-backlog-claims-it-again-without-end.md) found that ten or more
registrations of one group behind a backlog that none of them may take claim again without end, and left a structural
fix open. M8 changed the claim and the wake (see [the benchmark](../benchmarks/m8.md)); the same rig (`--only herd`,
Redis on 2 CPUs, the node before M8 at `4f1541cb` and after) was run on both: three runs of 10 s of every cell, and
three runs of 120 s of the cell of 300 passed-over invocations and ten registrations. The after side was measured on
the tree before the fixes of [ADR 0827](0827-a-seat-claims-only-with-a-credit-it-took-from-its-registration-and-a-claim-in-flight-holds-the-credits-it-asked-for.md)
and not measured again.

## Measurement

Every run is started by the first claim of a credited registration. The 10 s runs, three of each cell, median
[min-max] of the claim scripts Redis ran in the run, and the chains still running at its end:

| 10 s runs | before M8 | after M8 |
|---|---|---|
| 300 passed over, 10 registrations | 8113 [8085-8145] scripts, 4037 to 4066 chains begun; 2 running at the end of each | 4 scripts, all in the first second, 2 chains begun; none running |
| 300 passed over, 100 registrations | 7976 [7955-7977] scripts; 1 to 2 running | 4 scripts, 2 chains; none running |
| 1000 passed over, 10 registrations | 5209 [5145-5221] scripts, 1285 to 1304 chains; 9 to 10 running | 16 scripts, all in the first second, 4 chains begun; none running |
| 1000 passed over, 100 registrations | 5281 [5273-5337] scripts; 99 to 100 running | 16 scripts, 4 chains; none running |

The 120 s runs, three per side, of 300 passed over and ten registrations: before M8, 7484 to 8015 claim scripts in
each of the twelve 10 s windows, 92 219 to 94 387 in all, and 1 to 2 chains running at the end; after M8, 4 scripts
in the first window and none in the eleven after it, with no chain running.

Redis spent 116.0 to 116.3 s of script time in the 120 s runs on the before side (one core's worth) and 5 to 9 ms on
the after side.
The claim script's own cost per skipped invocation is unchanged (`--only claim`, five runs, two series each side:
10 000 skipped invocations 89.9 [87.1-97.0] and 88.7 [86.3-92.1] ms before, 91.2 [89.9-96.4] and 88.3 [87.9-89.1]
after: within noise).

## Decision

The herd is ended by the change that M8 made to the claim and the wake, and the measurement shows it; no further
structural change is built, because a chain that does not run has nothing to bound. The row is deleted. A claim
under a long run of skipped invocations still costs what it did, which is a property of the script's scan.

## Consequences

An idle backlog behind a group that cannot take it costs Redis no steady CPU. A regression that brought the herd
back would show in `--only herd` as claim scripts in later windows.
