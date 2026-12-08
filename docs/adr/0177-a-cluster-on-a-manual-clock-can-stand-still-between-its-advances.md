# 0177. A cluster on a manual clock can stand still between its advances

- Status: Accepted
- Date: 2026-12-08

## Context

The end-to-end harness's manual clock is the system clock plus an offset a scenario adds to. Time still flows
between advances, so a rule that depends on a duration (the second a retry keeps the Session that failed away,
the wait of a retried throttle, the lifetime of a token) cannot be shown without a race against real time. After
[ADR 0176](0176-the-clock-port-also-waits-so-that-a-test-holds-every-duration-a-node-waits-on.md) a node waits on
and reads its injected clock for those durations; the harness needs a clock that gives a scenario sole control.

## Decision

- `ConfigOptions::frozen_clock`, with `manual_clock`, makes the cluster's clock file hold the time the clocks start
  at. A node process then reads that time plus the offset it has adopted from the file, as the time its scripts hand
  the Backend and as its own local clock, and the time never moves between advances. A cluster without the option
  keeps the flowing clock.
- The end-to-end node binary installs that clock as the local clock of every node clock of the process
  (`forced_refresh::install_local_clock`, in the `test-clock` build only); `NodeClock::sync` honours it in place of
  the clock it is given. `ostrel serve` never installs one.
- A sleeper on the file clock ends when the process adopts an offset that reaches its instant.
- The option is opt-in. Making a frozen clock the default is not done here: it was tried on the whole suite and 14
  scenarios stalled at their bounds or ended unauthenticated (in the modules `progress`, `broadcast`,
  `handler_trait`, `capacity`, `quotas`, `retries` and `retention`); the causes were not all diagnosed, and a
  large `advance_clock` now also expires the access tokens of the test's own clients, which the SDK renews on its
  own clock.

## Consequences

A scenario that must hold a duration still opts in and advances explicitly. The 14 scenarios are named in the
report of the work package that made this decision and are not yet adapted.

## Alternatives considered

Freezing every manual-clock cluster at once: rejected for now, since it leaves the suite red until each of the 14
scenarios is rewritten.
