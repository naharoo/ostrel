# 1094. A harness container is handed out by its published port once the service has answered there, and not at its ready line

- Status: Accepted
- Date: 2026-12-21

## Context

The containers the end-to-end harness and the Redis adapter's tests start are waited on at a line the service
prints, and then handed out by their published port. The host reaches a published port through the container
runtime's forwarder, which can open the port later than the service says it is ready, and can accept a connection
and close it before the service has been asked anything. A connect therefore proves the forwarder and never the
service. The test kits closed this window for the nodes they start; the harness's own containers had not.

What each line means, relative to the socket of the image the harness runs:

| Container | Its line | Relative to its socket | Basis |
|---|---|---|---|
| Redis, Valkey, replica (`redis:7.0-alpine`, `valkey/valkey:7.2-alpine`) | `Ready to accept connections` | printed after the listen: the service listens inside the container when it is printed, so the window is the forwarder's alone | read (the server logs it after binding); on OrbStack a probe loop saw a refused connection and then `+PONG`, never an accept that closed, and the first `+PONG` came 50 to 63 ms after the line's timestamp, which includes the probe's own cadence and is no bound |
| Sentinel (`redis-sentinel`) | `Sentinel ID is` | printed after its listen, as Redis's line is | read; measured the same way, 54 to 59 ms to the first answer |
| Redis serving TLS only (adapter tests) | `Ready to accept connections` | the same | measured: a one-byte ClientHello sent to the TLS port is answered by Redis 7.0 and Valkey 7.2 alike with a TLS alert record (`15 03 03 00 02 02 32`); a plaintext `PING` gets an alert from Redis and a silent close from Valkey, so it cannot tell Valkey from a forwarder |
| Keycloak | `Listening on:` | the HTTP port listens, but the realm is not served yet | read; the harness already polls the discovery document through the published port, which is a request the service answers |
| Selenium Firefox | `Started Selenium Standalone` | its port is never published: the container joins the test runner's network (or the host's), and the harness polls `/status` on that address | read |

Of these, the Redis, Valkey, replica and TLS servers of the harness and the adapter's tests, and the TLS Sentinel
of the adapter's tests, are handed out by a published port after a log line alone. The harness's Sentinels are
reached at their address on the container network, which no forwarder is in, and need no change.

## Decision

A container handed out by a published port is taken as ready at its ready line **and then** when the service
answers a request through that port:

- Redis, Valkey and the replica answer `PING` with `+PONG`; the harness's `published_port::until_answers_ping` and
  the adapter's `published_port::until_answers` ask it in a connection of its own for each attempt.
- A TLS-only server is sent a handshake record whose ClientHello is one byte long (a plaintext command is answered by Redis with an alert but by Valkey with a silent close, which a forwarder does too) and answers with a TLS alert record in both. Its first byte is a
  byte only the service sends, whatever certificate a client would have to present, so the wait is the same for a
  server that demands client certificates as for one that does not.

Each attempt is bounded, and the attempts are bounded as a whole; the wait is ordered on the answer and never on a
duration. A failure names the container, the `host:port` and what the last attempt found (the connection failed,
closed before answering, answered something else, or did not answer within the attempt's bound), and the container,
which the caller still holds, is removed with it.

The bounds are values the wait takes, so that a test holds the race open with a fake that accepts and says nothing,
accepts and closes, answers text, or never answers, and reads the outcome without waiting for a real container.

## Consequences

- A Redis the harness hands out has answered through the port its nodes will use. A forwarder that opens late or
  accepts and closes no longer fails the first command of a scenario.
- The adapter and the harness each hold their own copy of the wait, because the adapter's test support cannot be
  depended on by the harness (the harness depends on the adapter) and the harness cannot be depended on by the
  adapter. A third container family would be the occasion to move it to a crate both may use.
- The TLS wait proves that the service reads and answers on the port, not that a client with certificates can
  complete a handshake; that is what the adapter's own TLS tests assert.
- Not tested without the real image: that each real server's first answer after its line arrives within the wait's
  bound on a loaded Docker Desktop. The fakes prove the wait's logic; the container-backed suites exercise it.
