# 0642. A housekeeping loop that is given up is counted, and the node drains and exits non-zero

- Status: Accepted
- Date: 2026-12-17

## Context

Each reaper kind and each sweeper family runs on a task of its own, started again when it panics, and given up
when it panics more than five times in a minute or ends while the node serves. Nothing counted a restart or a
give-up, and a node that gave a kind up only withdrew `tasks_running` from its readiness.

**What such a node reported on liveness, established by reading the code and a test that gives a kind up:**
`/livez` answers `200` unconditionally (`livez` in the ops port reads nothing), and `/readyz` answered `503` with
`tasks_running`. A node that gave a kind up therefore stayed live, was never restarted by a liveness probe, and
kept serving every call it could, with the passes of that kind (dispatch watchdogs, attempt leases, a sweep) done
by the other nodes only. In a one-node cluster nothing did them.

## Decision

- Two counters, as `[SD]` rows of the metrics table, both labelled `kind` and `node`:
  `ostrel_housekeeping_restarts_total` (a loop that panicked and was started again) and
  `ostrel_housekeeping_given_up_total` (a loop that was not started again, whether it panicked too often or
  ended while the node served). `kind` is the loop's own name, `reaper:<kind>` or `sweeper:<family>`, from the
  fixed set of kinds. A panic while the node is stopping counts neither.
- **Decision 42's default, built:** a node that gave a kind up drains and exits non-zero, so its supervisor
  replaces it. The node records the first kind given up, flips its own shutdown, drains as for a stop signal, and
  ends with `StartupAbort::HousekeepingGivenUp`, which the command reports on the error stream and leaves as
  exit code 1. Readiness is withdrawn first, as before, and stays withdrawn through the drain.
- **Only the give-up that ends the serving ends the node with the abort.** A kind given up while the node drains
  for a stop signal (through the ready grace, or while connections are awaited) is counted and logged, and the
  node exits as a stop does, with code 0: the drain was not caused by it. A node asked to stop that already has
  a kind given up when it is told reports the give-up, as the abort that names the first kind given up.
- `/livez` is not changed: a node that is draining and about to exit is live, and what it answers in the
  meantime matters less than that it ends.

## Consequences

- A defect that panics a loop at every start now ends the node in under a minute, where it used to leave a node
  that was live and half-working. A cluster whose every node hits the same defect restarts all of them; that is
  the supervisor's backoff to handle, and visible by the counter.
- A one-node cluster's node ends instead of serving without its watchdogs. The maintainer may choose otherwise:
  keeping the node serving and not ready is the previous behaviour and one branch of the code.
