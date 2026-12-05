# 0065. Redis TLS

- Status: Accepted
- Date: 2026-12-03

## Context

[§21.1](../spec/21-backend-redis.md) says the Redis Backend supports TLS, and [§7.4](../spec/07-configuration.md) gives `backend.redis.tls { enabled, ca_file, insecure_skip_verify }` next to a `redis[s]://` URL; [§32](../spec/32-security.md) recommends TLS to Redis and asks for a warning otherwise. [ADR 0053](0053-redis-adapter-foundation.md) refused every TLS setting with `SettingsError::TlsNotSupported` until this work, leaving open the TLS library and its crypto provider. The spec does not say how `enabled` and the URL scheme combine, whether Sentinel connections use TLS, how a node presents a client certificate, what `insecure_skip_verify` skips, or how a refused handshake is reported.

## Decision

**Library: rustls with the `ring` provider.** redis-rs 1.8.3 gains the features `tokio-rustls-comp` (rustls through tokio-rustls) and `tls-rustls-insecure` (needed for `insecure_skip_verify`); the adapter depends on the workspace `rustls` with `ring`, the provider the workspace already uses, so `aws-lc-rs` stays out of the graph. Without a `ca_file`, servers are verified against the system's root certificates through `rustls-native-certs`; the `webpki-roots` feature is not used (`deny.toml` does not allow its licence, and a node should trust what its host trusts). `native-tls` is not used: it links OpenSSL on Linux.

**When TLS is on.** TLS is used when `backend.redis.tls.enabled` is true, whatever the URL's scheme (a `redis://` URL is then reached over TLS), or when the URL's scheme is `rediss` or `valkeys`, which then verifies the server against the system roots. `ca_file`, `client_cert` and `insecure_skip_verify` need `enabled`: structural validation reports them otherwise, and reading the settings refuses them (`TlsSettingsWithoutTls`), as it does for a Sentinel section without Sentinel mode. A URL that names a Unix socket cannot be secured (`TlsOverUnixSocket`). redis-rs's `#insecure` URL fragment, which silently turns off certificate checks, is refused (`InsecureUrlFragment`): the URL is a secret nobody reviews, so the only switch is `insecure_skip_verify`.

**Sentinel.** In Sentinel mode the same TLS secures the connections to the sentinels and to the primary they name: same trust, same client certificate. A deployment with TLS sentinels and a plain-text primary, or the reverse, is not supported.

**Trust.** `ca_file` replaces the system roots, it does not add to them. Every certificate in it must be a usable trust anchor: an empty file, a file without a PEM certificate, broken PEM and a certificate rustls cannot use as an anchor are each refused while the settings are read (`CaFile`, `CaFileWithoutCertificates`, `CaFileInvalid`, `CaFileUntrustworthy`). `insecure_skip_verify` skips the whole server check, chain and host name (redis-rs also stops sending SNI); a `ca_file` with it would go unused and is refused (`CaFileWithInsecureSkipVerify`).

**Client certificates.** A new key, `backend.redis.tls.client_cert { cert_file, key_env | key_file }`, makes a node present a certificate chain (`cert_file`, PEM) and its private key (a secret reference like every other secret, PEM). Both are required once the section is set. The key is resolved once, when the settings are read, and checked against the certificate with rustls (`ClientKeyMismatch`); a key that does not parse is refused without quoting the parser's error, which can contain a line of the key (`ClientKeyInvalid`). Neither `Debug` output nor any error shows key material. It is listed among the config's secret references (`backend.redis.tls.client_cert.key`).

**Failures at startup.** A connection that fails while the pool opens is classified from the rustls error redis-rs carries: a certificate rustls refused is `ConnectError::ServerCertificateRejected` with its `CertificateProblem` (`UnknownIssuer`, `Expired`, `WrongHostname`, else `Invalid`); any other TLS failure, such as a server that demands a client certificate the node lacks, is `TlsHandshakeFailed`; everything else stays `Unreachable`. A plain-text server never answers a TLS client hello (it waits for a line), so a TLS node meets it as a connect timeout: `Unreachable`.

**Warning.** `RedisSettings::transport()` says how connections travel (`Plaintext`, or `Tls` with the server check verified or skipped) and `Transport::warning()` gives the startup warning for plain text and for skipped checks. The node logs it where it starts up; the adapter does not, so its own startup log stays about Redis.

**Tests.** Certificates are generated at test time with rcgen; no key is committed. A TLS test server's container starts first and waits for its certificate files, which are issued for the host the tests connect to and the container's bridge address (what Sentinel reports) and copied in with `exec`. The connect tests run Redis 7.0 and Valkey 7.2 over TLS, a TLS Sentinel in front of a TLS primary, client certificates, and an untrusted, expired, wrong-host and plain-text server. The conformance suite runs a third time, on Redis over TLS, from the same entry list.

**Dependencies.** `rustls` 0.23.47 with `ring` in `ostrel-backend-redis` (Apache-2.0 OR ISC OR MIT, already in the graph); redis-rs's `tokio-rustls-comp` adds `tokio-rustls` 0.26.6 (MIT OR Apache-2.0) and `rustls-native-certs` 0.8.5 (Apache-2.0 OR ISC OR MIT), both already locked. For tests: `rcgen` 0.14.10 (MIT OR Apache-2.0) with `ring` and `pem`.

## Consequences

- `SettingsError::TlsNotSupported` is gone; a TLS config connects over TLS or fails to start with a typed error.
- The startup warning of [§32](../spec/32-security.md) needs one line where the node starts (`settings.transport().warning()`), which does not exist yet.
- With `insecure_skip_verify` in Sentinel mode, redis-rs does not present the client certificate to the primary; a primary that requires client certificates then refuses the node.
- A certificate rotation needs a node restart, as every setting does ([ADR 0032](0032-restart-to-apply-configuration.md)).
- `just test` and the conformance run in CI now include TLS servers; each TLS conformance test starts its own TLS Redis.

## Alternatives considered

- **`native-tls`**: rejected; it links the platform TLS library (OpenSSL on Linux) and the workspace already standardises on rustls.
- **`aws-lc-rs` as provider**: rejected; it needs a C toolchain and the workspace already builds `ring`.
- **`webpki-roots`**: rejected; its licence is not allowed, and a fixed root list drifts from the host's.
- **Rejecting a `redis://` URL with `enabled: true`**: rejected; the URL is a secret that is often shared with other tools, and `enabled` is the reviewed switch.
- **Honouring `#insecure`**: rejected; it would turn off verification from inside a secret.
- **Client certificate as flat keys (`cert_file`, `key_file` beside `ca_file`)**: rejected; a nested section makes a certificate without a key, or the reverse, unrepresentable.
- **Detecting a plain-text server**: not possible from a timeout alone without a second probe; the timeout is reported as it is.
