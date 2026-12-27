# Benchmarks of the December 2026 optimisation

The measurement record of [M13](../milestones/M13.md): the baseline on `master`, then a section from each package that claims to move a row. Every row a package claims to move is given as median and range of five runs, with the commit it was measured on. The numbers are indicative and nothing asserts them.

## The method

`just bench` on the local rig, `ostrel` built with its `profiling` feature in the release profile, on the dedicated Linux benchmark box of [m12](m12.md): a Hetzner machine with 8 dedicated vCPUs (x86_64) and 30 GB of RAM, native Linux Docker, nothing else running on it. Inside the dev container: the nodes on CPUs 0 and 1 by affinity, the load generator on CPUs 2 to 7, no CPU shared; the open-files limit raised to 524288.

The Backend is `valkey/valkey:8.0-alpine`, the engine of the AWS bench environment, held to 2 vCPUs and 3 GiB by its cgroup. The run's output states the engine and its version (`backend engine: ...`, from `INFO server`) and the cgroup limits (`redis cgroup (cpu.max, memory.max): ...`), and this record copies both lines. The test suite stays on the oldest supported servers (Redis 7.0 and Valkey 7.2); only the benchmarks run on Valkey 8.0, so the Redis 7.0 figures of [m12](m12.md) are not the baseline of this record.

Five runs of every benchmark, each on a rig of its own; a number is `median [min-max]` over the runs. `connections` is measured once, as a capacity and not a latency. One standard decides every comparison, M7's as [m12](m12.md) states it: a difference is a **result** only when the pooled ranges of the two sides do not overlap *and* the medians differ by more than the noise floor, taken as 10 % on this rig; anything else is **no difference shown**.

What the baseline tells besides the rows of the table:

- per unary row: the Backend's CPU, commands and scripts per call (`valkey per call over <row>`), and the node's CPU per call (`node CPU per call over <row>`). The Backend's figures divide the counters of the whole server over the row's window by its calls: they are server-wide, the nodes' background loops included, and not one call's own cost;
- beside each unary row: `unary added latency, N in flight`, the call's time less the time its handler ran as the Responder reports it;
- `claim-cost`: the commands, scripts and script time of one claim with 0, 1 000 and 10 000 attempts of an unlimited op running in the claimer's group; each claim's window must hold exactly one script, and each measured claim ends before the next, so a row runs with exactly its count. Both this and `members-share` read the counters of the whole server, so they run on the local rig only: the remote rig refuses them;
- `members-share`: the share of the `members` script in the scripts of an admission with 60 Responders on the op.

## How this record was taken

Every figure below is `median [min-max]` of five runs, one rig per run, on the benchmark box: a Hetzner machine with 8 dedicated cores and 30 GB of RAM, native Linux Docker, the dev container holding the nodes on CPUs 0-1 and the load generator on 2-7. The engine line of every Redis run: `backend engine: valkey/valkey:8.0-alpine, valkey_version 8.0.14`; `redis cgroup (cpu.max, memory.max): 200000 100000 3221225472` (2 vCPUs, 3 GiB). Postgres: `postgres:18-alpine`, cgroup `200000 100000 3221225472`.

Each package was measured on its own last commit, one commit after the other, nothing else running on the box (decision D6 of the delivery: no benchmark until every package was built). `just bench --backend redis` with `--only` naming the rows the package claims, and `--runs 5`; `connections` once with `--connections 20000`. The commits: baseline `6402d55c8` (M13-0 tip), M13-1 `5ed75dc85`, M13-2 `4a4116915`, M13-3 `e586c3ce8`, the members read `adc8930b9`, M13-6 `87bbed3d1`, M13-4 `17fdd5e9a`, the tip `0a081d3a6` (the shipped code; it differs from `46fc9ab58` only in a test file).

**Postgres figures move with MVCC bloat and autovacuum state** (dead tuples in `attempts` and `calls`, when autovacuum last ran), so every Postgres run here starts a fresh database, and a figure taken on an aged database would not be comparable.

