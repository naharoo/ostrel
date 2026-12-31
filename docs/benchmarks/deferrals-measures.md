# Measures of the deferred Postgres issues

The record of two measurements the deferred issues ask for, taken on 2026-12-30.

## How this record is taken

The method of [the optimisation record](optimisation-2026-12.md): the Hetzner benchmark box of [m12](m12.md) (8 dedicated vCPUs, 30 GB), nothing else running on it (no container before each run), native Linux Docker, `ostrel` built with its `profiling` feature in the release profile, the Postgres of the bench held to 2 vCPUs and 3 GiB, a fresh database for every run, five runs of each row. Every figure is `median [min-max]` over the five runs.

Command, for every column: `just bench --backend postgres --only unary --only claim-cost`, through `remote-run.sh`.

**`claim-cost` does not run on Postgres.** The benchmark says `claim-cost: skipped, it counts the commands and the time of Redis scripts, which Postgres has none of`, so every row below is a `unary` row. The claim of an unlimited op is seen only through the unary rows and the Postgres counters.

## #141: the group advisory lock taken only where a limit can be in play

Before `a326e51b2` (the parent of `290702500`: the claim takes the group lock whether or not a call carries a group limit), after `cb5823c71` ([ADR 1329](../adr/1329-the-group-lock-is-taken-only-where-a-limit-can-be-in-play-and-a-claim-that-took-none-leaves-a-limited-call-for-the-next.md)). Limit exactness is pinned by the tests of the change, not by this benchmark: the workload carries no group limit.

| Row | Before | After |
|---|---|---|
| unary 1 in flight, p50 ms (rate /s) | 17.948 [17.405-19.509] (56.2 [51.5-58.3]) | 18.727 [18.331-19.396] (53.3 [51.3-54.4]) |
| unary 64 in flight, p50 ms (rate /s) | 471.806 [429.860-498.455] (125.2 [116.1-127.7]) | 485.019 [479.290-501.207] (121.3 [114.9-122.0]) |
| unary 256 in flight, p50 ms (rate /s) | 1999.760 [1904.767-2093.774] (126.7 [119.3-129.8]) | 2079.315 [1989.594-2091.429] (123.5 [120.0-125.2]) |

Reading: no difference shown. The medians are +4.3 %, +2.8 % and +4.0 % slower after the change at 1, 64 and 256 in flight, below the 10 % of the standard of [the optimisation record](optimisation-2026-12.md), and the ranges overlap at every width (at 1 in flight the after range lies wholly inside the before range). The workload takes the lock only uncontended (unary, one op, no limit), so this measures what the probe costs and not what the lock saved under contention of limited calls, which the benchmark does not construct.

Blocks Postgres reports hit per window (`pg_stat_database`), `median [min-max]`, before and after:

| Window | Before | After |
|---|---|---|
| 1 in flight | 966 300 [953 067-972 424] | 1 951 600 [1 935 245-1 958 590] |
| 64 in flight | 818 948 [815 686-841 493] | 1 097 848 [1 089 451-1 126 945] |
| 256 in flight | 924 159 [889 070-1 048 785] | 1 004 193 [954 856-1 062 422] |

That is +102 %, +34 % and +9 % at the medians, the ranges separated at 1 and 64 in flight. The cause was not investigated. A hypothesis that fits: the probe reads the partial index of limited calls on every claim. Commits per window move +1.2 % at 1 in flight (33 780 to 34 192) beside the 5 % fall of the rate there.

## #160: the cost of the wake from every holder of a call row

The tip `35898f7d3` against the tip plus a **throwaway patch that is in no branch**. It was committed on a detached head (`9f0baff9d`, which no branch or tag references) only to run through `remote-run.sh`. The patch, in `complete_attempt` of `completion.sql`, after the call of `end_attempt_and_call`:

