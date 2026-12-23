# 1219. `ostrel migrate` attempts its first connection to the Backend again within a bound, and a refused connection names its cause

- Status: Accepted
- Date: 2026-12-23

## Context

`ostrel migrate` is a Job that is idempotent by definition and runs as a one-shot task before a rollout. Its first connection to the Backend is made by a brand-new process, which is where a transient failure is likeliest. During the first measurement on the deployed environment, one such connection failed with "the backend cannot be reached: cannot connect to Redis" while the cache was available; the command exited 1, the reset that ran it was fatal, and a whole cell of the measurement had to be run again. The message carried no cause, so the failure could not be told from a refused port, a reset connection or a timeout.

The spec says that `migrate` is idempotent and that it exits 0 on success, and says nothing about a first connection that fails once.

## Decision

- **The first connection of `ostrel migrate` is attempted up to five times**, waiting two, four, eight and sixteen seconds after the failures (thirty seconds in all), and fails with the last refusal when the fifth fails.
- **Only a Backend that could not be reached is attempted again.** An unusable setting, a missing section, a rejected certificate, a failed TLS handshake and an evicting Redis are the same on the next attempt and refuse at once.
- **Only the connection is attempted again.** The writing of the layout runs once, after the connection stands, and is never inside the retried step, so no step of a migration is entered twice. Each failed attempt is logged at `warn` with the attempt number, the wait and the cause.
- **The refusal names its cause.** `cannot connect to Redis` is followed by the Redis client's own message. That message holds the failure and not the address or the credentials of the url.
- **The nodes are not changed.** A node that cannot connect still refuses at once; its supervisor restarts it.

## Consequences

A transient failure of the first connection no longer fails a migration, and a failure that lasts is reported after thirty seconds with its cause. A Backend that is down makes `migrate` take thirty seconds longer to fail. The waits use the runtime's timer and are tested with paused time; Redis reads no `Clock`, so the `Clock` port is not involved.
