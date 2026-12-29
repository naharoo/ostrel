# Benchmarks of the deferrals research: where the node's CPU and the sharded claim path spend their time

Measurement and diagnosis only. Every number is `median [min-max]` over the runs named, taken on the Hetzner rig (node on CPUs 0-1, load generator on 2-7, Valkey 8.0.14 in a cgroup of 2 CPUs), one bench at a time and nothing else building. Raw files are the work package's `.brief/` logs, not committed. Profiles are the node's own `--profile` folded stacks (profiling feature), grouped by the nearest domain frame on each stack; startup stacks are not separated, so JWT verification is the verification of every call and not a warm-up artefact (it grows with the calls, see below).

## How to run

```sh
OSTREL_BENCH_STORM_IN_FLIGHT=64 just bench --backend redis --only storm --calls 6000 --profile DIR   # profile at 64 in flight
OSTREL_STEP_LOG=FILE OSTREL_BENCH_STORM_IN_FLIGHT=1 just bench --backend redis --shards 4 --shard-vcpus 1 --only storm
OSTREL_BENCH_HELD_LOAD=4000x64 just bench --backend redis --only connections --connections 8000
OSTREL_BENCH_REDIS_POOL_SIZE=4 just bench --backend redis --only unary
```

The step log needs the `step-log` feature of `ostrel-backend-redis`, which only the `profiling` build of `ostrel` turns on. The label of the redis line of a window (#147) is fixed in this package: before it, the 256-in-flight window was printed as 64.

## 1. Release profile

Five alternating runs each of `unary` on Redis, node CPU per call in microseconds, one clean release build per variant.

| variant | 1 in flight | 64 in flight | 256 in flight | binary | clean build |
|---|---|---|---|---|---|
| default (16 units, no LTO) | 1390 [1375-1450] | 1065 [1055-1065] | 1240 [1230-1260] | 57.9 MB | 138 s |
| thin LTO, 1 unit | 1265 [1250-1315] | 985 [970-985] | 1160 [1140-1165] | 43.5 MB | 167 s |
| fat LTO, 1 unit | 1230 [1215-1250] | 950 [940-960] | 1115 [1110-1145] | 39.4 MB | 299 s |

Verdict: **confirmed.** Both variants fall by more than their spread (thin 7.5 %, fat 10.8 % at 64 in flight). Fat is kept (`lto = "fat"`, `codegen-units = 1`; `panic` untouched); the price is a release build twice as long. Throughput at 64 in flight is bound by the shard (about 98 % of its CPU), so it moves little: CPU per call is the win.

## 2. CPU profile of the node on Redis

`storm` of 6 000 calls, one run each, samples grouped by the nearest domain frame (share of all samples).

| rank | cost | 1 in flight | 64 in flight |
|---|---|---|---|
| 1 | Redis client (RESP encoding, pipeline, socket writes) | 33.9 % | 32.7 % |
| 2 | JWT verification, ES256 (ring p256) | 14.1 % | 18.7 % |
| 3 | gRPC / http2 (h2, hyper, tonic) | 15.3 % | 16.3 % |
| 4 | ostrel logic | 12.7 % | 13.3 % |
| 5 | protobuf | 6.7 % | 6.5 % |
| 6 | tokio idle / park / scheduler | 6.1 % | 5.2 % |
| 7 | timers | 7.0 % | 3.6 % |
| 8 | tracing | 1.6 % | 1.2 % |
| 9 | metrics | 1.5 % | 1.2 % |
| | by leaf: syscall write / epoll+futex / read / allocator | 17.6 / 12.0 / 4.2 / 6.7 % | 14.3 / 7.7 / 3.3 / 7.6 % |

The Redis client's 33 % is mostly writes of one small command per script (12.4 EVALSHA per call at one in flight, 9.0 at 64) and parsing of replies; the number of scripts per call, not the cost of one, is what the sharded path multiplies (section 3). `Hub::publish` is 5.2 % of samples at 64 in flight, against 0.2 % at one: it walks every open subscription for every publish (section 5). Metrics and tracing are 3 % together: **the metrics-share suspicion is refuted.**

Unexpected, and the largest single item that is not Redis: every call verifies its token's ES256 signature (`UnverifiedJws::verify`, no cache of a token already verified), 14-19 % of the node's CPU at the benches' steady callers.

## 3. M3 against master on the same machine

Five alternating runs of the `decomposition` benchmark on trees of `ab783fcbc` (M3), `0a081d3a6` (M13) and `b35658f65` (M14), each built apart.

| build | node CPU per call, 1 in flight | 64 in flight | calls/s, 64 in flight | EVALSHA per call, 1 / 64 |
|---|---|---|---|---|
| M3 | 1.515 [1.50-1.565] ms | 1.195 [1.17-1.205] ms | 829.8 [813-844] | 12.98 / 8.99 |
| M13 | 1.355 [1.35-1.38] ms | 1.015 [0.96-1.02] ms | 1156.8 [1133-1181] | 12.37 / 8.96 |
| M14 | 1.370 [1.345-1.41] ms | 1.000 [0.995-1.025] ms | 1147.7 [1040-1203] | 12.36 / 8.96 |

Verdict: **refuted.** Master is not dearer than M3; it is 10-16 % cheaper in node CPU and 38 % faster at 64 in flight. The 455-525 us of the M3 record is not reproduced by M3 itself on this rig (1195-1515 us), so it came from another machine or reading and cannot be the baseline of a comparison. No bisect: there is no regression to find.

## 4. #148: one shard of M14 against M13

Five alternating runs of `unary`, same cells as `m14.md`.

| cell | M13 | M14 |
|---|---|---|
| 1 in flight, calls/s | 374.2 [351.2-385.8] | 369.7 [342.6-374.1] |
| 64 in flight, calls/s | 1242.7 [1213.1-1247.7] | 1198.1 [1124.6-1217.1] |
| 256 in flight, calls/s | 869.6 [857.2-884.2] | 878.4 [840.4-1222.9] |
| node CPU per call at 1 / 64 / 256 | 1350 / 1010 / 1260 us | 1345 / 1025 / 1170 us |

Verdict: **not a regression beyond noise.** At 64 in flight M14 is 3.6 % lower with overlapping ranges (the `decomposition` runs say 0.8 %), CPU per call within 1.5 %. The one M14 run at 256 in flight that reached 1 222.9 calls/s with p50 207.6 ms is the fast mode of item 6 below.

## 5. U9: the claim path on 1, 2 and 4 shards, one call in flight

Step log of every script a node runs (shard, start, wait, run), 500 calls per run, three rounds (the first round is read here; rounds agree: p50 6.47 / 6.33 / 6.36 ms at two shards and 7.83 / 7.83 / 7.81 ms at four).

| shards | p50 ms [3 runs] | scripts per call | script time per call | wall per call | claims per call | dispatches that took the fast path |
|---|---|---|---|---|---|---|
| 1 | 2.52 [2.52-2.55] | 11.6 | 2.40 ms | 2.63 ms | 2.30 | 41 % |
| 2 | 6.36 [6.33-6.47] | 25.3 | 7.77 ms | 5.98 ms | 4.96 | 28-31 % |
| 4 | 7.83 [7.81-7.83] | 37.7 | 11.65 ms | 8.10 ms | 8.82 | 1-2 % |

What the added time is made of (medians of a script: claim 196-258 us, call_status 156-175, members 131-185, `open_claim_anchor` / `settle_claim_anchor` 150-177, `give_credit` / `spend_credits` 99-161):

- **Sequential 3xN steps: confirmed, the main cause.** Each further script costs 0.21-0.25 ms of wall time, and the added wall time is that times the added scripts: two shards add 13.7 scripts and 3.35 ms (0.245 ms each), four add 26.1 scripts and 5.47 ms (0.21 ms each). Claims alone go from 2.3 to 5.0 to 8.8 per call: an empty claim is paid on every shard visited before one that has the call.
- **Anchor and credit scripts: confirmed, a second share.** The sharded path adds `open_claim_anchor` and `settle_claim_anchor` (2.7 each per call) and, at four shards, `give_credit` 5.8 and `spend_credits` 6.6 per call: 15 scripts per call that a lone shard does not run, about 3 ms.
- **Serial `members` / `renew`: confirmed in part.** `members` runs 1.1, 2.2 and 4.4 times per call at 1, 2, 4 shards, one per shard, and the step log shows them started within 0.1-0.2 ms of one another (parallel), so they add scripts but not serial time; their cost is the shard's CPU, not the latency of one call.
- **`promise_all` blocking the fast path: consistent with the numbers, not isolated.** The fast-path hit rate falls from 41 % (one shard) to 1-2 % (four) while the node's own dispatch is local in 1 of 4 cases by chance alone; the effect on latency is the claim count above and cannot be told apart from the sequential steps by the step log. It needs a run with the fast path forced.
- **A script of 4.5 ms** (one `claim` on the shard that ends up serving, run 4479 us in the four-shard sample) shows in the timeline; its cause is not read from the log and is left unexplained.

Throughput follows: 378.6 / 166.8 / 123.1 calls/s at 1 / 2 / 4 shards. Latency per call at four shards is 3.1 times that of one for 3.2 times the scripts.

## 6. Fast and slow runs of 256 in flight (#146 / #148)

Eight runs of `storm` at 256 in flight on one shard: 840.6, 843.3, 842.8, 837.0, 831.9, 832.6, 857.4, 843.2 calls/s, p50 308.7-315.7 ms, hit rate 0.0-0.2 % in every run. **No bimodality in these eight runs.** The only fast run seen is the M14 `unary` run of item 4 (1 222.9 calls/s, p50 207.6 ms): it was one of the five runs of a build that otherwise gives 840-878, and the harness's run does not log its hit rate per run, so its dispatch mix cannot be compared with a slow one. **Unmeasured:** what makes a run fast. Five runs at 64 in flight with the step log on gave 1 150-1 238 calls/s, hit rate 1.0-1.5 %.

## 7. Held calls (the `connections` benchmark with a load beside them)

Node CPU per call of 4 000 calls at 64 in flight with K calls held open (three rounds):

| held K | node CPU per call |
|---|---|
| 1 | 1052-1107 us |
| 1 000 | 2100-2157 us |
| 8 000 | 4632-4895 us |
| 20 000 | 38 175-39 120 us |

Verdict: **confirmed, and worse than linear.** The cost per call at 64 in flight doubles with 1 000 held calls, grows 4.5 times with 8 000 and 37 times with 20 000. `Hub::publish` takes the mutex of the hub, collects every open subscription and asks each whether it holds the channel, for every publish, so the cost of a call is proportional to the subscriptions open; at 20 000 held the system share also jumps (8.5 ms against 0.35). The profile attributes 5.2 % to the hub at 64 in flight with 64 subscriptions, which is the same walk at a small K.

## 8. `pool_size` matrix

Three alternating rounds of `unary` per size (default is 16), calls/s:

| pool_size | 1 in flight | 64 in flight | 256 in flight |
|---|---|---|---|
| 1 | 341-367 | 1415-1453 | 839-873 |
| 2 | 368-385 | 1376-1455 | 842-875 |
| 4 | 365-381 | 1355-1490 | 819-865 |
| 8 | 369-381 | 1263-1336 | 829-856 |
| 16 | 340-351 | 1194-1256 | 841-876 |

Verdict: **confirmed at 64 in flight, neutral elsewhere.** A pool of 1-4 gives 1 355-1 490 calls/s against 1 194-1 256 for the default 16 (about 18 % more), and p50 down from 50-53 ms to 43-46 ms. At one in flight 16 is 5 % below the smaller sizes; at 256 in flight no size is distinguishable. More connections spread the same scripts over more small writes (the profile's 14 % write syscalls) and Redis serves one command at a time anyway.

## Report

Ranked cost of the node's CPU (profile, 64 in flight): Redis client 33 %, JWT verification 19 %, gRPC 16 %, ostrel logic 13 %, protobuf 7 %, tokio 5 %, timers 4 %, tracing 1 %, metrics 1 %.

| suspicion | verdict |
|---|---|
| fat LTO and one unit lower the CPU per call | confirmed, kept (-11 % at 64) |
| master dearer than M3 | refuted (master 10-16 % cheaper on the same rig) |
| metrics and tracing are a large share | refuted (about 2-3 % together) |
| M14 one shard regresses against M13 (#148) | not beyond noise (-0.8 to -3.6 %) |
| sequential 3xN steps explain the added claim time | confirmed (0.21-0.25 ms per added script, scripts 11.6, 25.3, 37.7) |
| anchor and credit scripts add a second share | confirmed (about 3 ms at four shards) |
| `members` / `renew` serial | refuted for `members` (started in parallel); `renew` not seen in a lone call |
| `promise_all` blocks the fast path | not isolated (the weight cannot force it with one group; a refusal counter decides) |
| fast / slow bimodality (#146) | not reproduced (15 runs, one mode per shard count) |
| held calls cost the node (item 5) | confirmed, superlinear (x2 at 1k, x4.5 at 8k, x37 at 20k) |
| `pool_size` 16 is too high | confirmed at 64 in flight (+18 % calls/s at 1-4) |
| JWT verification per call (not a suspicion before the profile) | 14-19 % of the node's CPU |

Recommended fixes, each a candidate deferral for the orchestrator:

1. **Claim the first shard that has the call, in one script, in the order of the slots' recent hits** (targets 3xN): expected to take the four-shard call from 8.1 ms to about 3-4 ms (fewer scripts per call, each 0.21 ms); risk: it must keep ADR 1512 (claim id on one shard) and the down-shard isolation.
2. **Anchor and credit scripts folded into the claim script of the shard that serves it** (-15 scripts per call at four shards, about 3 ms); risk: touches the credit guarantees (ADR 1510), so a design and an ADR first.
3. **Index the hub's subscriptions by channel** (`HashMap<channel, Vec<Weak<_>>>`): removes the superlinear held-call cost (4.6 ms down to about 1.1 ms per call at 8 000 held, and the cliff at 20 000); low risk, behaviour unchanged.
4. **A verified-token cache** keyed by the token's signature and kept until `exp` or the key set's change: expected -14 to -19 % of the node's CPU per call; risk: revocation and key rotation must invalidate it, so it is a security decision and needs the maintainer.
5. **Default `pool_size` of 4**: about +18 % calls/s at 64 in flight and nothing lost elsewhere; a configuration default, risk: the spec text (`admission_max_in_flight` must stay under the pool size) needs an update with it.
6. A bench that forces the fast path and one that logs each run's hit rate, to settle `promise_all` and the bimodality.

ADRs the numbers reopen: none of 0813 and 0815 is shown wrong, because no regression of master against M3 exists to explain; fixes 1 and 2 would change the claim path of ADRs 1510 and 1512 and need the orchestrator's decision. (The content of 0813 and 0815 was not re-read here, so this is a statement about the numbers, not about those texts.)

## Fixes tried

Each fix was built test first on the same rig and measured against the tree before it: five alternating rounds a side, median [min-max]. The binaries are built with the release profile of this round.

All runs are of 2026-12-29 on the rig, with the node binary built there by `cargo build --release --locked -p ostrel --features profiling` into its own target directory; the load generator and the Responder are the release builds of `ostrel-bench` and `ostrel-e2e-responder` of the commit the run was pushed at.

| build | commit | used in |
|---|---|---|
| `before` | `cb8afb0a4` | claim path, before |
| `claim` | `389079841` | claim path, after; held calls, before |
| `hub` | `0f4ccf845` | held calls, after; fast path and #146; verified-token cache, before |
| `tc` | `3a0ad6c15` | verified-token cache, after |

| table | command (`ostrel-bench --backend redis`, the node and Responder named by `--node-binary` and `--responder-binary`) | runs |
|---|---|---|
| claim path | `OSTREL_BENCH_STORM_IN_FLIGHT=1 --shards N [--shard-vcpus 1 at N=4] --only storm --runs 1 --calls 1000` | 5 rounds, `before` and `claim` alternating |
| held calls | `OSTREL_BENCH_HELD_LOAD=4000x64 --only connections --connections K --runs 1` | 5 rounds, `claim` and `hub` alternating |
| fast path, #146 | the lone-call and 64-in-flight storms of the two tables below, on `hub` | 5 runs each |
| verified-token cache | `OSTREL_BENCH_STORM_IN_FLIGHT=64 --only storm --runs 1 --calls 4000` | 5 rounds, `hub` and `tc` alternating |

### Claim on the shard of the claim id first (fix 1): built, measured, not kept

The design asked the shard of the claim id first and, when it held nothing, asked the others together with a read-only `may_claim` script, then claimed only on the shards that might hold an invocation. A red test pinned that the steps of an empty claim that wait on one another do not grow with the shards (`[(2, 6), (4, 12), (8, 24)]` before); the full catalogue passed unmodified on one, two and four shards on the memory, Redis and Valkey Backends, with divergent clocks.

A lone call (one in flight, 1 000 calls a run):

| shards | p50 before | p50 after | p99 before | p99 after | fast-path hit rate before | after |
|---|---|---|---|---|---|---|
| 1 | 2.35 [2.24-2.38] ms | 2.32 [2.26-2.38] ms | 3.31 [3.28-3.98] ms | 3.41 [3.16-3.52] ms | 20.5-20.6 % | 20.5-20.6 % |
| 2 | 6.29 [6.20-6.40] ms | 6.44 [6.27-6.61] ms | 10.33 [9.21-10.62] ms | 10.42 [10.16-11.04] ms | 12.0-15.1 % | 0.9-1.4 % |
| 4 | 7.37 [7.03-7.47] ms | 7.58 [7.32-7.78] ms | 11.07 [10.65-11.84] ms | 12.32 [11.44-13.58] ms | 1.1-1.9 % | 2.1-4.0 % |

Scripts of 500 lone calls (step log, two runs a side): at two shards `claim` ran 2 441 and 2 483 times before and 2 790 and 2 881 after, with 1 288 and 1 328 `may_claim` on top; at four shards `claim` ran 4 252 and 4 343 times before and 3 881 and 3 971 after, with 3 141 and 3 240 `may_claim` on top.

Verdict: **refuted as the lever.** The empty claims counted in the earlier profile are mostly not on the path of the call: they are the claim loop of the Responder's Session retrying while nothing is queued, so cutting the steps of one empty claim did not cut the latency of a call, and the probe added about six scripts a call. The p50 of two and four shards moved by +2 % and +3 %, inside the ranges; the p99 at four shards rose by 11 %; the hit rate at two shards fell from 12-15 % to about 1 %. The goal of the fix (lone-call p50 and p99 down on two and four shards, one shard no slower) was not met, so the router, the probe and the test were reverted and the `StepTape` seam of the faulty Backend was dropped with them: nothing but its own test used it, and the research that needs one adds the seam it needs. The sequential-steps verdict above stays "confirmed" as an arithmetic of the scripts of a call, and is **not** a cause of the latency.

What would decide where the added milliseconds of a sharded lone call are: the step log carries the start of every script, so grouping the scripts of one call by call id (the claim id of the claim that took it) would put the critical path of one call in a list; the log does not carry the call id yet.

### Hub subscriptions by channel (fix 3): built, gain within the noise

Node CPU per call of 4 000 calls at 64 in flight with K calls held open (five alternating rounds):

| held K | before | after |
|---|---|---|
| 1 | 972 [935-975] us | 917 [912-937] us |
| 1 000 | 1 835 [1 812-1 950] us | 1 800 [1 762-1 840] us |
| 8 000 | 4 027 [3 865-4 360] us | 3 807 [3 600-4 045] us |
| 20 000 | 36 240 [31 967-39 630] us | 34 252 [32 357-41 270] us |

Verdict: **the walk was not the cause of the superlinear held-call cost.** The red test pinned the index (a publish examines 1 subscription with 1 000 open, 1 000 before) and it is kept, but the measured gain is at most 6 %, inside the ranges at 1 000 and 20 000. The cost still doubles at 1 000 held, grows 4.2 times at 8 000 and 37 times at 20 000, with the system share up at 20 000 and the node 1.7 GiB resident. The two hypotheses left: the per-connection memory and wake cost of 20 000 open streams (memory per held connection grows from 33 KiB at 1 000 to 79 KiB at 20 000), and the cost of the Redis pub/sub connection that carries the channels (1 437 channels for 8 000 held). What would decide them: a profile of the node at 8 000 and 20 000 held (`--profile`), whose frames show the share of the stream tasks, the allocator and the pub/sub reader.

### Default `pool_size` of 4 (fix 5): built

The matrix above is the evidence; the default of `backend.redis.pool_size` is 4, the spec, guide and skill say so, and the advice of keeping `admission_max_in_flight` under the pool is for Postgres only. A test pins the default.

### Fast path (fix 6): the harness, and what it showed

`OSTREL_BENCH_LOCAL_GROUP_WEIGHT` was built to force the fast path through `housekeeping.local_group_weight` and was reverted: the rig has one group, and the weight only reweights the draw between groups, so the hit rate did not move (one shard 20.6 % with and without, four shards 1.2-2.1 % against 1.1-1.9 %; ten runs each). The hit rate of each run was already printed beside the table, and it is what the runs below list.

Lone calls, hit rate and p50 of each of five runs:

| shards | hit rate | p50 ms |
|---|---|---|
| 1 | 20.6, 20.6, 20.6, 20.6, 20.6 % | 2.77, 2.56, 2.55, 2.46, 2.63 |
| 4 | 1.2, 1.7, 1.5, 1.1, 1.9 % | 8.26, 8.19, 8.19, 8.14, 8.27 |

Calls a second and hit rate at 64 in flight, five runs each:

| shards | calls/s | hit rate |
|---|---|---|
| 1 | 1 268, 1 253, 1 282, 1 150, 1 261 | 2.6, 2.6, 3.0, 2.5, 3.1 % |
| 2 | 1 409, 1 384, 1 408, 1 396, 1 379 | 0.9, 0.4, 0.7, 0.8, 0.9 % |
| 4 | 1 221, 1 241, 1 176, 1 206, 1 229 | 1.0, 0.7, 0.4, 0.7, 0.4 % |

Verdicts:

- **#146, the bimodality: not reproduced.** Fifteen runs show one mode on each shard count; the rate varies by at most 10 % within a count (the lowest run at one shard, 1 150 calls/s, has the same hit rate as the others), and the hit rate is stable to a point within a count. The one fast run of the earlier round is unexplained. The best two hypotheses, each with what decides it: (a) a fast run is one where the Responder's seat held credits the claim loop had not promised, which a counter in `LocalSeats::reserve` of why it refused (no seat for the op, no room, no credit) would show per run; (b) a run whose node started on a quiet host with its claim loop late, which the start order in the log of a run would show. Neither was built; the cause is **not named**.
- **`promise_all` blocking the fast path: still not isolated.** The hit rate depends on the load (20.6 % at one in flight, 2.6 % at 64 on one shard) and on the shards (1-2 % at four), which fits the credits being promised to a waiting claim while the call arrives, but the seat refuses for three reasons and the harness cannot say which. The counter of (a) is the decider.

### The verified-token cache

The unary call at 64 in flight, `hub` build against the build with the cache, five alternating rounds, node on CPUs 0-1 (median [min-max]):

| | node CPU per call | calls per second |
|---|---|---|
| before | 884 [875-905] us | 1 240 [1 128-1 248] |
| after | 642 [624-654] us | 1 426 [1 400-1 436] |

-27 % of the node's CPU per call, where the profile named 14-19 % for the verification; the difference is not attributed.
