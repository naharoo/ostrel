# 0084. The Rust SDK's responder runtime and the handler trait: what a responder promises, and what it never says

- Status: Accepted. Amended by [0087](0087-one-session-for-every-contract-a-responder-serves.md): one Session carries the registrations of every contract a responder serves, where the first paragraph of this decision kept one Session per registration; the rest of this ADR stands. Amended by [0093](0093-responder-runtime-a-token-fetch-that-never-answers-and-an-unauthenticated-that-repeats.md): a token request that never answers, and an `UNAUTHENTICATED` that repeats. Amended by [0916](0916-the-text-that-and-serve-and-the-streaming-and-broadcast-stubs-made-stale-is-marked-superseded-not-rewritten.md): a responder program declares one registration per contract on one Session
- Date: 2026-12-05

## Context

[§30.7](../spec/30-sdks-codegen.md) gives the shape of `ostrel.serve(...)` and the handler trait, and
[§18](../spec/18-responders.md) the protocol the runtime speaks. The caller half of `ostrel-sdk` is
[ADR 0080](0080-rust-sdk-caller-runtime.md); the node's end of the Session is
[ADR 0075](0075-core-responder-sessions-and-completion.md) and [ADR 0079](0079-grpc-edge-for-responders.md).
Between them the documents leave open, or leave to the SDK, everything below, and a wrong choice either runs an
op twice, loses a result, tells a caller what a handler said in confidence, or takes on more invocations than the
responder holds.

Two decisions were made before this one and are carried out here. **The handler trait is emitted with the
responder runtime**, not with the codegen of M1-37: every method of it takes a `Ctx`, which the runtime owns and
M1-37 could not name. **One union serves both sides**: [ADR 0083](0083-sdk-interruptions-for-unsent-calls-and-unreadable-results.md)
made each op's error union exactly its declared errors, so a handler returns the type a caller decodes and no second
union is generated.

## Decision

**A responder is one Session with one registration.** `Client::serve(handlers)` registers the ops of one contract
in one group; a process serving two contracts or two groups runs two. [§30.1](../spec/30-sdks-codegen.md) says one
Session per process, [§18.1](../spec/18-responders.md) says a process registers several times: this release keeps
the registration and the Session together, so each can be resumed, drained and failed without the other.
`Handlers::and` joins the handlers of the several services of one contract, and refuses two contracts.

**The group and the capacity have no default.** A responder that serves in a group nobody chose, or that takes on a
number of invocations nobody counted, is the surprise this project refuses by name; both are errors at `run()`, before
a frame is sent, with every other setting (`only`, labels) checked in the same place and the first mistake reported.
`drain_timeout` has a default of 30 s: it is SDK-local and bounds a wait, so no value of it weakens a guarantee.
`only` can only name ops that have a handler, once each.

**Credits are granted up to what the capacity leaves, and never past it.** A credit is a promise to take one
invocation. The responder grants `capacity − attempts in flight − credits the node still holds`, counts a grant as
held by the node from the moment it is sent, and lowers the count with each invocation that arrives. An attempt is in
flight until the node says it is over — its result accepted, refused for good, or its attempt `GONE` — so an attempt
whose handler finished but whose result nobody accepted still holds its credit. A new Session starts at zero held:
credits are kept per node. A responder that is draining grants none. An invocation that arrives with no credit
held ends the responder as a violation: a node that sends it breaks the rule that load follows free capacity.

**What a handler's failure says to the node is fixed text, never what the handler said.** A panic is
`RESPONDER_FAILED` with the detail "the handler panicked"; an error the op does not declare — including a request that
does not decode — is `RESPONDER_FAILED/UNDECLARED_ERROR`; a handler still running at the drain timeout is
`RESPONDER_FAILED/DRAIN_TIMEOUT`; an op with no handler and an invocation the runtime cannot read are failures of their
own. The panic's message and an undeclared error's description are logged where the responder runs, with the call id,
and are not carried by any frame; a test looks for the bytes of a panic's message in every frame the responder wrote.
Because the details are the runtime's own text, no sanitising is needed on this side, and the node sanitises
what a handler may put in a declared error's message.

**Cancellation reaches a handler from four sources, each on its own, and a handler is never aborted by one of them.**
The handler's `Ctx` is told through a cancel in a `HeartbeatAck` (`CANCEL_REQUESTED{reason}`), a `CancelInvocation`
frame, the attempt's deadline (the earlier of the call's and the attempt's), and `GONE`; the first reason is the one it
keeps. Only the drain timeout aborts a handler, after telling it. `GONE` also drops the attempt's result and frees its
credit at once, because the node will accept nothing of it. `ctx.cancelled_error()` answers `Option`, since it is
asked before anything stopped, and a `Ctx` whose attempt the runtime forgot reports `Gone`.

**A result is delivered until the node accepts it, refuses it for good or says the attempt is gone.** A result the
node asks for again (`ResultAck{retry}`) is sent at the next heartbeat rather than at once, so a node that keeps
failing is not hammered; every result not yet accepted is sent again on a new Session, after its registration was
answered, and a heartbeat lists every attempt not yet accepted, which keeps its lease alive.

