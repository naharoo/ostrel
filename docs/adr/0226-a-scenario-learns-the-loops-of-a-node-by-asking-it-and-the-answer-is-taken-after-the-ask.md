# 0226. A scenario learns the loops of a node by asking it, and the answer is taken after the ask

- Status: Accepted
- Date: 2026-12-11

## Context

A scenario of the end-to-end suite moves the manual clock of a node while the loop that must act on the move is asleep ([ADR 0177](0177-a-cluster-on-a-manual-clock-can-stand-still-between-its-advances.md)), and reads what a node did from the loops it announces ([ADR 0221](0221-the-ticks-of-the-reapers-and-the-sweepers-wait-on-the-clock-port.md)). The node told it by a thread that wrote the announced loops to a file every 5 ms, and a second thread read the offset file of the clock every 5 ms and spun on the forced refresh. A read of that file can predate the event the scenario just caused: the file holds what the thread saw at its last turn, so "the wake was served" and "the node handled the notification" cannot be read, and an absence read behind such a fact proves what the Backend refuses and not what the node did. A mutation that made the wake of waiting calls dispatch calls in `BACKOFF` left four scenarios green for this reason.

## Decision

A fact about a node's loops is read by asking the node, and the node answers from state it reads after it received the ask.

- **The probe.** The end-to-end node binary (never `ostrel serve`) binds a TCP listener on `127.0.0.1:0` when it follows a manual clock, writes the port it was given to the file `clock-probe-<launch token>` beside the offset file (written whole, by rename), and serves it from a thread that blocks in `accept` and one thread per connection that blocks in `read`. No thread of the probe polls; the one cadence this change leaves in a node is the look of a paused Backend call at its release, which is recorded in [ADR 0227](0227-the-wake-of-waiting-calls-is-a-named-loop-and-the-steps-without-a-loop-are-counted.md).
- **`loops`.** A line `loops <launch token>` is answered by the loops the process announces and the counted steps it has taken (ADR 0227), read after the line was read, then the connection is closed. A probe answers only an ask that names its own launch and refuses any other with `refused <line>`: the file of a dead launch stays behind, and another node of the same test binary may be given its port. A reader that causes an event and then asks reads a state at or after the event: the announcement of a loop going to sleep or being woken, and the count of a step, are made synchronously by the code that does it.
- **`advance`.** A line `advance` says that the offset file changed. The node reads the file, adopts a new offset, waits on a condition variable for the forced refresh of its clocks (not by spinning), and acknowledges the offset in the acknowledgement file as before. The file stays the record of the clock for a node that starts later; the message replaces the 5 ms look. A node writes its port file before it first reads the offset file, so a move made after the port file exists is messaged, and a move made before it is read by the node itself.
- **The scenario's side.** `Cluster::move_clock` writes the file and then sends `advance` to every running node without waiting for an answer (a node whose Backend is held cannot answer); a refused nudge means the node may be ending (its probe closes before its process is gone, and the node binary keeps the probe until the process exits), so the move waits, bounded by the suite's `GRACE`, for the process to be gone and fails only if it is still running. Every `until_*` helper asks `loops` at each evaluation of its predicate, on a thread of the blocking pool, with a read bound no longer than the failure bound of the wait that asks (a blocking read cannot be cancelled by the wait's timeout); the test-side wait keeps its 50 ms cadence, which only decides how soon a condition is noticed and never which of two events comes first, because each ask is answered after it was sent.
- **Without `test-clock`** a node announces nothing, counts nothing and starts no probe: the cost is none.

## Consequences

- The 5 ms publisher thread, the offset follower and its spin, and the loops file are gone. A scenario can assert that a node has taken a step that it caused, and read an absence behind it.
- A node that ended answers nothing: an ask of a dead node fails, and `until_*` helpers skip the nodes that are not running as they did.
- Existing helpers keep their meaning; they read the same predicates over an answer instead of a file.

## Alternatives considered

- **Publish synchronously from the loop that changed.** Every announcement would write a file; that moves the cost into the node's loops and still gives the reader no way to know the write happened after its own action.
- **A sequence number the node bumps and the scenario waits on.** It needs a channel to read the number through, which is the probe; the counted steps of ADR 0227 are that idea for the steps that have no loop.
- **A Unix socket.** The path of a temporary directory can exceed the length a socket path may have.