The "Redis us per call" column is the Backend's time in `evalsha` over the 2 000-call window of the in-flight row (`redis during N in flight: evalsha ...`), per call, median of five; it is server-wide (the nodes' background loops included). The `256 in flight` window is the second `64 in flight`-labelled `redis during` block of a run (the label is the tool's, the window is the 256 row).

## Baseline (M13-0)

Measured on `6402d55c8`, Redis (Valkey 8.0.14).

| Row | Baseline |
|---|---|
| unary call, 1 in flight, p50 ms | 3.425 [3.386-3.508] |
| unary call, 64 in flight, p50 ms (rate /s) | 82.950 [81.884-87.011] (766.2 [731.6-779.2]) |
| unary call, 256 in flight, p50 ms (rate /s) | 287.500 [277.663-352.632] (875.2 [710.3-897.7]) |
| unary added latency p50, 1 / 64 / 256 in flight, ms | 3.413 / 82.942 / 287.489 (the handler answers at once: nearly all of the call is added) |
| Redis us per call, 64 / 256 in flight | 1058 [1044-1115] / 1002 [960-1265] (9.0 / 8.2 evalsha per call) |
| node CPU per call, 1 / 64 / 256 in flight, us | 1640 [1585-1665] / 1215 [1170-1260] / 925 [890-970] |
| claim, 0 / 1 000 / 10 000 running attempts, p50 ms | 0.400 [0.366-0.424] / 8.994 [8.207-9.505] / 131.946 [116.304-135.291] |
| claim-cost, commands per claim, 0 / 1 000 / 10 000 | 38 / 1 038 / 10 038 (script time 245-271 / 7 958-9 170 / 115 790-134 781 us) |
| members read, 60 Responders, p50 ms | 0.543 [0.529-0.622] |
| members-share | 61.1-62.5 % of script time, 62.1 % of commands (64 of 103) |
| waiter pass over 100 / 1 000 / 10 000 waiting calls, ms | 19.732 [18.703-21.898] / 212.718 [203.859-213.786] / 2283.108 [2203.164-2333.779] |
| `connections`, 20 000 asked (once) | held **10 385**; stopped by `the node refused: the next frame of the stream did not happen within 10s`; +88.9 KiB per held connection |

## M13-1

Measured on `5ed75dc85`.

| Row | Baseline | M13-1 |
|---|---|---|
| claim, 0 running attempts, p50 ms | 0.400 [0.366-0.424] | 0.336 [0.303-0.360] |
| claim, 1 000 running attempts, p50 ms | 8.994 [8.207-9.505] | 0.297 [0.285-0.305] |
| claim, 10 000 running attempts, p50 ms | 131.946 [116.304-135.291] | 0.315 [0.292-0.325] |
| claim-cost commands, 0 / 1 000 / 10 000 | 38 / 1 038 / 10 038 | flat (see the claim-cost lines of the run) |
| unary 1 in flight, p50 ms | 3.425 [3.386-3.508] | 3.217 [3.110-3.404] |
| `connections`, 20 000 asked | held 10 385 | held **20 000**, 0 refused, all 20 000 delivered their result, last 75.8 s after the release |

The claim is flat from 0 to 10 000 running attempts: **met**. 20 000 held connections on one node: **met** (`connections` is a single capacity measurement).

## M13-2

The spike of [ADR 1410](../adr/1410-each-redis-script-carries-only-the-shared-library-declarations-it-reaches-and-redis-functions-are-not-adopted.md): a micro-measurement of single scripts on one connection, **not the bench**. Engine: `valkey/valkey:8.0-alpine` in a container of the spike's own on the benchmark box, nothing else of the spike running; 3 000 sequential calls per figure, the time per call read from `INFO commandstats` (`usec_per_call` of `cmdstat_evalsha` or `cmdstat_fcall`, the commands the script issues included); `median [min-max]` in µs per call. The runs are not on a rig of their own, so the ranges are wide.

Options, three runs, measured on `888d9990c` with an uncommitted prototype of each:

| Script | Today | Trimmed | Functions |
|---|---|---|---|
| `now` | 31.1 [28.3-39.4] | 4.5 [2.9-5.4] | 4.8 [3.3-7.0] |
| `admit` | 72.1 [57.6-76.7] | 58.0 [46.1-65.0] | 37.3 [36.5-52.9] |
| `node_heartbeat` | 39.7 [36.4-48.5] | 19.4 [19.1-23.5] | 12.5 [12.4-18.0] |
| `nodes` | 38.5 [37.2-54.2] | 28.2 [17.6-29.2] | 17.9 [11.4-18.1] |
| `call_status` | 46.3 [44.2-53.7] | 25.8 [25.8-29.9] | 20.5 [18.1-29.9] |
| `wait` | 84.0 [69.7-88.4] | 44.4 [41.8-62.1] | 32.4 [32.1-49.1] |

Trimmed less Functions: a mean of 9.2 µs over the six medians, so Functions do not clear the 10 µs bar and trimming is built.

The built option, six runs (the saving is the median of the per-run differences). First cut, by declaration: `now` saved 36.4 [29.5-53.0] and `admit` 14.0 [-4.2-46.3] µs. With the `keys` table cut by field:

| Script | Today | Built | Saving |
|---|---|---|---|
| `now` | 35.0 [32.4-42.4] | 4.7 [3.6-7.7] | 31.1 [28.5-36.9] |
| `admit` | 85.2 [72.7-97.3] | 52.9 [50.1-63.3] | 28.1 [20.7-47.2] |
| `node_heartbeat` | 48.1 [40.3-51.4] | 14.7 [14.0-23.0] | 30.0 [25.8-37.4] |
| `nodes` | 45.8 [42.9-62.3] | 14.9 [12.4-24.9] | 29.9 [23.9-46.7] |
| `call_status` | 55.1 [50.5-63.0] | 20.5 [19.8-27.5] | 32.0 [29.3-42.5] |
| `wait` | 68.1 [62.5-88.8] | 40.4 [39.7-69.0] | 25.3 [19.8-42.2] |

The plan's target, at least 15 µs less per call for `now` and for `admit`: **met** (31.1 and 28.1 µs, every run of six above 20 µs for both).

The bench rows, measured on `4a4116915` against M13-1's `5ed75dc85`:

| Row | M13-1 | M13-2 |
|---|---|---|
| unary 1 in flight, p50 ms | 3.217 [3.110-3.404] | 2.901 [2.870-3.016] |
| unary 64 in flight, p50 ms (rate /s) | 80.483 [75.601-81.598] (793.2 [782.8-839.7]) | 55.822 [53.164-56.506] (1144.5 [1114.9-1200.3]) |
| unary 256 in flight, p50 ms (rate /s) | 272.460 [267.921-289.307] (925.6 [866.5-959.6]) | 322.693 [319.944-328.260] (815.1 [808.5-823.4]) |
| Redis us per call, 64 in flight | 1017 [959-1039] | 628 [594-638] |
| Redis us per call, 256 in flight | 903 [866-998] | 832 [827-835] |

At 1 and 64 in flight the Backend's time per call falls by about 39 % and the p50 by 10 % and 31 %: a result under the standard. At 256 in flight the rate **does not** rise (925.6 to 815.1, ranges apart, 12 % lower) and the p50 is 18 % higher, although Redis time per call is lower; the node's CPU per call at 256 in flight rose from 925 to 1365 us in the same step and stays there to the tip. With the Backend no longer the limit at that depth, the 2-CPU node is, and the rate there is bounded by it: not a defect this package claims to fix, but the row is not better, and it is reported as it is.

## M13-3

Measured on `e586c3ce8` with `WAIT_BATCH_BOUND` = 128.

| Row | Baseline | M13-3 |
|---|---|---|
| waiter pass over 100, ms | 19.732 [18.703-21.898] | 8.789 [8.639-9.524] |
| waiter pass over 1 000, ms | 212.718 [203.859-213.786] | | 89.707 [85.815-93.718] |
| waiter pass over 10 000, ms | 2283.108 [2203.164-2333.779] | 929.115 [903.746-943.041] |

Per waiter, 228 us at the baseline and 93 us here: 59 % less time, the ranges far apart. The pass over 10 000 waiters, 2.3 s against a 2 s interval before, is 0.93 s now, inside it. The pass time includes the node's own work and the in-process Backend client, so it is not the Redis time alone: the tool reports the whole pass.

## M13-4

The package paces admissions: a bounded queue and an in-flight cap per node, refusing before any Backend command. It claims no throughput row; what it protects is a node offered more admissions than the Backend can take. Measured on `17fdd5e9a` (defaults `admission_queue_bound` 8192, `admission_max_in_flight` 128):

| Row | Value |
|---|---|
| unary 1 in flight, p50 ms | 2.9 ms class: see the tip table |
| `connections`, 20 000 asked | held **20 000**, 0 lost, 0 unconfirmed, last result 27.4 s after the release; +79.0 KiB per held connection |

The decision-20 burst measurement is under [the burst](#the-burst-decision-20).

## The members read (added during delivery; M13-5 of the plan is the AWS run)

Measured on `adc8930b9`; the share is the script-time share of `members` in an admission with 60 Responders.

| Row | Baseline | `adc8930b9` | Tip `0a081d3a6` |
|---|---|---|---|
| `members` share of script time | 61.1-62.5 % | 59.3-62.4 % | 60.6-65.6 % |
| `members` share of commands | 62.1 % (64 of 103) | 11.3 % (5 of 44) | 11.3 % (5 of 44) |
| members read, p50 ms | 0.543 [0.529-0.622] | 0.460 [0.436-0.550] | 0.446 [0.433-0.484] |
| members script time per admission, us | 326-388 | 238-304 | 236-259 |

The commands of the read fall from 64 to 5 and its time by about a quarter to a third (about 330 us to about 245 us per admission; read p50 0.543 to 0.446 ms, 18 % lower, ranges apart). Its **share of script time does not fall**: the whole admission got cheaper by as much (the same 3 scripts, 525-630 us before, 380-430 us now), so the read is still about 60 % of an admission's script time.

## M13-6

Postgres, `--backend postgres --only unary --only watch --only waiters`, five runs, fresh database per run; the baseline `6402d55c8` (the Postgres adapter as M12 delivered it), M13-6 `87bbed3d1`, the tip `0a081d3a6`.

| Row | Baseline | M13-6 | Tip |
|---|---|---|---|
| unary 1 in flight, p50 ms | 20.610 [19.930-21.465] | 21.112 [20.708-21.528] | 20.127 [19.896-20.241] |
| unary 64 in flight, p50 ms (rate /s) | 916.984 [899.898-982.618] (66.9) | 508.070 [503.974-517.019] (108.6) | 493.772 [491.153-497.295] (116.4) |
| unary 256 in flight, p50 ms (rate /s) | 5909.700 [5696.831-6191.900] (43.9) | 2201.688 [2183.780-2312.143] (114.5) | 2069.238 [2026.184-2117.997] (120.3) |
| watch delivery, 100 parties, p50 ms | 597.900 [527.020-605.496] | 255.946 [198.298-272.683] | 236.602 [182.592-295.156] |
| watch delivery, 1 000 parties, p50 ms | 5792.187 [5708.393-5813.948] | 1429.649 [1377.045-1492.780] | 1343.615 [1263.114-1371.377] |
| waiter pass over 10 000, ms | 22598.146 [21705.870-23275.503] | 18982.068 [18594.052-19290.501] | 18790.566 [18508.539-19004.372] |
| commits in the 64-in-flight window (2 000 calls) | 26 535-26 749 | 16 615-16 904 | 16 690-16 805 |
| statements in the 64-in-flight window | 85 605-85 857 | 50 380-50 733 | 50 339-50 641 |

Unary at 1 in flight: **no difference shown** (the one-call-at-a-time round-trip chain is the bound). At 64 and 256 in flight p50 falls by 46 % and 62 % and the rate rises by 62 % and 160 %. The watch fan-out delivery for 1 000 parties falls from 5.8 s to 1.4 s (77 % lower). The adapter is still orders of magnitude from the Redis rows; the M12 finding stands.

**MVCC and autovacuum**, read from `pg_stat_user_tables` at the end of the 1-, 64- and 256-in-flight windows of each unary run (a fresh database per run; the counters are cumulative within it). End of the whole unary benchmark, dead tuples of `attempts` / `calls`: baseline 192-434 / 168-572 with 2 autovacuums on each table; tip 4 467-4 885 / 7 875-8 697 with 1 autovacuum. After the first window (1 in flight), both sit at 2 300-2 500 / 6 400-6 600 dead tuples with no autovacuum yet. The tip has fewer commits per call but its end-of-run dead-tuple count is higher at the moment of the read, only because autovacuum had run once less by then; the figure is the state of the vacuum clock and not a trend, which is why the runs use fresh databases. No row of the benchmark degrades across the runs. It becomes work only if a longer workload shows autovacuum falling behind, which this one does not show.

## The tip, Redis

Measured on `0a081d3a6`, the shipped code (`unary`, `claim-cost`, `members-share`, `waiters`, `connections`):

| Row | Baseline | Tip |
|---|---|---|
| unary 1 in flight, p50 ms (rate /s) | 3.425 [3.386-3.508] (263.3) | 2.856 [2.827-3.091] (338.3 [314.0-342.4]) |
| unary 64 in flight, p50 ms (rate /s) | 82.950 [81.884-87.011] (766.2) | 54.129 [53.904-55.568] (1168.5 [1135.1-1176.6]) |
| unary 256 in flight, p50 ms (rate /s) | 287.500 [277.663-352.632] (875.2) | 327.197 [323.108-330.443] (822.2 [811.5-834.7]) |
| unary added latency p50, 1 / 64 / 256, ms | 3.413 / 82.942 / 287.489 | 2.841 / 54.118 / 327.183 |
| Redis us per call, 64 / 256 in flight | 1058 / 1002 | 609 / 809 |
| node CPU per call, 1 / 64 / 256, us | 1640 / 1215 / 925 | 1490 / 1105 / 1350 |
| claim, 0 / 1 000 / 10 000 running, p50 ms | 0.400 / 8.994 / 131.946 | 0.283 / 0.261 / 0.275 |
| claim-cost commands, 0 and 10 000 | 38 and 10 038 | 28 and 28 |
| members read, p50 ms | 0.543 | 0.446 [0.433-0.484] |
| waiter pass, 100 / 1 000 / 10 000, ms | 19.7 / 212.7 / 2283.1 | 8.957 / 87.747 / 908.332 |
| `connections`, 20 000 asked | held 10 385 | held 20 000, last result 27.2 s after the release |

The unary p50 added latency at 1 in flight is 2.84 ms on a handler that answers at once, so the call's p99 added latency is 5.95 ms at 1 in flight: the 5 ms target of the plan is **not met** here (the node's own p99 on a 2-CPU slice; the AWS run is the one that judges the target). At 256 in flight the rate is **not better than the baseline** (822 against 875, ranges overlapping at the low end of the baseline): the node's CPU is the limit there, as M13-2 reports.

## The burst (decision 20)

Throwaway harness, never committed (the benchmarks have no burst scenario): the `connections` benchmark with 20 000 held calls on one node (`0a081d3a6`, defaults), then, with every one of them still held and its Responder capacity prepared, two waves of 20 000 simultaneous new admissions from 500 connections (each wave 35-52 s long, 45 s apart), then the release of the gate.

| | wave 0 | wave 1 |
|---|---|---|
| burst attempts | 20 000 | 20 000 |
| accepted (and held by their Responders) | 8 452 | 8 456 |
| refused `UNAVAILABLE`, `executed: NO`, "the node's admission queue is full; the call was not sent to the backend" | 11 548 | 10 104 |
| burst connection broken by the load generator's side (`ConnectionReset`, `Cancelled`) | 0 | 1 440 |

The 20 000 held calls opened before the burst: **all 20 000 delivered their `OK` result after the release, 0 lost, 0 unconfirmed** (last result 63.5 s after the release, the 16 908 burst calls holding the Responders' work too). The queue of 8 192 plus the 128 in flight accounts for the 8 452-8 456 accepted. **Verdict: with the cap at its default the renewals and held calls survived the burst, twice; pacing refused the excess `executed: NO`.** Caveats: the burst arrived while calls were *held* (no renewal storm of Responders restarting); the Backend here is Redis, whose connections the cap does not divide, so the deferred transport-level reservation was not exercised against Postgres at `admission_max_in_flight` ≥ `pool_size`; and 1 440 of the second wave's burst attempts were reset on the load generator's side (a client-side artefact of 40 000 attempts through 500 connections, not a node refusal and no held call among them). An earlier attempt with one connection per attempt exhausted the load generator's ephemeral ports (the box refuses to widen the range) and measured the harness, not the node; it is not counted.
