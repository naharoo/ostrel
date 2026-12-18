# 0589. A first request whose header is incomplete has the first request bound, whatever the idle bound is

- Status: Accepted. Amends [0320](0320-an-http1-connection-that-idles-between-requests-is-bound-by-the-keepalive-of-its-listener.md)
- Date: 2026-12-16

## Context

Hyper reads a header under one timer, which starts when a connection is first read and again after each response. The bound a listener sets for the idle gap of an HTTP/1.1 connection, `keepalive.interval` plus `keepalive.timeout`, was therefore also the bound of a first request whose header is incomplete, and a keepalive below 30 s ended such a connection before the 30 s the first request is allowed. The plan recommended documenting this; the decision is to build the second bound.

## Decision

- Each HTTP/1.1 connection of a port that has both bounds reads its headers with a timer of its own on the node's clock. Until a request has reached the service, no wait it makes is shorter than the first request bound; from then on it makes the wait it is asked for, the idle bound.
- A connection that idles after a request is ended at the idle bound and a first request whose header is incomplete at the first request bound, on the same listener. A port with no first request bound (the control port and the ops port) is unchanged.
- HTTP/2 keeps its PING timers, which this timer does not touch; the first request bound still ends an HTTP/2 connection that sends no request.

## Consequences

A slow client of a listener with a short keepalive keeps its connection for the first request bound, which is what the configuration says it is allowed. No connection holds a place longer than before: the first request bound already ended it.
