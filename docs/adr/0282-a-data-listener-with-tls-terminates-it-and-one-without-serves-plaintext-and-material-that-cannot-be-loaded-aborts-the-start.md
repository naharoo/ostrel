# 0282. A data listener with TLS terminates it, one without serves plaintext, and material that cannot be loaded aborts the start

- Status: Accepted. Amended by [0287](0287-a-connection-of-a-port-with-a-connection-limit-holds-its-place-only-until-its-first-request.md), [0289](0289-a-tls-key-or-certificate-the-library-refuses-is-reported-as-what-it-is-and-as-the-librarys-words-where-the-cause-cannot-be-told.md), [0348](0348-a-listeners-tls-material-is-read-again-on-the-nodes-clock-and-a-reload-that-fails-keeps-the-old.md)
- Date: 2026-12-13

## Context

[§7](../spec/07-configuration.md) gives a listener `tls: { cert_file, key_file }` and says to omit it where a mesh or an ingress terminates TLS. Until M4 a node refused any listener that set it. A listener that serves plaintext where the operator asked for TLS carries credentials in the clear, so a half-served listener is the worst outcome; a listener that serves plaintext because the operator asked for none is how a mesh deployment works and must not change.

## Decision

- A listener whose `tls` names files serves TLS on its port, negotiating `h2` and `http/1.1` by ALPN (the OAuth endpoints and the gRPC services share the port), over TLS 1.3 and 1.2 with the `ring` provider. It asks for no client certificate: callers authenticate by token ([§25](../spec/25-auth.md)).
- A listener without `tls` serves plaintext exactly as before, on the same code path, with no TLS state.
- The material is loaded at startup, before any port is bound. A file that cannot be read, a certificate file with no PEM certificate, a key file with no PEM private key, and a key that does not belong to the certificate each abort the start, naming the config key of the file (`listeners[2].tls.key_file`) and the file, never its content. Every listener's problems are reported at once. A node never starts with some of its TLS listeners unserved.
- The TLS handshake of a connection is bounded to ten seconds on the node's injected `Clock`, so a client that opens a connection and never completes the handshake does not keep one of the places of `max_connections` for good.
- The control port and the ops port stay plaintext: `tls` is a key of a data listener.

## Consequences

A TLS listener can be served by the Rust SDK and by any gRPC client that trusts its certificate. Certificates are read once at start; a rotation needs a restart (a reload on a signal is a later improvement, not needed for the acceptance of M4). A handshake that fails is logged at debug level, since a plaintext probe is not an operator's problem.
