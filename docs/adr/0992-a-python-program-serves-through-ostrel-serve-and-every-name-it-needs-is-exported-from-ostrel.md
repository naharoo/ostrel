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

Baggage keys are checked at different moments, with the same result on the wire. The `Baggage` of the opentelemetry 0.33.1 crate refuses a key that is not a token when it is inserted (`Baggage::insert_with_metadata`, with the key rule `is_key_valid`: printable ASCII without `(),/:;<=>?@[\]{}"`, which is the set of RFC 7230 token characters), so the Rust sdk never holds such a key and `encode_baggage` has nothing to filter. The baggage API of OpenTelemetry for Python validates nothing when a value is set, so a Python application can hold such a key; `ostrel.propagation` leaves it out when it encodes. What the application can observe before encoding differs: in Rust `Baggage::get` answers none for the refused key, in Python `baggage.get_baggage` answers the value. The same crate also refuses a member beyond the 64th and one that takes the pairs past 8192 bytes; Python enforces neither and sends every member it holds. These are pinned by `tests/test_responder_propagation.py::test_the_baggage_api_of_python_holds_a_key_that_is_no_token_until_it_is_encoded`, `tests/test_responder_propagation.py::test_a_key_that_is_not_a_token_is_not_sent_and_does_not_make_the_baggage_changed`, `tests/test_trace_wire.py::test_a_key_that_is_not_a_token_is_not_sent` and `tests/test_responder_propagation.py::test_a_baggage_of_more_than_sixty_four_members_is_sent_whole_where_rust_holds_sixty_four`. The rest of the propagation rules are in ADR 0993.

## Consequences

A program connects with `Ostrel.connect`, then awaits `ostrel.serve(handlers).group("g").capacity(2).run()` and reaches nothing private. A name added to the surface is added to `ostrel.__all__` and to the test that lists the responder names. The driver still imports some modules that `ostrel` does not export (`ostrel.config`, `ostrel.outcome`, `ostrel.gateway_rpcs` for the caller commands); exporting those is left for the packaging work.
