# 0641. Every Redis connection has TCP keepalive and a user timeout set on its socket

- Status: Accepted
- Date: 2026-12-17

## Context

A Redis peer that vanishes without closing its connection (a lost host, a dropped route) leaves the node's
connection to it open until the kernel gives up retransmitting, about fifteen minutes. The command timeout
replaces the connection of a command that waited, but an idle pub/sub connection has no command to time out and
a half-open one delivers no notification for as long as it lives. The milestone's decision 40 asks for keepalive
on every pooled and pub/sub connection, `TCP_USER_TIMEOUT` where the platform has it, and `socket2` as a direct
dependency after three checks.

## Decision

- The three checks hold: `socket2` 0.6.5 is in `Cargo.lock`, dual-licensed MIT or Apache-2.0 (both on the
  `deny.toml` list), and `dependency-rules.toml` forbids none of it in the driven-adapter layer.
- **`ostrel-backend-redis` takes no new direct dependency.** `redis` 1.8.3 re-exports the `socket2` it builds
  its own sockets with (`redis::io::tcp::socket2`) and takes the settings as `TcpSettings` on the connection
  info, so a second declaration could only drift from the version `redis` applies the settings with.
  The decision's purpose, the settings on every socket, is met without it; a direct dependency is one line if the
  maintainer wants the edge in the manifest.
- Every connection a standalone target opens, pooled or pub/sub, and every connection the Sentinel client opens to
  Sentinel and to the primary, carries: keepalive idle 30 s, interval 10 s, 3 probes, so a dead peer is found
  within 60 s; and `TCP_USER_TIMEOUT` of 60 s on Linux (the option exists there and on Android and Fuchsia).
  Where the platform has no `TCP_USER_TIMEOUT` the keepalive alone applies.
- The values are constants of the adapter and not config keys: no deployment is known to need others, and a key
  would be a public name to keep.
- A test reads the keepalive timer of each established socket from the kernel (`/proc/net/tcp`), for the pool, for
  a pub/sub connection and for a replacement after a kill. It runs on Linux only.

## Consequences

- A pub/sub connection to a vanished primary is reopened by the node within a minute, not fifteen.
- The Sentinel path is set the same way but is not read from a socket by a test: no Sentinel is started in the
  adapter's tests.
