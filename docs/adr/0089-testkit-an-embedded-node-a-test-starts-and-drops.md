# 0089. Testkit: an embedded node a test starts and drops, on its own clock and ports

- Status: Accepted. Amended by [0091](0091-an-embedded-dev-node-refuses-a-public-bind-itself.md) and [0111](0111-the-node-that-admits-a-call-dispatches-it-and-the-watchdog-is-for-the-node-that-died.md), [0431](0431-the-control-flags-of-adrs-0086-and-0089-are-the-ones-adr-0414-replaced.md)
- Date: 2026-12-05

## Context

[§30.10](../spec/30-sdks-codegen.md) has `ostrel-testkit` start an in-process node with the in-memory Backend, permissive auth and a manual clock option, with helpers to register handlers and assert calls. A node of the `ostrel` crate binds the ports its config names, reads the system clock and tells nobody which addresses it took, so two tests of one process, or two test processes, could neither run side by side nor learn where their node listens. The crate rules let only `ostrel-e2e` depend on `ostrel`, where the node is built, so the testkit could not start one without wiring a second composition root that would drift from the real one.

## Decision

**The testkit runs the node `ostrel dev` runs.** `dependency-rules.toml` gains `ostrel` in the `may_depend_on` of `ostrel-testkit`, which the maintainer approved as this one edit; nothing else of the rules changed and `just arch` accepts the edge. The node is the one `ostrel::node` builds, through an `Embedded` start beside `Serve` and `Dev` in `Start`, which differs in where the clock and the ports come from and in printing no banner. No rule of a node lives in the testkit.

**Seams in `ostrel`, each the smallest hook.** `DevSettings::on_free_ports` sets every bind to port zero and keeps the loopback hosts, so a dev node still binds nothing else. `Embedding` carries a `Clock` in and the bound addresses out: the node reports them once, when it is ready, and a node that aborts before reports none, so its receiver closes. `backend::open_on` takes the clock the in-memory Backend reads; the Backend and the node clock are driven by the same one, and the manual clock is the `ManualClock` of `ostrel-backend`, not a second one. The wall clock access tokens are checked against stays the system's: a token's life is not a call's deadline.

**The public shape.** `Node` starts on the system clock (`start`), on a manual clock it returns (`start_with_manual_clock`) or on settings the test holds (`start_on`); `push` goes through the control port, the way `ostrel contract push --control` does; `client` and `client_as` connect through the data listener and are admitted under any `client_id`; `Responder::start` runs a `Serve` that the test built through the public `Client::serve`, so the testkit follows that API instead of copying it; `CallLog` records what a handler saw and lets a test await it; `within` bounds a wait and names what stalled, and every wait of the testkit goes through it. An integration test of `ostrel-sdk` uses the testkit, because a unit test of the sdk would link a second copy of it.

**The node runs on a thread and a runtime of its own.** Its startup future is not `Send`, and a test's runtime ends with the test.

**Lifetime: an explicit `shutdown` and a drop guard.** `shutdown` stops the node and waits until its ports are released, and reports how it ended. Dropping the node does the same and ignores the answer, so a test that fails before it can shut the node down still leaves its ports free for the next test.

## Consequences

A test starts a node, pushes a contract, serves a handler and calls it in a few lines, and two nodes of one process do not collide on ports or on metrics, because a node keeps its metrics on its own registry and installs no global subscriber.

**A node runs its six reapers concurrently.** Building the testkit found that `housekeeping_loops` awaited the reaper loops one after another, and the first (`NodeLease`) ends only when the node stops, so the `Dispatch` watchdog and the attempt lease, stop grace, queue and call deadline reapers never ran: no call was dispatched and no deadline was enforced by the node. Every test of the node went through a startup or a drain and none through a call, which is how it was missed. They are joined now, and a test drives them through a node: a call nobody serves ends `NO_RESPONDERS`, and a running call ends `DEADLINE_EXCEEDED`.

**A call on a manual clock needs the clock moved.** A node dispatches a call a dispatch grace of its Backend's time after admitting it, and polls in real time, so `drive::advancing` steps the manual clock while a test waits and fails naming the wait. Setting a small grace in the testkit's settings was the alternative; it would test a node that differs from the one a user runs.

The testkit depends on the whole `ostrel` crate and so on every adapter. Only the integration tests of the crates allowed to dev-depend on it pay for that.

What stays open is in `DEFERRED.md`: a push does not sync the pushing node (the testkit follows it with a `check`, which does), and a responder has no signal that it is registered.

## Alternatives considered

- **A second composition root in the testkit.** It would drift from the node it is meant to stand in for.
- **Moving the node out of `ostrel` into a crate the testkit may depend on.** A larger change to the crate layout for one consumer.
- **A `Node` method that serves handlers.** It would not use the node, and a method that ignores `self` reads as if it did.
