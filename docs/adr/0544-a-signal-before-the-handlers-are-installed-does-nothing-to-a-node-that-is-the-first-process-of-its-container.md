# 0544. A signal before the handlers are installed does nothing to a node that is the first process of its container

- Status: Accepted. Amends [0166](0166-a-node-hears-sigterm-and-sigint-from-before-its-first-startup-step-and-a-signal-during-the-start-stops-it-at-the-next-step.md)
- Date: 2026-12-16

## Context

The `[SD]` sentence of the start sequence says that a signal arriving before the handlers are installed meets the default disposition, which ends the process. In the image `ostrel` is PID 1 of its namespace, and the kernel drops a signal sent to that process unless it has a handler for it.

## Decision

The sentence says what is true: for the first process of a PID namespace such a `SIGTERM` does nothing and the orchestrator ends the container with `SIGKILL` at the end of the grace period, with nothing taken. The handlers are installed when the argument of `serve` is evaluated, before the config is read and the Backend is connected, so the window is argument parsing, telemetry and the runtime: milliseconds. No code changed. The node spawns no subprocess, so being PID 1 needs no reaping.

## Consequences

An unpinned fact: no test starts a process and signals it inside that window; `both_handlers_are_installed_when_the_node_starts_listening_and_not_when_the_wait_is_first_polled` pins that installation happens when `terminated()` is called, and `run_decorated` calls it as an argument before `serve_decorated` reads anything.
