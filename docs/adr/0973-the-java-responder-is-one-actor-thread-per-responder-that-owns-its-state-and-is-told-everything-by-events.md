# 0973. The Java responder is one actor thread per responder that owns its state and is told everything by events

- Status: Accepted
- Date: 2026-12-20

## Context

The Rust responder is one task whose `select!` loop owns the registrations, the attempts and the Session, and wakes on a frame, a finished handler, a timer or a shutdown ([spec 23](../spec/23-edge-grpc.md)). Java has no `select!`. Handlers run on threads of their own and call back into the runtime (`Ctx#progress`, the credit of a stream), the stream of a Session is read by gRPC callbacks, and every wait the responder makes is a timer of the injected clock ([0962](0962-every-read-of-the-time-and-every-wait-of-the-java-sdk-goes-through-one-seam-a-test-moves-by-hand.md)).

## Decision

**One thread owns the state.** A responder runs one virtual thread, the *actor*, that alone reads and writes the registrations, the attempts and the Session. Everything else only posts an event to its queue:

| Source | Event |
|---|---|
| a frame, or the end, of the Session stream (read by one more virtual thread) | `Frame`, `StreamEnded` |
| a handler that returned or threw | `Finished` |
| a timer of the `Time` seam | `Due`, carrying the slot and the generation the timer was armed for, so a timer that was replaced is ignored |
| `Ctx#progress`, a stream credit | `Wake` |
| `Responder#shutdown` | `ShutdownRequested` |
| the token the client holds, fetched off the actor | `TokenFetched` |

The loop is the Rust loop: at the top of each turn it applies what is due (drain, results the node asked for again, writes owed), arms the timers it needs, then takes one event. A timer is armed once for the moment it is due and is replaced only when that moment changes, so `asleep` of a wait is 1 while it is pending and a wait that is due at once begins and ends without being asleep. Each tick of the heartbeat is a fresh wait named `sdk-session-heartbeat`, as the Rust interval is.

**Handlers run on virtual threads**, one per attempt, started by the actor. A handler is never stopped by force for its deadline or a cancel: it is told through its `Ctx` and decides how to wind down. Only a drain timeout stops one for good, which interrupts its thread and discards what it returns.

**The surface.** Public, in `io.github.naharoo.ostrel.sdk`: `Ctx`, `Identity`, `Attributes`, `AttributeValue`, `Cancelled`, `ForwardedToken`, `HandlerEntry` (a final class with the four factories and the four functional interfaces their methods have), `HandlerException`, `Handlers`, `HandlersException`, `Serve` (the builder: `group`, `only`, `capacity`, `drainTimeout`, `label`, `responderLabel`, `andServe`), `Responder` (`ready()`, `ended()`, `shutdown()`, `close()`) and `ServeException`. `Ostrel#serve(Handlers)` returns the builder, and `Serve#start()` starts the actor and answers the `Responder`; `Serve#run()` is `start()` and a wait for `ended()`.

`Handlers.forContract` and the other builders throw `HandlersException` (unchecked) at the call, where Rust returns the error from `run`: a generated `handlers()` declares no checked exception, and an op that does not parse or is handled twice is a fault of the program that is better met where it was written. `Serve#run` and `start` throw `ServeException` for a registration the program declared wrongly, before anything is sent, as Rust's `run` does. Both carry the Rust message of the case.

**Where Java differs from Rust, and why.**

- A Rust `Ready` is a one-shot future; here `Responder#ready()` is a `CompletableFuture<Void>` that completes once the node holds every registration and fails with the `ServeException` the responder ended with when it ended first.
- Rust's `run_until(future)` is `Responder#shutdown()`, which is idempotent: draining begins on the first call and the later ones change nothing.
- The ops of a registration go in the order of `OpId`'s `Ord` ([0964](0964-the-java-runtime-follows-the-codegen-contract-where-it-and-the-first-surface-differ-and-the-gateway-proto-is-copied-as-it-is.md)): the package as a whole string, then the service, then the method. The labels, the metadata and the attributes are ordered by whole name, and every collection that feeds the wire is a `TreeMap` or a sorted list; the wire maps are filled in that order, which protobuf-java keeps.
- An attempt, a registration and a call id are listed in the order Rust lists them (`call_id` text, `branch` text, attempt number), never in the order a hash gives.

## Consequences

State needs no lock and no test needs a sleep: a test posts events and reads the frames written, and moves the clock by hand. A handler that blocks forever holds only its own thread; the drain timeout ends the wait for it. The cost is one more thread than Rust has tasks per Session (the reader), and a queue whose depth is bounded by what the node and the handlers can post between two turns of the actor; the Session link keeps Rust's rule that a write never waits, so a node that stopped reading is left.

What would change this: a transport whose callbacks may run the loop directly, or a handler model that is callback-based instead of blocking.
