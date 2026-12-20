# 0995. The Python root exports a counterpart of every public Rust name a caller needs, and the wire modules are checked by regenerating them

- Status: Accepted. Amends [0992](0992-a-python-program-serves-through-ostrel-serve-and-every-name-it-needs-is-exported-from-ostrel.md)
- Date: 2026-12-20

## Context

ADR 0992 exported what a responder needs. A caller still could not build a `Config`, name the credentials, catch `CallFailed` or read a `CallSnapshot` from `ostrel`: they lived in `ostrel.config`, `ostrel.outcome` and `ostrel.snapshot`, and the conformance driver imported them from there. Separately, ADR 0956 says the Python gate regenerates the wire modules and fails on a difference, but only the digests of the protos were compared.

## Decision

**The root.** `ostrel.__all__` holds a counterpart of every name the Rust sdk exports from its root, or the Rust name has an entry in the table of `tests/test_rust_names.py` that says why Python has none. The test reads the `pub use` list of `crates/ostrel-sdk/src/lib.rs`, so a name added there fails the test until it is in one table or the other.

What is exported besides the 0992 names: the configuration (`Config`, `Settings`, `Endpoint`, `ClientId`, `ClientSecret`, `AuthMethod`, `Credentials` and its three members, `PrivateKey`, the errors of each, `Bounds`, `ReconnectBackoff`), the outcomes (`Completion`, `ReportedError`, `CallFailed`, `OutcomeCode`, `Executed`, `RejectReason`, `Interruption`, `Violation`, `ProtocolViolation`, `StreamBreak`, `ServerFrameKind`, `RpcCode`, `RpcFailed`), `CallSnapshot`, `CallState`, `AcceptedCall`, `Progress`, `BranchResult`, `TokenError`, the errors of a certificate authority (`AuthorityError` and its two members, which are Rust's `ConnectError`), `CallIdError`, `CancelReasonError`, `IdError`, the time seam (`Time`, `Moment`, `TimeSource`, `Wait`) and the capability strings. Python names differ from the Rust ones where Python has a different shape; the table records each (`Failure` and `CallError` are `CallFailed`, `ProgressReport` is `Progress`, `BroadcastHandle` is `Branches`).

**The completion's response.** Rust names the response of a completed call `Completion::Response`, a variant. The Python variant class is `ostrel.outcome.Response`, and the root already has `ostrel.Response`, the reply of a handler. The root therefore exports it as `CompletionResponse`, the Rust variant qualified by its enum, and `ostrel.Response` stays as it was. `tests/test_rust_names.py::test_the_response_of_a_completion_is_not_the_reply_of_a_handler` pins that they differ and that each is a member of its own union.

**What is not exported, and why.** Identifiers, timeouts, metadata names, user tokens and the content hash are plain `str` and `float` in Python and are checked when a call is made, so none of Rust's newtypes has a counterpart; the subclasses of `ConfigError`, `EndpointError` and `TokenError` are reached by their bases; the handle and stream helper types of Rust that Python folds into one class are in the table with the class that replaces them.

**Driver.** The conformance driver imports everything the root exports from the root. What stays where it is, because it is the driver's machinery and not a surface a user needs: `ostrel.gateway_rpcs.Following`, `ostrel.timing.NANOSECONDS`, `ostrel.call.assemble`, `is_op_id` and `Call` (the driver builds raw calls to send what the typed surface refuses), and `Requested` and `StreamEnded` from `ostrel.responder` (ADR 0992 keeps the kinds of cancellation out of the root).

**The wire gate.** `scripts/generate-wire.sh --check`, run by `ready.sh`, generates the gateway and options modules into a scratch directory with the `protoc` on `PATH` and compares them and `wire.sha256` byte for byte with the committed files, failing with the name of the one that differs. It fails, and never skips, when `protoc` is missing or is not 28.3. It was shown to fail on a tampered `gateway_pb2.py`, a tampered `options_pb2.pyi`, a tampered `wire.sha256` and a changed proto, and to pass on the clean tree and after regeneration. ADR 0956 is accurate as written.

## Consequences

A caller imports `ostrel` and nothing else to configure, connect, call, catch and inspect. A name added to the Rust root needs a decision in the table. The gate needs `protoc` 28.3 wherever `ready.sh` runs, as `check-wheel.sh` already does.
