# 0523. The Backend error of the completeness scenario is a Redis that cannot be reached, so no step waits out a command timeout, and what 0507 did not fix is said

- Status: Accepted. Amends [0507](0507-the-samplers-deadline-is-a-wait-of-its-own-that-runs-through-every-wait-and-a-turn-the-backend-does-not-answer-by-the-deadline-of-its-ask-is-dropped.md)
- Date: 2026-12-15

## Context

[0507](0507-the-samplers-deadline-is-a-wait-of-its-own-that-runs-through-every-wait-and-a-turn-the-backend-does-not-answer-by-the-deadline-of-its-ask-is-dropped.md) fixed the Backend call that never answers and could not reproduce the stall of a node's sampler it had seen after the harness held and released a node's Redis relay; it named as not ruled out a call that outlasts the command timeout after a reconnect while the scenario bounds its wait at the same duration. The completeness scenario produced its Backend error by holding the relay until `redis_command_timeout`, which it set to `GRACE`, the bound its own waits fail at, and its sampler wait ended in `.ok()?`, hiding which inner wait failed.

## Decision

The scenario no longer holds a relay and no longer waits out a timeout. The relay of node 0 is pointed at no Redis and its open connections are cut, so the next read of a call fails at once as a Backend error the node counts; the relay goes back to its Redis once the read has failed. `Proxy::backends` returns what the relay goes to, so it can be restored. The scenario stops setting `redis_command_timeout`, so the harness default, out of reach of every wait of the scenario, applies. The waits of the step are `bounded` with a name, the read, the count and the sampler waits propagate their errors with `?`, and a failure names the wait.

This is what removes the shared bound the 0507 note named. 0507 itself did not fix the stall: it removed one mechanism by holding it open and left the other not ruled out; this removes the scenario's way of reaching it. The mutation shows the step tests something: without the cut the read succeeds and the scenario fails.

## Consequences

No step waits a command timeout. A cut counts as a Backend error: measured, the node's counter shows it. A held relay is still used by other scenarios, each of which follows its hold with waits that name themselves.
