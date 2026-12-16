# 0348. A listener's TLS material is read again on the node's clock, and a reload that fails keeps the old

- Status: Accepted. Amends [0282](0282-a-data-listener-with-tls-terminates-it-and-one-without-serves-plaintext-and-material-that-cannot-be-loaded-aborts-the-start.md). Amended by [0354](0354-the-tls-reload-interval-is-not-bound-to-the-handshake-bound.md), [0588](0588-the-tls-files-of-a-port-are-read-on-a-blocking-thread-and-the-next-look-waits-for-the-end-of-the-one-before.md)
- Date: 2026-12-14

## Context

[0282](0282-a-data-listener-with-tls-terminates-it-and-one-without-serves-plaintext-and-material-that-cannot-be-loaded-aborts-the-start.md) loads the certificate and key of a listener once, at start, so a renewed certificate needs a restart. Decision 14 of milestone M5 has the material reloaded without one.

## Decision

A listener built from files holds its acceptor as a `Reloadable` behind a lock taken only to clone it, never across a handshake. `serving()`, which both listener kinds share, takes the acceptor at each accept, so a connection finishes its handshake with the material it was accepted with and a connection already open is untouched. It looks at the two files every `TLS_RELOAD_INTERVAL` (5 s) on the node's `Clock` [SD: the spec has no key for it]: contents that did not change are not rebuilt; contents that load replace the acceptor and say so at info; contents that do not load, a file that cannot be read or a key that is not the certificate's leave the acceptor in use and say so at warn, naming the config key of the file at fault and never what it holds, once for each distinct fault. A start with unusable material still aborts (0282). The interval is shorter than `TLS_HANDSHAKE_BOUND` so that a poll cannot outlive a handshake that began before it.

## Consequences

- A renewal needs no restart; a renewal that goes wrong never drops a listener to plaintext or to nothing.
- A certificate and a key rotated one file at a time may be read between the two writes: the pair does not match, the old material stays, one warning is logged, and the next poll loads the pair. Operators should replace both files atomically (a symlink swap, as Kubernetes secret volumes do).
- The interval is a constant, not a config key: a key would be a spec change for the maintainer.
