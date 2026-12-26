# 1410. Each Redis script carries only the shared library declarations it reaches, and Redis Functions are not adopted

- Status: Accepted. Amends [0058](0058-redis-contracts-nodes-and-membership.md)
- Date: 2026-12-27

## Context

Every one of the 53 Redis scripts was its time prelude, its constants, the whole 1 298-line shared library and its body. `EVALSHA` sends a digest, but the server rebuilds every local function and table of the library before the body runs, on each of the roughly nine scripts of a unary call. M13 decision 15 asked for a spike of the two ways to stop that, judged on Valkey 8.0, the engine of the benchmarks: **Redis Functions** (the library loaded once with `FUNCTION LOAD`, each script a function called with `FCALL`) and **trimming** (each script assembled with only the shared declarations it reaches). Functions are chosen only if they beat trimming by more than 10 µs per script call, because they cost more to operate: a new ACL permission on every node, a different failure at start, and a runner rule of the AWS bench environment that denies `-function`.

## Decision

**Trimming.** The shared library is split at its top-level `local` declarations (functions, tables and constants, with the comment lines above each). A script is assembled as its time prelude, its constants, the declarations its body names and those they name in turn, in the library's own order, and its body. The walk reads names as a Lua lexer does: names inside comments and strings and field names after `.` or `:` are not references, so it can only include too much, never too little; no script reaches a declaration by a dynamic name (`_G`, `loadstring`, `rawget`, ...), which a test pins. A test over the 53 scripts checks, apart from the walk, that every shared name an assembled script uses is declared in it, so a left-out declaration fails the build and not a call. Scripts still load with `SCRIPT LOAD` and run with `EVALSHA`, so the nodes' ACL, [§21](../spec/21-backend-redis.md) and the operations guide do not change.

### The spike

Method: `valkey/valkey:8.0-alpine` in a container of the spike's own on the benchmark rig (8 dedicated cores, nothing of the spike's running beside it), a fresh `CONFIG RESETSTAT`, then 3 000 sequential calls of one script by one connection, and the engine time per call read from `INFO commandstats` (`usec_per_call` of `cmdstat_evalsha` or `cmdstat_fcall`, which includes the commands the script issues). Three runs per figure, each of all three variants in turn; `median [min-max]`, in µs per call. Measured on the tree of `888d9990c` with the prototype of the trimming walk and the Functions library on top, which were not committed: the library of the Functions variant was the 53 scripts as `redis.register_function` functions after the whole shared library, as one library for one key prefix and the Redis time source, each function setting the library's `KEYS` and `ARGV` upvalues on entry.

| Script | Today | Trimmed | Functions | Trimmed less Functions |
|---|---|---|---|---|
| `now` | 31.1 [28.3-39.4] | 4.5 [2.9-5.4] | 4.8 [3.3-7.0] | -0.3 |
| `admit` | 72.1 [57.6-76.7] | 58.0 [46.1-65.0] | 37.3 [36.5-52.9] | 20.7 |
| `node_heartbeat` | 39.7 [36.4-48.5] | 19.4 [19.1-23.5] | 12.5 [12.4-18.0] | 6.9 |
| `nodes` | 38.5 [37.2-54.2] | 28.2 [17.6-29.2] | 17.9 [11.4-18.1] | 10.3 |
| `call_status` | 46.3 [44.2-53.7] | 25.8 [25.8-29.9] | 20.5 [18.1-29.9] | 5.4 |
| `wait` | 84.0 [69.7-88.4] | 44.4 [41.8-62.1] | 32.4 [32.1-49.1] | 12.1 |

Both options remove the library's evaluation, the largest part of a cheap script (`now` falls from about 31 µs to under 5 µs). They differ by the declarations a script still evaluates under trimming: Functions beat trimming by more than 10 µs in the medians of three of the six scripts (`admit`, `nodes`, `wait`), by less in the other three, and the mean of the six medians is 9.2 µs. In none of the six do the ranges of the two options clear each other by 10 µs, and the runs are noisy (a figure moves by tens of per cent between runs). Decision 15's bar, "beats trimming by more than 10 µs per script call", is therefore not met.

Functions also carry costs the figures do not show. Their library keeps its locals between calls, so the pieces of the library that hold state within a step (`ended_a_branch`, `decided_by_this_step`, `led_to`, and the injected-time cache of the test clock) would have to be reset on every entry or the next call would read the last one's; `KEYS` and `ARGV` are not globals in a function, so the shared `parse_quotas` and the injected time prelude would change; function names are global to the server, so the library's name and each function's name need the content hash for two libraries to coexist; and the node needs `FUNCTION LOAD` and `FCALL` in its ACL, which the benchmark runner's rule denies today. None of this is needed for the saving trimming already gives.

### Built, measured again

The built option was measured with the same harness against the same server, six runs (three, then three more, because the rig is shared and the first runs were visibly loaded), each run `today` and `built` in turn; the saving is the median of the per-run differences, in µs per call. On the commit `aa8f69b29`:

| Script | Today | Built | Saving |
|---|---|---|---|
| `now` | 41.4 [32.8-65.9] | 5.0 [3.3-12.9] | 36.4 [29.5-53.0] |
| `admit` | 79.1 [63.3-146.8] | 70.0 [49.9-114.1] | 14.0 [-4.2-46.3] |
| `node_heartbeat` | 53.1 [34.1-87.1] | 28.0 [19.9-56.4] | 22.2 [14.2-30.8] |
| `nodes` | 58.9 [40.2-82.7] | 22.8 [17.6-46.7] | 32.8 [20.0-40.3] |
| `call_status` | 55.1 [45.6-102.1] | 35.4 [26.6-49.1] | 22.7 [15.6-58.3] |
| `wait` | 83.3 [64.7-115.7] | 54.8 [44.1-101.5] | 20.9 [8.3-37.3] |

The target of the plan, that `now` and `admit` each cost at least 15 µs less on local Valkey 8.0, is **met for `now` and missed for `admit`**: its median saving is 14.0 µs, and one run of six shows none. `admit` reaches the `keys` table of about fifty closures and the stream, quota and call declarations, and evaluates them on every call; how its time divides between those and its own writes was not measured. A finer cut inside the `keys` table would reduce it and is left open (see the consequences). These are micro-measurements of one script on one connection; the bench's figures are the record of [the benchmarks](../benchmarks/optimisation-2026-12.md).

## Consequences

- Each script is smaller and cheaper to evaluate; its SHA1 changes with the declarations it reaches and with nothing else, so an edit of a shared function changes the scripts that reach it and no others.
- The load path, the ACL of the nodes, the bench runner's rule and the skills do not change.
- A declaration unit is a top-level `local` of `shared.lua` at the start of a line; a new shared declaration follows that form, and the test over the 53 scripts fails if a script uses one its assembly left out.
- The saving of `admit`, the heaviest script of a unary call, is below the plan's target. The `keys` table holds every key builder of every script; building only the builders a script uses would cut more and is recorded as deferred work.

## Alternatives considered

- **Redis Functions.** Rejected on the figures above and on the costs listed: a mean 9.2 µs better than trimming is not more than 10 µs, and it brings a new ACL permission, state kept between calls, and a changed bench runner rule. It stays available if the bench shows a script whose library evaluation dominates after trimming.
- **Hand-split libraries.** Rejected: a maintained list of what each script needs drifts, where the walk is computed from the Lua source.
