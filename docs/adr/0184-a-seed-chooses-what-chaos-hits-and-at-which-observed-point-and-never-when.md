# 0184. A seed chooses what chaos hits and at which observed point, and never when

- Status: Accepted
- Date: 2026-12-09

## Context

M2 is accepted when no `AT_LEAST_ONCE` call is lost whatever dies. A scenario that kills a node, kills a responder or loses a notification at a point of a call's life must find the same behaviour on every machine and at every load, and a failure must be replayable. Real time cannot choose the point: the same run would hit a different state on a loaded runner. A point that only a notification, a Backend call or a process can reach is also out of reach of a client: the admitting node dispatches within the task that admitted the call, and the Backend's notifications are lossy by design, which no harness call could drop.

## Decision

**What a seed decides.** A seed chooses what is hit (which node, which responder, which kind of notification) and at which ordered point of the scenario, a condition the test observed: "the call is admitted and its dispatch held", "the attempt is claimed and running", "the result was written and its notification dropped". It never chooses a time. `ostrel-e2e`'s `chaos` module holds the source: splitmix64, whose algorithm a unit test pins with its reference outputs, so that a seed means the same schedule for ever; a draw is the remainder of one output over a fixed list of choices (`which_of`, `at_which_of`); the schedule (the seed and every draw, in order) is part of every failure message.

**Which seeds run, and replay.** Each chaos scenario runs a fixed list of committed seeds (`chaos::SEEDS`), one nextest case per seed, named for the seed. A test asserts that the committed seeds choose every point, every victim and every fault the scenario draws. Every seed passes; a failing seed is a defect report. `OSTREL_CHAOS_SEED=<n>` replaces the seed of every case with `n`; the test reads it once in its own setup and passes the seed down, and no global state holds it.

**The notification seam.** The node binary of the harness (`ostrel-e2e-node`), and no other, installs an `Interference` (`ostrel::node::interference`) into the Backend every node of its process opens: the Backend's subscription drops the notifications it says, and a Backend method it says is held before the call reaches the Backend, so that it never answers. The harness arms a node by writing `chaos-<pid>.arm` in its cluster's directory (`drop <Kind>`, `hold <method>`), and the node appends `dropped <Kind>` or `held <method>` to `chaos-<pid>.ack`, which the scenario waits on, so that "the notification was lost" is a condition observed. A directive applies to every notification of the kind while it stands, not to the n-th: which of several notifications reaches a node first is an order a scenario cannot fix.

**Why production cannot reach it.** `install` exists only in a build of `ostrel` with the `chaos` feature, which only `ostrel-e2e` enables; the `ostrel` binary never calls it, and no config key or environment variable reaches it. In a build without the feature the two hooks in the Backend answer "deliver" and "do not hold". Where the workspace builds with all features the code is present and nothing installs it: the tests of `interference` show that with nothing installed every notification is delivered and no call is held. The environment variable the harness node reads (`OSTREL_E2E_CHAOS_DIR`) is read by `ostrel-e2e-node` alone.

**What the scenarios leave on the runtime's clock.** The poll that recovers a dropped notification, `housekeeping.poll_interval`, runs on the runtime's clock and not on the Backend's, so a scenario that depends on it leaves it at its short default and says so. An invoke keepalive reads the call again, so a scenario about the poll configures the keepalive out of reach.

## Consequences

- A later scenario (a duplicate, a quota, a collect policy, a lost cancel notice) adds a point and a draw on the same source and arms the same seam; `docs/TESTING.md` says how.
- A hold is a call that never answers on a node the scenario then kills: it models a node that dies between two steps, not a call that fails.
- The seam adds two small hooks to the node's Backend wrapper in every build, and the `ostrel` crate a dependency on `futures-util`, already in the workspace.
- The committed seeds cover each point and victim once or more, and not the whole grid: a seed that fails belongs to a point, not to a complete matrix.

## Alternatives considered

- **A seed that chooses a delay.** Rejected: it is the real-time dependence the skill forbids.
- **A decorator of the whole Backend in the harness.** Rejected: about forty methods of forwarding that must follow every change of the port, to add one filter and one hold.
- **Dropping the n-th notification.** Rejected: which notification arrives n-th at a node is not an order a scenario can fix.
- **A config key or an environment variable of the `ostrel` binary.** Rejected: it would put a way to lose notifications in the production binary.
