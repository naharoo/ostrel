# 0639. The sdk owns the connection under its generated client

- Status: Accepted. Amends [0539](0539-every-channel-has-a-connect-timeout-and-one-attempt-to-re-attach-or-to-open-a-session-has-a-bound-of-its-own.md). Amended by [0741](0741-the-addresses-of-a-host-share-the-connect-bound-in-turn.md)
- Date: 2026-12-17

## Context

The sdk made its connections with `tonic`'s `Channel`, which reports a request it did not send as `CANCELLED` with a `hyper` error under it, and keeps the connection and the request behind a `Buffer` the sdk cannot ask. What a failure proves about the request could be read from the error only for a connection that was never made or a stream the peer reset `REFUSED_STREAM`; a call started as its connection closed could not be told from one the node ran (`DEFERRED.md`, *A call started in the instant after its connection broke*).

## Decision

`ostrel-sdk` has its own channel (`channel.rs`): a `Dialer` makes a connection (TCP connect, `TCP_NODELAY`, the TLS handshake with ALPN `h2`, the HTTP/2 handshake of `hyper::client::conn::http2`) as one attempt under the connect bound, and an `OwnedChannel` is a `tower` service over the sender the dialer made, which the generated `GatewayClient` takes in place of `tonic`'s `Channel`. The channel keeps one connection, makes it when the first request needs it (requests that start together wait for one dial) and again when it closed; a fresh link is a channel with a pool of its own; `abandon` drops the shared connection and the requests open on it go on. A reload of the certificate authority makes a new dialer that trusts it, as it replaced the channel before. The tasks that drive a connection run where an injected `Runner` puts them, the runtime's own in the product: this is the one seam a test uses to hold a connection's tasks.

TLS verifies against the authority file's certificates, or against the system roots (`rustls-native-certs`, as `tonic`'s `tls-native-roots` did), under the process's default `rustls` crypto provider or `ring`, the safe default protocol versions and ALPN `h2`, and refuses a node that does not negotiate `h2`. An endpoint the roots cannot verify, or an authority with no usable certificate, ends the connect as before. `tonic` is asked only for its generated-client support.

**Dependencies** of `ostrel-sdk`, all already in `Cargo.lock`: `hyper` (`client`, `http2`) for the HTTP/2 client connection and its `try_send_request`; `hyper-util` (`tokio`) for `TokioIo`; `tokio-rustls` for the TLS handshake (it was a dev-dependency); `rustls-native-certs` for the system roots, which `tonic` loaded and the sdk now loads itself (a fourth beyond the three the orchestrator approved, entered in the workspace table); the `ring` feature of `rustls` and the `net` feature of `tokio`. No `tonic` TLS or channel feature is asked for any more.

## Consequences

No keep-alive or window tuning is set, as none was before. The user agent `tonic` added is not sent. A connection that fails to establish within the bound is one attempt, TLS handshake included, where `tonic` bounded the TCP connect alone. The bound is one for all the addresses the host resolves to, and they are tried in turn: one dead address uses the whole of it, and there is no fall back from an IPv6 to an IPv4 address after a short delay as `hyper-util`'s connector had (2026-12-17; a split of the bound per address and a happy-eyeballs race are in `DEFERRED.md`).
