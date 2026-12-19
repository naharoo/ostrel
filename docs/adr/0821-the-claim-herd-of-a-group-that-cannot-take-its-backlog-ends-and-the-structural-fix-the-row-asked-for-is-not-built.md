# 0821. The claim herd of a group that cannot take its backlog ends, and the structural fix the row asked for is not built

- Status: Accepted. Amends [0652](0652-a-group-whose-registrations-cannot-take-a-backlog-claims-it-again-without-end.md) in what it leaves open
- Date: 2026-12-19

## Context

[ADR 0652](0652-a-group-whose-registrations-cannot-take-a-backlog-claims-it-again-without-end.md) found that ten or more
registrations of one group behind a backlog that none of them may take claim again without end, and left a structural
fix open. M8 changed the claim and the wake (see [the benchmark](../benchmarks/m8.md)); the same rig (`--only herd`,
three runs of each cell, 120 s, Redis on 2 CPUs, the node before M8 at `4f1541cb` and after) was run on both.

## Measurement

With 300 or 1000 passed-over invocations and ten registrations, started by the first claim of a credited
registration (claim scripts in the first 10 s, then each later 10 s, three runs):

| | before M8 | after M8 |
|---|---|---|
| 300 passed over, 10 registrations | 8113 [8085-8145] in the first 10 s, 7600 to 7900 in each of the twelve windows; 2 chains running at the end | 4 in the first 10 s and 0 in every later one; no chain running |
| 1000 passed over, 10 registrations | 5209 [5145-5221] in the first 10 s; 9 to 10 chains running at the end | 3 to 4 in total; no chain running |
| 100 registrations, 1000 passed over | 5281 [5273-5337]; 99 to 100 chains running | no chain running |

Redis spent 116 s of script time in 120 s on the before side (one core's worth) and about 20 ms on the after side.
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
