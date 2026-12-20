# 0992. A Python program serves through Ostrel.serve and every name it needs is exported from ostrel

- Status: Accepted
- Date: 2026-12-20

## Context

`Serve`, `Ready`, `ServeError`, `Handlers` and the handler adapters existed in `ostrel.responder.*`, but the client had no way to make a `Serve`: only code that reached the private `Ostrel._gateway` could serve. The conformance driver did exactly that, and the generated stubs already read `Ctx`, `Handlers`, `Incoming`, `Sender` and the four `*_handler` adapters from `ostrel`, which did not export them. Rust has `Client::serve`, and exports `Ready`, `Serve`, `ServeError`, `Ctx`, `Cancelled`, `Handlers` and the stream types from the crate root.

## Decision

`Ostrel.serve(handlers)` returns a `Serve`, as `Client::serve` does. It is a plain method and not a coroutine, because in both languages building a responder does nothing and sends nothing: the work is `Serve.run` and `Serve.run_until`, which are the coroutines. The builder methods are those of Rust and return the same `Serve`, which they change, where Rust moves it by value.

Python differs from Rust in these places, each for a reason of the language:

- `serve` takes `Handlers` and no `IntoHandlers`: there are no traits, and a generated stub builds a `Handlers` itself.
- `drain_timeout` takes seconds as a float, as every duration of this sdk does, and `run_until` takes any awaitable and no future that is `Send + 'static`.
- `Serve.ready()` is a method that returns a `Ready` and may be asked again, with the same meaning as `&mut self` in Rust.
- `HandlerError` is two exceptions, `HandlerCancelled` and `UndeclaredError`, because a Python handler reports by raising.
- `Cancelled` is a union of classes. The root exports the union, as Rust exports the enum; the classes are `ostrel.responder.Requested`, `DeadlinePassed`, `Gone`, `DrainTimeout`, `StreamEnded` and `SessionLost`, because names that short and that common do not belong at the root.
- The fault enums (`ServeFault`, `HandlersFault`, `RegistrationFault`, `IncomingFault`, `SendFault`, `InstanceLabelsFault`, `SessionViolationKind`) are exported with the errors that carry them: Python tells a fault apart by `error.fault`, where Rust matches an enum of the error.

`ostrel.__all__` names everything above, and the stub adapters `unary_handler`, `request_stream_handler`, `stream_request_handler` and `channel_handler`. A test reads the golden stub and fails if it names an `_sdk.` member the root does not export.

The conformance driver serves through `Ostrel.serve` and imports the responder names from the root and from `ostrel.responder`; it reads no attribute whose name starts with an underscore.

A baggage key that is not a token is not sent by the Python sdk, where the Rust sdk sends whatever key the baggage holds: a key with a space or a comma would make the header unreadable to every node, so Python leaves it out. It is the only place the encoding of `ostrel.propagation` differs from the Rust encoding apart from the member properties, which Python keeps only for the members it received.

## Consequences

A program connects with `Ostrel.connect`, then awaits `ostrel.serve(handlers).group("g").capacity(2).run()` and reaches nothing private. A name added to the surface is added to `ostrel.__all__` and to the test that lists the responder names. The driver still imports some modules that `ostrel` does not export (`ostrel.config`, `ostrel.outcome`, `ostrel.gateway_rpcs` for the caller commands); exporting those is left for the packaging work.
