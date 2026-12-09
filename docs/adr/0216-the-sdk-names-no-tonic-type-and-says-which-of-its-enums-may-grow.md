# 0216. The SDK names no tonic type and says which of its enums may grow

- Status: Accepted
- Date: 2026-12-09

## Context

`ostrel-sdk` re-exported `tonic::Code` and carried it in `StreamBroken::Rpc`, `RpcFailed::Refused` and `ServeError::Refused`, so a caller that matched an error needed `tonic` in its own dependencies at the version the SDK links. No public enum could take a variant without breaking the callers that matched it, and a struct with public fields could not take a field. The outcome of a call is already the SDK's own: `Failure::code()` answers the spec's `OutcomeCode`, whose names the protocol defines.

## Decision

- **`RpcCode`** replaces `tonic::Code` in every public error. It is the status an rpc of the gateway ended with when it carried no outcome of a call: the five statuses a node writes (`UNAUTHENTICATED`, `UNAVAILABLE`, `RESOURCE_EXHAUSTED`, `INVALID_ARGUMENT`, `NOT_FOUND`) and every other status a proxy between the caller and a node may write. It is not an outcome code and is not derived from the outcome catalogue: an rpc that ended in a status has no outcome, and the catalogue has no name for `UNAUTHENTICATED` on a transport. Its variants and names are the canonical statuses of HTTP/2 gRPC, in the upper-case form the spec writes them. The conversion from the transport's status is one function, `RpcCode::of`; from and to the wire value are `from_wire` and `to_wire`, total. A wire value that no status has is `UNKNOWN`, as the transport itself reads it, so the ruling on a transient status does not change. Whether an rpc refused with a status is worth another attempt is a method of `RpcCode`, the only home of that ruling.
- **No public item names a `tonic` type.** The modules `gateway` and `conversation`, whose items name `tonic::Status`, are crate-private, and `tonic::Code` is no longer re-exported. What guarantees it: a public item can name only what is nameable from outside, and the compiler (`private_interfaces`, denied by the lint gate) refuses a public signature that names a crate-private item. What does not: a new `pub` item that writes `tonic::` directly compiles, and nothing but review catches it. The tests that construct `StreamBroken::Rpc`, `RpcFailed::Refused` and `ServeError::Refused` with an `RpcCode` from outside the crate (`ostrel-e2e`) fail to compile if one of them goes back to `tonic::Code`.
- **`#[non_exhaustive]`** is on every public enum of the SDK that a caller or a handler matches and that may take a variant: the errors, `Interruption`, `StreamBroken`, `ProtocolViolation`, `ServerFrameKind`, `AuthMethod`, `Credentials`, `StatusRead`, `Handled`, `Cancelled`, `ProgressError`, `SessionViolation` and `RpcCode`. It is **not** on `Completion`, `CallError`, `Attachment` and `BroadcastAttachment`: a caller or a generated stub must handle every way a call ends or is joined, and a new way is a change they must see at compile time. `tests/surface.rs` pins both lists from outside the crate and denies `unreachable_patterns`. The structs `Config` and `Settings`, whose fields are public, are `#[non_exhaustive]` too; a `Config` is built with `Config::new` and its `with_` methods.
- **`ContentHash` is re-exported**, a stub sets `CallHeader.descriptor_hash` on every call, and the runtime range a stub declares (`REQUIRED_RUNTIME`, `^MAJOR.MINOR.PATCH`) is checked at compile time: the stub evaluates `ostrel_sdk::require_runtime(REQUIRED_RUNTIME)` as a constant, so a stub built for another release of the runtime does not build. A range that is no caret range of three numbers does not build either. The version of a runtime may carry a pre-release or build suffix, which the range ignores.

## Consequences

A caller depends on `ostrel-sdk` alone for every type its errors carry. A new variant of a listed enum is not a breaking change; a caller's `match` needs a wildcard arm, which the repository's lint accepts on a foreign non-exhaustive enum. The check of the runtime range needs no construction and no startup, and its message names no versions: a compile error names the constant. The rustc message of the failing constant points at the stub's line, which names `REQUIRED_RUNTIME`.

## Alternatives considered

- *An `OutcomeCode`-shaped status.* Rejected: a refused rpc has no outcome, and the catalogue's names would stand for statuses they do not mean.
- *A check at the construction of a client.* Rejected for the compile-time check, which fails earlier and costs nothing at run time; the construction stays infallible, as the spec's example says.
