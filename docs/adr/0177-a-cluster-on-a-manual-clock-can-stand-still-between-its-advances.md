# 0177. A cluster on a manual clock stands still between its advances

- Status: Accepted. Amends [0096](0096-the-end-to-end-harness-a-manual-clock-typed-config-and-the-frames-a-scenario-writes.md), [0110](0110-an-advance-of-the-manual-clock-reaches-every-node-before-the-harness-returns.md), [0131](0131-a-node-moves-its-own-clock-before-the-time-its-scripts-hand-the-backend.md)
- Date: 2026-12-08

## Context

The end-to-end harness's manual clock is the system clock plus an offset a scenario adds to. Time still flows
between advances, so a rule that depends on a duration (the second a retry keeps the Session that failed away,
the wait of a retried throttle, the lifetime of a token) cannot be shown without a race against real time. After
[ADR 0176](0176-the-clock-port-also-waits-so-that-a-test-holds-every-duration-a-node-waits-on.md) a node waits on
and reads its injected clock for those durations; the harness needs a clock that gives a scenario sole control.

## Decision

- A cluster on a manual clock (`ConfigOptions::manual_clock`) has a clock file that records the time the clocks start
  at, which is the time the file was made. A node process reads that time plus the offset it has adopted from the file,
  as the time its scripts hand the Backend and as its own local clock, and the time never moves between advances. There
  is no flowing mode and no option for one.
- The end-to-end node binary installs that clock as the local clock of every node clock of the process
  (`forced_refresh::install_local_clock`, in the `test-clock` build only); `NodeClock::sync` honours it in place of
  the clock it is given. `ostrel serve` never installs one.
- A sleeper on the file clock ends when the process adopts an offset that reaches its instant.
- A scenario crosses a duration by `advance_clock`, placed after the condition that makes the advance meaningful was
  observed (the failed attempt recorded, the retry queued, the first ask counted). What a clock that stands still never passes by
  itself: the second a retried invocation is kept from the Session that failed (the scenario waits until the retry is
  queued, then advances past it), the window of Backend time between two progress frames of a stream, the wait of a
  throttle at admission, the backoff of a retry. The access tokens of a scenario that moves the clock live longer
  than the sum of its advances, or the scenario is about the tokens and says so.
- A due entry that a reaper claims and does not handle (the handler failed, or the pass had no time left in its
  handling window) stays hidden for the claim ttl of Backend time, which a standing clock passes only when a scenario
  advances it. Nothing then moves the call, and the scenario stalls. Each such entry is logged at warn, a failure by
  its own line and a deferral by one line of the pass naming the kind and the entries, and the message of every
  stalled wait of the harness (`Stalled`) appends the latest ten warn and error lines the nodes of the scenario
  printed, so that the stall names the entry. A scenario whose stall names one asks what made the handler fail or
  the pass run out of time; it does not advance the clock to get past it.

## Consequences

The 14 scenarios that stalled when the stand-still clock was tried as the default were each adapted by reading what they
waited on real flow for (`retention`, `progress`, `capacity`, `quotas`, `retries`, `handler_trait`, `broadcast`). Three
show the rules the stand-still clock makes provable: `quotas::a_policy_that_retries_throttled_waits_a_rate_quota_out_by_the_clock_and_asks_the_backend_once_more`
(the wait of a retried throttle, which the clock alone ends), `retries::a_retry_in_a_group_of_two_responders_runs_on_the_responder_that_did_not_fail`
(the second a retry keeps the Session that failed away) and the `token_endpoint` scenarios (a token whose hour the
scenario crosses by one second of clock). The `retry_after` of a throttle is therefore read exactly against the wait it
was spent for (`Wait::of`), with no real-time tolerance. The
admission reads the clock once before each try and counts both the time spent and its wake-up from that reading, so an
advance that lands while the Backend call is held is not lost.

The `test-clock` feature is turned on for `ostrel` by the e2e crate, so a workspace build carries it. The `lint`
recipe therefore also lints `ostrel` alone (`cargo clippy -p ostrel`), the one build in which nothing of the workspace
enables the feature, so the product that ships is compiled without it on every gate.

## Alternatives considered

Keeping the flowing clock beside the one that stands still: rejected, since time that flows between advances is real time again
and no scenario can then order two events by it.
