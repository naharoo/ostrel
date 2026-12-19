# 0921. A port fills the time seam with a manual clock the driver moves, and the driver line protocol carries no wait on time

- Status: Accepted
- Date: 2026-12-19

## Context

The scenarios order the conversation on conditions. A keepalive silence, a back-off or a detach grace is a quantity
of time, and a port that sleeps on a real clock would make a scenario wait that long or race it. ADR 0228 gave the
Rust SDK one injected time seam and an end-to-end party that opts into a manual clock; the same has to hold for every
port, and the runner has to be able to say "the timer is asleep, now move the clock".

## Decision

- **Every port reads time through one seam** with the shape of ADR 0228: a monotonic reading, a wall reading and a
  sleep that carries the typed name of the timer, lazy until first polled. The names are the Rust SDK's
  (`sdk-keepalive-silence` and the others), so a scenario names a timer the same way in every language.
- **The driver fills the seam with a manual clock** that stands still, counts per name the waits that began, are
  asleep and ended, and is moved only by the `advance` command, which answers once each timer it woke has ended (was
  polled to its end and counted) or been dropped.
- **`asleep` is a condition, not a delay**: it completes once `count` waits of that name are asleep, however long ago
  each began, or once `count` began since the last `advance` and none is asleep. A wait whose draw is zero is never
  asleep, so the command accepts "began and ended".
- **The jitter of a back-off is a fixed draw** the scenario sets (`jitter`), so a back-off ends at a moment the
  scenario can name. The default draw is zero.
- **The line protocol** is JSON lines, one command at a time identified by `id`, answered with `ok` or `err` in any
  order; the first line is `ready`; `quit` ends the driver; anything else on the standard output fails the scenario.
  The runner never sleeps, and a step bound decides only how soon a failure is reported.
- The commands that exercise the rpcs (start a call, serve, cancel, …) are the vocabulary a port implements; the time
  commands above are common to every port.

## Amendment (M9 9b review)

- The first text said `asleep` completes once a wait "began since the last `advance`". The clock never did that: it
  counts a sleeper of any age, and two scenarios (the held cancellations, which read `sdk-session-heartbeat` after an
  `advance`) depend on it. The documents were changed, not the clock: a sleeper that is still asleep is exactly what
  a scenario wants to be told about, and "began since" would make the heartbeat unreachable for a clock written from
  the text. `PROTOCOL.md` carries the exact rule.
- `advance` used to wake the timers and answer; the Rust run held only because the woken tasks and the reply writer
  shared one scheduler, which a Java or Node driver does not reproduce. It now answers once every timer it woke has
  ended or been dropped, which a port in any language can count and wait for. Scenarios read an absence after an
  `advance` from `waits` (the `ended` count), never from the absence of a frame.

## Consequences

- A port is not conformant until it has the seam; the cost is one interface and the discipline that nothing else sleeps.
- The scenarios can hold a half-open link silent, wait for the timer to be asleep and move the clock past it, which no
  real-time test can do without a flake.
- A driver is free to be asynchronous; the runner reads answers by `id`.

## Alternatives considered

- **Real time with generous bounds.** A scenario would be slow where a silence is long and wrong where a bound is short.
- **A time command that sleeps in the runner.** It would make the order depend on a delay.
- **A seam without names.** A scenario could not say which timer to wait for, only that something is asleep.
