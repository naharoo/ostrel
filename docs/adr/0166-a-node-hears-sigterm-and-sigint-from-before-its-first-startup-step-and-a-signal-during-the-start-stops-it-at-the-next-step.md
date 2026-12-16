# 0166. A node hears SIGTERM and SIGINT from before its first startup step, and a signal during the start stops it at the next step

- Status: Accepted. Amended by [0544](0544-a-signal-before-the-handlers-are-installed-does-nothing-to-a-node-that-is-the-first-process-of-its-container.md)
- Date: 2026-12-07

## Context

The node installed its signal handlers when the future that waits for them was first polled, which is after the node was ready. A `SIGTERM` sent between the node answering `/readyz` and that first poll, or at any time during the start, met the default disposition: the process died undrained with its node lease left live for `LEASE_TTL`. The deployment-runtime spec says what a drain does on `SIGTERM` and is silent about a signal during the start. The integration test that signals as soon as `/readyz` answers lost this race intermittently.

## Decision

- The handlers for `SIGTERM` and `SIGINT` are installed by the call that creates the shutdown, which the `serve` and `dev` subcommands make before they take the first step of the start. A handler that cannot be installed is handled as before: logged, and that signal never drains the node. When both are installed the node logs `this node listens for SIGTERM and SIGINT`, which is also what a test waits for before it signals.
- The start checks whether the shutdown was asked for after every step (config, client auth, Backend and layout, lease, contracts, and before each port it binds, and before it is ready). A shutdown asked for stops the start at the next check: the node gives back what it took (see [ADR 0167](0167-a-node-that-does-not-run-gives-back-the-lease-it-took.md)), logs `this node was stopped while it started`, and exits zero. A shutdown asked for after the node is ready drains it as before.
- A step that is waiting (a Backend call, a bind) is not interrupted: the signal is noticed when it returns.

## Consequences

A signal sent at any moment after the process says it listens ends in exit code zero and no live lease. A node whose startup is slow stops at its next step rather than at once. The shutdown is polled with a no-op waker during the start and with the real one afterwards, which is correct for every future that registers the waker of its latest poll.

## Alternatives considered

- Race the whole start against the shutdown and drop it: it cancels a step in the middle of a Backend write and cannot say what was taken.
