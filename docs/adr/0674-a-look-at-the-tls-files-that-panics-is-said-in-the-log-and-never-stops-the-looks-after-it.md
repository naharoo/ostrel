# 0674. A look at the TLS files that panics is said in the log and never stops the looks after it

- Status: Accepted. Amends [0588](0588-the-tls-files-of-a-port-are-read-on-a-blocking-thread-and-a-look-that-is-still-going-on-is-not-begun-again.md)
- Date: 2026-12-17

## Context

[0588](0588-the-tls-files-of-a-port-are-read-on-a-blocking-thread-and-a-look-that-is-still-going-on-is-not-begun-again.md) does not begin a look while one is going on, with a flag set when a look begins and cleared when it ends. A look that panicked on its blocking thread never cleared it, so no look was begun again, the port never reloaded, and nothing was logged, because the task's result is dropped.

## Decision

- The flag is cleared by a guard that runs when the look ends however it ends. The count of looks that ended does not count a look that panicked.
- The blocking thread catches the panic of a look and says it in the log, at ERROR, on the subscriber of the task that began it; the port keeps serving with the acceptor it holds and the look after the next wait is begun.

## Consequences

A bug in reading or building the material costs one look, not every later one.
