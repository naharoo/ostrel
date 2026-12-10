# 0218. The SDK takes the original shape of the long call and the handler, and keeps three of its own

- Status: Accepted
- Date: 2026-12-09

## Context

Part 5 bent the spec's caller and responder examples to what the SDK had. Ostrel has no users, so the
original shape wins where it is the better design ([0217](0217-the-builders-of-a-generated-call-take-plain-values-and-refuse-an-invalid-one-when-the-call-is-awaited.md)
did that for the builders).

## Decision

**Taken from the original text.**

- A call that is not a Broadcast has `start()`, which answers once Ostrel accepted the call with a handle
  typed as the awaited call is: `call_id()`, `deadline()`, `result()` (the response of the op or the
  error it declares), `cancel(&str)` and `detach()`. A cancel reason longer than the gateway keeps
  (256 characters) is refused with `CancelError::InvalidReason` before anything is sent.
- The generated client has `attach_<op>(call_id)` for each such op, answering the running handle or how
  the call had already ended, typed as the op. It is a method of the op, not `attach::<Response>(id)`:
  several ops share a response and none shares the errors it declares. The untyped `Client::start`,
  `Client::attach` and `Call::of` stay as the lower level and leave the spec's example. Two ops whose
  methods would meet (`Create`, `AttachCreate`) are refused by the generator.
- A handler returns with `?` on any `std::error::Error` of its own work: the call ends
  `RESPONDER_FAILED` and the error with its causes goes to the responder's log. A declared error is built
  only from a value of the op's union, with `.into()` or `?`: the generated union implements `From` for
  `HandlerError` and is no `std::error::Error`, so the blanket conversion cannot reach it and a declared
  error cannot be turned into an undeclared one, or the reverse, by accident. `UndeclaredResult` is gone.
- `ctx.progress(..)` has no result. A report the node would refuse (a percentage over 100, a message over
  256 characters) is dropped and the first of an invocation is logged.

**Kept from the SDK.**

- `ostrel.serve(MyQuotes { .. }.handlers())`, not `serve(MyQuotes { .. })`. Taking the implementation
  needs the SDK to implement a trait for every type that implements a generated one, which Rust's
  coherence rules refuse. What is taken from the original is the missing `?`: `serve` and `and_serve`
  take the handlers or the result of making them, and `run` answers the error of the making
  (`ServeError::Handlers`) before it reaches the node.
- A Broadcast `collect()` answers `Result<Collected, CollectFailed>` with accessors, where the original
  showed a `Collected { outcome, branches }` of public fields. The type is generated into the crate of the
  caller, where `#[non_exhaustive]` protects nothing, so public fields would let any code build one and
  claim an order of dispatch the SDK never produced; the accessors keep the fields private. The
  original's `outcome` held the response or the error of a call decided either way; here a call decided with
  an error is `CollectFailed`, which keeps its branches, so that `?` carries the error out of `collect()`
  and the response is the only thing `Collected` holds. `branches()` is the stream of typed branches the
  original showed.
- The refused progress report is logged once per invocation, not once per call: a retried attempt is
  another invocation with its own context.

## Consequences

The caller and responder examples of the spec differ from the original text only in the names of the
example contract and in the three shapes above. A handler author writes `?` for the database and `.into()`
for the declared error and cannot swap them.

## Alternatives considered

A blanket `From<E: Error>` beside a `From` for the union with the union still an `Error`: rejected, the
conversions overlap and one of them would win silently. A generic `attach::<R>`: rejected above.
