# 0229. The Session reads the status of a closed stream without waiting, and a request hyper reports canceled is not trusted as unwritten

- Status: Accepted. Amended by [0675](0675-a-request-the-connection-handed-back-or-never-made-is-unwritten-and-is-sent-once-more-on-a-fresh-connection.md)
- Date: 2026-12-11

## Context

Two transport questions were left open by M2 and by the review of M3a part 2. Both are about what the locked `h2` 0.4.21, `hyper` 1.13.0 and `tonic` 0.14.9 guarantee, so the facts below are those of the sources of the versions in `Cargo.lock` (inside the build container's cargo registry).

**The status of a Session that ended.** A Responder that writes to its Session and finds the write half closed reads the incoming half once, with a waker that wakes nothing, to learn the status the node ended the Session with (`told_by_the_node`). It would misreport the end as a bare close if the status could arrive after the write half closed.

**A call started as its connection breaks.** A call that is handed to a connection that is closing can fail with the status `CANCELLED` ("operation was canceled") although the request was never written. The SDK submits again only a request it can prove unwritten, and does not treat that status as proof.

## Decision

**1. The read of the incoming half stays a single read that waits for nothing.** The locked sources order the two halves so that a closed write half implies that whatever the node sent before it ended the stream is already readable:

- The request body of a call is piped by `PipeToSendStream` (`hyper-1.13.0/src/proto/h2/mod.rs:149-167`), which ends, and drops the body the SDK writes into, only when `poll_reset` says the stream was reset (`h2-0.4.21/src/proto/streams/send.rs:416-427`, `state.rs:472-491`), when capacity closes, or when the body ended. The only other end of that task is the cancellation of a request whose response future was dropped before the response arrived (`hyper-1.13.0/src/proto/h2/client.rs:478-499`), which `hyper` triggers by a response future that was dropped before the response, while a Session holds its response already (the trigger itself was read in `hyper`, not exercised).
- A reset sets the state of the stream in the same step in which the connection task processes it, after the frames before it on the wire (`h2-0.4.21/src/proto/streams/recv.rs:923-944`). A reset that follows the end of the response keeps that end (`state.rs:261-265`). The events received before it, data and trailers, stay in the stream's receive buffer, and `poll_data` and `poll_trailers` give them out before they consult the state (`recv.rs:1246-1289`).
- `hyper`'s `Incoming` gives the buffered data and then the trailers (`hyper-1.13.0/src/body/incoming.rs:147-232`), reading a reset with `NO_ERROR` as a clean end; `tonic`'s `Streaming` turns trailers that hold a `grpc-status` into the error in the same call of `poll_next` (`tonic-0.14.9/src/codec/decode.rs:281-345,425-445`). One poll therefore returns the frames that were queued and then the status.

A test over the real transport drives `told_by_the_node` against a node that holds its status until released: before the release one read finds the `Welcome` and then nothing, and the write half is open; after the release and the awaited close of the write half, one read finds exactly the status. Removing the wait on the closed write half fails it, so the wait is load-bearing. It cannot hold `h2`'s own step (the trailers before the reset) open from outside, so the guarantee for that step is the reading of the sources above; a change of that order in a later version would show as this test failing intermittently or not at all, and the sources are the place to look. A stream that ended with no status (a transport that broke, or a reset with `NO_ERROR` and no trailers) is still reported as closed, as before.

**2. A request that `hyper` reports canceled is not trusted as unwritten, and the SDK does not submit again on it.** What the sources show:

- `hyper` produces `Kind::Canceled` on a client connection at three places, all of them before the request is given to `h2`: the sender finds the dispatch channel closed (`client/conn/http2.rs:178`, `:208`); the connection task ends with the request still queued (`client/dispatch.rs:90-98`, `Envelope::drop`); and a request parked for a stream that could not be opened when the connection closes (`proto/h2/client.rs:719-725`). The error carries the request back to the caller only through `try_send_request` (`client/dispatch.rs:173-200`); `tonic` calls `send_request` (`tonic-0.14.9/src/transport/channel/service/connection.rs:196`), which drops the request (`client/dispatch.rs:155-170`), so nothing but the error survives.
- The error then reaches the SDK as `tonic` made it: `Status::cancelled("operation was canceled")` (`tonic-0.14.9/src/status.rs:467`), with the `hyper::Error` as the source of the status. The code `CANCELLED` is also the code of a request the node cancelled, of a reset with `CANCEL` and of a call the caller cancelled, so the code proves nothing; the proof would be `hyper::Error::is_canceled` found in the source chain.
- `hyper` is not a dependency of the SDK, so the chain cannot be asked without adding one. More importantly, no test of the SDK can produce the error deterministically through `tonic`: the window is between the `poll_ready` of the buffered channel and the connection task noticing that the connection closed, and `tonic`'s channel is a buffered service in front of a reconnecting one (its source was not read for this decision), so a deterministic recipe would have to rely on the order in which the runtime polls the worker and the connection task, the only way found to place the request in the closing connection. A test that depends on the order in which a runtime polls two tasks is not a test that holds the interleaving open, and a signal the SDK would act on without a test that produces it is not trusted.
- A `GOAWAY` still proves nothing: `h2::Error` holds the debug data, the reason and who sent it, and no last stream id (`h2-0.4.21/src/error.rs:32`).

So the decision is to keep the rule unchanged: the SDK submits again a request it can prove unwritten (a connection that could not be made, a stream the node reset `REFUSED_STREAM`) and none other. The row of `docs/DEFERRED.md` is rewritten to say exactly what the sources show and what taking the signal would need.

**3. Three harness facts.** `settled()` of the SDK's responder tests, `ManualTime` and the end-to-end `Cluster::move_clock` follow the rules of the skill on determinism:

- `settled()` fails, naming what it waited for, after a bound of real time (the failure bound of the other waits of a paused-time test), because a paused sleep never ends while a task spins.
- A `ManualTime` sleep whose moment is reached takes part in the task's cooperative budget (`tokio::task::coop::consume_budget`) as a real timer does, so a loop that re-arms a timer that is already reached leaves the runtime a turn, and the bound of real time can fire; otherwise such a loop never leaves its poll.
- `Cluster::move_clock` waits for the acknowledgement of a followed Responder only while its process is running (`Liveness`), so a process that ended before it recorded its probe port, or whose port another process now holds, is not waited for until the bound.

## Consequences

- A leaky-test report of nextest on four `ostrel-registry` cluster-policy tests was not reproduced (three runs of the crate, five of those tests, no LEAK). Nextest reports a leak when a test's output handles stay open after the test process ended, which needs another process holding them; the crate starts none, so the code shows no cause. The one remaining explanation is nextest's own reader missing its leak timeout on a starved host, as on the loaded host of the earlier run: not a product defect, closed.
- The Session's end keeps its status without a wait that could itself be a source of timing; the ordering it rests on is named, with its place in the locked sources, for whoever upgrades `h2`, `hyper` or `tonic`.
- A call that is started in the instant after its connection broke can still fail without having been written. This is unchanged and recorded.
- A paused-time test that hangs because the product spins now fails with a message after the bound; a loop on an already reached `ManualTime` timer no longer starves the runtime.

## Alternatives considered

- **Wait on a condition in `told_by_the_node`.** Rejected: the condition is the one the read already establishes, and a bounded wait there would add a real-time quantity to a path whose order the sources fix.
- **Trust `is_canceled` and resubmit.** Rejected for lack of a deterministic test through the transport the SDK uses; see the Decision. It stays open in `docs/DEFERRED.md` with what it would need.
