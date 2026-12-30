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
