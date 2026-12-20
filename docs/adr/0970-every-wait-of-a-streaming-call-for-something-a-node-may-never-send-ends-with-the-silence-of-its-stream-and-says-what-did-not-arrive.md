# 0970. Every wait of a streaming call for something a node may never send ends with the silence of its stream, and says what did not arrive

- Status: Accepted
- Date: 2026-12-20

## Context

A streaming call waits on a node at five points: for the node to answer the headers of the stream, for `Accepted`, for the next item, for the response of a stream-request and for credit to send. Any of them can wait for something a node never sends. The Rust SDK bounds the second to fourth by the keepalive silence of the stream and leaves the first and the last unbounded or bounded only by that silence. A wait without a bound hangs a caller, and a failure that does not say what did not arrive sends a person to the wrong place.

## Decision

Each wait has a bound on the injected clock, and the failure names what did not arrive:

| Wait | Ends when | The failure says |
|---|---|---|
| The headers of the stream | no node answered within the shorter of the bound of an attempt and the call's timeout (`sdk-rpc-attempt`) | `no node answered within the bound of an attempt`: `UNAVAILABLE`, executed `UNKNOWN`, the connection abandoned |
| `Accepted` | the stream carried no frame for three keepalive intervals, thirty seconds each until `Accepted` names another (`sdk-keepalive-silence`) | `the call's stream carried no frame for 90s, so the gateway serving it is gone`, as `UNAVAILABLE`, executed `UNKNOWN` |
| The next item, the response | the same silence, counted from the last frame, a keepalive included | the same text under `STREAM_INTERRUPTED`, executed `UNKNOWN` |
| Credit to send | the call ends, which is the previous line | `SendException`: `the call ended before the credit for an item of N bytes arrived` |

A wait ended by an interrupt of the thread restores the interrupt and fails as an interrupted wait: for a send a `SendException` of kind `INTERRUPTED`, for a read the interrupted wait of the clock seam.

The streaming `Invoke` takes its place in the same bound as the unary one: the Java SDK bounds it where Rust does not, because a caller that opened a stream and heard nothing has no later point that would end the wait.

## Consequences

No caller thread waits on a node without a bound that the test clock can move; the tests for each row move the clock only after the timer they rely on is pending.
