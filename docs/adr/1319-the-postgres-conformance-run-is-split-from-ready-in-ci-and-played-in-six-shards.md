# 1319. The Postgres conformance run is split from `ready` in CI and played in six shards

- Status: Accepted
- Date: 2026-12-24

## Context

`just ready` ran in 1431 s on the milestone's branch when the Postgres Backend's conformance binary held 1744 tests,
each of the six variants starting its own containers, and the binary grows with every stage that builds more of the
catalogue. The CI job `ready` has a timeout of an hour and also runs the workspace's formatting, lints, tests, docs and
dependency checks, so a run that doubles would reach the timeout and make every change wait for the slowest part.

## Decision

- **CI plays the conformance binary of `ostrel-backend-postgres` apart from `ready`**, in the job
  `conformance-postgres`: six shards, each calling `just conformance-postgres-shard <n> 6`, which runs the binary with
  nextest's `--partition count:<n>/6`. The recipe holds the flags; the workflow holds only the shard number.
- **`just ready` stays whole on a developer's machine.** The `test` recipe leaves the binary out only where
  `OSTREL_POSTGRES_CONFORMANCE_IN_SHARDS` is set, which the workflow sets for the job `ready` alone. The unit tests of
  the crate (`src/*_test.rs`), the other adapters' conformance runs and every other test stay in `ready`.
- **Six shards**, measured on the development rig (12 CPUs for the Docker VM, tests in the Postgres containers it
  starts): one sixth of the binary, 291 tests, took 224 s with four test threads, the thread count of a hosted
  runner of a public repository (the repository is public; a private repository's runner has two vCPUs, and the
  sizing would then need the measurement redone); a quarter, 436 tests, took 316 s with four threads and 238 s with twelve. The whole binary is the sum, about
  1340 s with four threads. A hosted runner is slower than this rig by a factor not measured here; at three times the
  measured 224 s a shard still runs in about eleven minutes, and the job's timeout of 30 minutes covers a cold build
  of the crate and its dependencies, which the shards share through one cache key. Fewer shards would leave the
  slowest with little margin under 15 minutes; more would spend a cold build on each.
- The shards split by count, which balances the number of tests (290 or 291 in each of six) and not their durations;
  one shard was timed at each count, so the spread between shards is not measured. A shard that is persistently
  slower is a reason to change the count, not the split.

## Consequences

- The shard count is written twice in the workflow (the matrix and the recipe's argument), once in the job's name, and
  here; a change of count changes all of them.
- The job `coverage` still runs the whole suite under instrumentation, the Postgres binary included, inside its hour;
  it will need the same split, or an exclusion, before the binary doubles.
- A pull request needs the six `conformance-postgres` jobs green as well as `ready`; a branch protection rule that
  names `ready` alone does not require the conformance run, and the maintainer decides whether to add them.
