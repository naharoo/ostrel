# 0189. The end-to-end job runs in three shards of nextest's count partition

- Status: Accepted
- Date: 2026-12-09

## Context

The `e2e` job of CI took 20 minutes 49 seconds on the hosted runner. Of that, the build was 49 seconds
(`Finished test profile` with the cache warm); the rest is the suite: 835 tests at `--test-threads 2`. The setup
before it (freeing disk, the toolchain, the cache) took about two minutes, and the job starts only after the
`ready` job. [`TESTING.md`](../TESTING.md) records why the thread count is not raised on one runner: a starved
machine is where `chaos::no_second_execution::seed_6` failed once, so more load on a machine is the wrong way to
a shorter job.

## Decision

- The `e2e` job is a matrix of three shards (`fail-fast: false`), each running the suite's third with nextest's
  `--partition count:<k>/3` at the same `--test-threads 2`, so the load on each machine does not rise. Every shard
  builds on its own runner and uploads its junit file as `junit-e2e-<k>`.
- `just e2e` passes its arguments to nextest, so `just e2e` alone is as before and a shard is
  `just e2e --partition count:1/3`.
- `just demo` runs in the first shard only: the demos do not depend on the shard.
- `count` deals the tests of the binary round robin in the order nextest lists them. Listing the three partitions of
  the 835 tests found 279, 279 and 277 tests, together the 835 of the whole list, each exactly once.
- The checks are named `e2e (1)`, `e2e (2)` and `e2e (3)` and no longer `e2e`. No file of the repository names the
  check; a required status check in the repository's settings that names `e2e` must be changed to the three.

## Consequences

- A shard takes about a third of the suite plus its own setup and build, which is expected to bring the job from
  about 21 minutes to about 10; the first runs of CI are where that is read off.
- Three runners build instead of one.
- A test added or removed moves the others between shards, because `count` deals by position. A test that fails
  in a shard is rerun by its name, not by its shard.
- A shard that fails does not cancel the others.

## Alternatives considered

- More test threads on one runner: raises the load per machine, the condition under which `seed_6` was seen.
- Two shards: about 14 minutes, still above the ten the plan of M2 set.
- `hash:` partitions: keep a test in its shard when others are added, at the price of an uneven split by chance;
  `count` is exactly even.