```sql
PERFORM {schema}.publish_enqueued(v_call.op, s.queued_group)
FROM {schema}.call_branches s
WHERE s.call_id = p_call_id AND s.branch <> p_branch AND s.state = 'QUEUED';
```

the statement the claim already runs for the siblings it passes. The tree keeps the wake on the claim alone ([ADR 1328](../adr/1328-the-windows-between-a-read-and-the-write-after-it-are-closed-by-the-time-of-the-write-a-sweep-margin-a-wider-floor-and-a-wake-from-the-claim-that-held-the-row.md)).

| Row | Tip | Tip with the wake on completion |
|---|---|---|
| unary 1 in flight, p50 ms (rate /s) | 19.471 [18.849-19.533] (51.2 [50.8-52.9]) | 19.262 [19.047-19.715] (51.5 [50.5-52.4]) |
| unary 64 in flight, p50 ms (rate /s) | 487.113 [486.440-496.293] (119.4 [115.4-120.2]) | 493.082 [487.996-501.821] (116.4 [114.2-120.3]) |
| unary 256 in flight, p50 ms (rate /s) | 2053.372 [2007.182-2089.216] (122.3 [119.9-123.6]) | 2088.347 [2003.884-2101.670] (119.9 [119.2-124.0]) |

Reading: no difference shown (the with-patch ranges lie over the tip's at every width; the medians are -1.1 % (patched faster) at 1 in flight, +1.2 % at 64 and +1.7 % at 256). The caveat that bounds this: the workload is unary, so a completing call never has a queued sibling branch, and the added statement's lookup of the call's branches runs and finds nothing. The figure is therefore the cost of the lookup on the completion path, the part every call pays; it is not the cost of a notice, which a Broadcast completion with queued siblings would add, and no benchmark here constructs that. The numbers are from a patch that is not in the tree.

## Across the two sections

The tip against the `after` column of #141: +4.0 %, +0.4 % and -1.2 % at the medians for 1, 64 and 256 in flight (19.471 against 18.727, 487.113 against 485.019, 2053.372 against 2079.315 ms), no difference shown under the standard. The columns were taken one after the other, so a drift of the box over the hours of the record is not excluded.

## #141 under contention: many claimers without a group limit, and a group limit on every op

Taken on 2026-12-30 on the same box and by the same method as above, with `--responders 8` (eight Responders, each with a Session of its own, so eight claimers) added: `just bench --backend postgres --only unary --responders 8`, run for each commit through the rig with that commit checked out on the rig only. `claim-cost` is not asked for, it does not run on Postgres. The last column adds `--group-limit 1000000` (a flag the benchmark gained for this: it gives every op of the node a `group_max_in_flight` no run reaches, so nothing is throttled). The probe of #141 ran on every claim in both tip columns, so those two columns differ by exactly the group lock and the room count that a limit brings, not by the probe. Figures are `median [min-max]` of five runs, p50 ms, with the rate in calls/s below.

| Row | Before `a326e51b2` | After `cb5823c71` | Tip `d2c44a23f`, no limit | Tip `d2c44a23f`, `--group-limit` |
|---|---|---|---|---|
| 1 in flight | 16.939 [16.625-17.274] | 17.189 [16.805-17.612] | 10.131 [9.909-10.261] | 10.168 [9.865-10.305] |
| rate /s | 57.9 [57.0-59.0] | 57.1 [56.0-58.3] | 95.8 [94.6-97.6] | 95.4 [94.1-98.2] |
| 64 in flight | 588.269 [583.259-590.116] | 714.537 [712.271-780.303] | 486.685 [481.570-494.038] | 375.672 [371.945-383.501] |
| rate /s | 106.1 [105.6-106.9] | 78.9 [78.1-80.1] | 134.1 [130.8-135.8] | 166.8 [162.6-167.9] |
| 256 in flight | 2369.636 [2315.448-2402.430] | 3072.542 [3000.193-3098.619] | 1475.370 [1410.141-1523.761] | 1291.883 [1264.714-1317.028] |
| rate /s | 107.4 [106.2-109.3] | 84.4 [84.1-86.0] | 166.8 [159.0-169.5] | 182.5 [178.5-185.5] |

Blocks hit per window (medians): before 827 081 / 958 981 / 1 116 306, after 1 508 458 / 2 998 045 / 1 569 781, tip 1 255 614 / 2 306 284 / 2 227 683, limited 1 364 920 / 2 261 209 / 3 763 759 (1, 64, 256 in flight).

Readings under the standard (10 %, ranges not overlapping):

- **Lock dropped (before against after, no limit):** 1.5 % slower at 1 in flight (no difference shown), 21.5 % slower at 64 and 29.7 % slower at 256, the ranges apart; the rate falls 26 % and 21 %. Only `290702500`, the change's own test commit, sits between the two columns, so this is the change. Blocks hit per window grow by a factor of 3.13 at 64 in flight (958 981 to 2 998 045), 4.2 per call at the measured rates.
- **Lock restored (tip with against without a limit):** no difference shown at 1 in flight (+0.4 %), 22.8 % faster at 64 and 12.4 % faster at 256, the ranges apart. These two columns differ by the lock and the room count alone.
- **Tip against after:** much faster at every width (10.1 against 17.2 ms at 1 in flight); the commits between them, among them the prepared statements of #140, are not separated by these runs.

Both comparisons agree, and one hypothesis fits both: the group lock speeds this contended workload up. Claimers that hold it one at a time claim in turn; claimers without it all scan the same head, and the losers of `FOR UPDATE SKIP LOCKED` pass over the rows the winner took and keep scanning, which is work the lock removes. No profile was taken, so this stays a hypothesis. The empty partial index of the probe is near free, so the probe does not explain the blocks.

What the rows cannot see: the limit is never reached, so no claim is refused or waits for room, which is what the lock is for; the claimers all serve the one op of `Invoices/Issue` in one group. Eight claimers on a node held to 2 vCPUs are limited by the node and the server CPU as much as by the lock.

## The rollback of #141 and its confirmation

By the maintainer's ruling the probe is not an optimization and is rolled back: `claim_invocations` and `dispatch_and_claim` take the group lock unconditionally again, the probe, `v_limited`, `group_limit_of` and the partial index `calls_limited_by_op` (nothing else read it) are removed, and the tests of the rolled-back behaviour are flipped or removed. Layout 4 is unreleased, so there is no bump.

Confirmation, taken the same day, alone on the rig, five runs, `just bench --backend postgres --only unary --responders 8`, `c835c3a00` (the lock only where a limit can be in play) against `b3e41192a` (the rollback):

| Row | `c835c3a00` | `b3e41192a` rolled back |
|---|---|---|
| 1 in flight p50 ms | 10.255 [10.134-10.335] | 9.755 [9.634-9.790] |
| rate /s | 94.5 [94.1-95.9] | 100.1 [99.9-101.3] |
| 64 in flight p50 ms | 489.755 [482.369-492.718] | 314.278 [299.632-319.197] |
| rate /s | 132.5 [130.6-134.1] | 190.9 [189.3-202.9] |
| 256 in flight p50 ms | 1479.752 [1426.148-1498.087] | 1087.089 [1030.960-1104.120] |
| rate /s | 163.7 [163.3-170.1] | 220.7 [218.1-229.6] |

Blocks hit per window (medians): 1 253 160 / 2 304 601 / 2 181 025 against 745 140 / 959 062 / 966 296.

The rollback is 4.9 % faster at 1 in flight (no difference shown under the 10 % standard, though the ranges are apart), 35.8 % faster at 64 and 26.5 % faster at 256, the ranges apart: it recovers the regression, and more than the earlier limited column did, whose figures are another run of the box. The unconditional lock is restored and #141 is closed as built, measured and rolled back.