**Heartbeats are the Welcome's, and a node that goes quiet is left.** The cadence is `heartbeat_interval`. A node that
sent no frame for `lease_ttl` has let the leases lapse, whatever the transport says, so the responder leaves it and
resumes elsewhere. `ReAuth` is sent at a heartbeat once the client's token was renewed, which the token's own rule
(two thirds of its lifetime) decides; a token that cannot be fetched is logged and the Session goes on until the node
ends it.

**Capabilities are used only where both sides list them.** The `Hello` lists `progress` and `resume`. The node of
this release lists `resume` alone ([ADR 0079](0079-grpc-edge-for-responders.md)), so `ctx.progress` is accepted,
validated and coalesced, and dropped without a frame against it, and a responder resumes only a node that listed
`resume` on the Session before. A node that does not list `resume` on a reconnect gets a fresh registration.
`ctx.progress` is sent at once as a heartbeat of that attempt alone and coalesced to one a second per attempt: a
report inside the second replaces the last and is sent when the second has passed.

**A session is opened with its `Hello` already written.** A node reads the `Hello` before it answers the rpc, so a
responder that wrote it after the rpc returned would wait for an answer to a stream the node is waiting on. The rpc
takes the `Hello` and sends it first.

**Reconnecting reuses the caller's backoff and its token renewal.** A session that could not be opened, or ended
without a decision of the node's, is opened again after the wait the backoff draws for the consecutive failures, which
start over when a Session got as far as being registered. A `GoAway` waits what it names and is no failure. These end
the responder: a registration the node refuses, a violation of the protocol, a status no later attempt would answer
differently (`PERMISSION_DENIED`, `UNIMPLEMENTED`, a second `UNAUTHENTICATED` after the renewal), and credentials the
token endpoint refuses. `UNAUTHENTICATED` on an open Session renews the token and reconnects.

**Shutdown is [§18.1](../spec/18-responders.md)'s, and bounded by the drain timeout from the request.** `run_until(signal)`
serves until the signal completes: it sends `Drain`, waits for every handler to finish and every result to be
accepted, sends `Deregister` and closes. A handler still running at the drain timeout gets its `Ctx` told, is aborted
and reported `DRAIN_TIMEOUT`. A responder that shuts down while it has no Session keeps reconnecting to deliver what it
holds, and gives up at the same moment, which no wait and no open may pass. `run()` never shuts down by itself: whether a
signal handler is installed is the application's choice.

**The handler trait is native.** Each method returns `impl Future<Output = Result<Response, Union>> + Send`, so an
implementor writes `async fn` and no macro is needed; the spec's `#[async_trait]` is the same shape. The trait's
provided `handlers()` turns an implementor into the `Handlers` that `serve` takes, and the dispatch of each op is a
free function of the stub: decode, call, encode. The handler of a deprecated op is not annotated: calling it from the
stub would otherwise need a lint silenced. The trait takes the name `{Service}Handler` and its provided method the name
`handlers`, which no op may share. A `Ctx` can be built only inside `ostrel-sdk`; a handler cannot fabricate one.

**Instance labels are checked here as the node checks them**: at most 16, a name, at most 256 bytes of name and value
together, none declared twice, before any frame is sent.

## Consequences

- A declared error is sent non-retryable and without a message: the union carries one message per declared error and
  nothing of `retryable`, so `.retryable()` on the error value of [§30.7](../spec/30-sdks-codegen.md) cannot be written
  through the generated trait. `DeclaredReply::retryable` exists for a handler written without the stub, and the gap is
  the maintainer's to close (see the report of this work package).
- A handler cannot return `ctx.cancelled_error()` either: it is not one of the op's declared errors. A handler that stops
  because it was cancelled returns what it has, and the runtime reports that; `Result{cancelled}` is never sent in M1.
- An invocation the node claimed in the instant it read `Drain` can reach a responder that has already deregistered and
  closed; its lease ends it as `RESPONDER_LOST`. [§18.1](../spec/18-responders.md) has no answer to `Drain` that would let
  a responder know none is in flight.
- `Welcome.sdk_status` `DEPRECATED` is logged; nothing else changes.
- The generated dispatch is exercised end to end only once a node can be started in-process: M1-39 proves that a handler
  written against the trait compiles against the runtime and serves the ops of its service, and the golden stub pins the
  dispatch text.

## Alternatives considered

**One Session for every registration of a process**, as [§30.1](../spec/30-sdks-codegen.md) words it. Rejected for this
release: a responder that serves two groups would fail or drain them together, and the core loop needs neither.

**A default group and capacity.** Rejected: any number is a guess about someone else's database.

**Sending a handler's own message in a failure's detail, sanitised.** Rejected: the node's sanitising cannot know what a
stack trace or a connection string looks like in a message, and a fixed text cannot leak.

**Aborting a handler on `GONE` or on its deadline.** Rejected: the attempt is over for the node, not for the handler's side
effects, and a handler that is told can wind down cleanly; only a responder that is leaving the process aborts.

**Resending a result at once on `ResultAck{retry}`.** Rejected: a node whose backend is down answers every attempt the same
way, and the heartbeat is the cadence the node already expects.

**A trait for the Session rpc.** Rejected for the reason [ADR 0080](0080-rust-sdk-caller-runtime.md) gives: the ports are
`Backend`, `Clock` and `KeyProvider`. The rpc is a function field, as the caller's four are.
