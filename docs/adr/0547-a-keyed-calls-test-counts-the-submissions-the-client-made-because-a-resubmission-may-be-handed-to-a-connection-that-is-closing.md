# 0547. A keyed call's test counts the submissions the client made, because a resubmission may be handed to a connection that is closing

- Status: Accepted
- Date: 2026-12-16

## Context

`a_keyed_call_whose_connection_the_peer_resets_at_open_is_submitted_again_every_time` counted the connections its fake peer accepted and expected one per submission. A keyed call's resubmission goes to the channel every rpc shares; after a submission breaks, the next one can be handed to the connection that is still closing, is cancelled there before anything was written, and spends one of the four submissions without opening a connection. The call still ended `UNAVAILABLE` with executed `UNKNOWN` after four submissions, but the peer had accepted three connections. The ordering is the client's against hyper's connection task, which nothing in the test orders (the investigation behind this record found the same test and the same code on `master`).

## Decision

The test counts what holds in every ordering: the submissions the client makes, counted at the `invoke` seam of the rpcs the client is built over, which must be exactly four. The fake peer counts nothing. Its accept loop fails the test on an accept error (it is joined and read at the end of the test) instead of ending silently, which a miscount would have hidden. The product is unchanged.

The count of `HEADERS` frames the peer received is not asserted either: it can be lower than the submissions for the same reason, so no exact value would hold in every ordering.

## Consequences

No test counts connections as submissions: the sweep over `ostrel-sdk` and `ostrel-e2e` found `counting_proxy` (counts connections as connections, for the abandon rule), `GoAwayPeer` (counts `HEADERS` frames of one unkeyed submission), the TLS token peer (counts secrets), the `Proxy::accepted` reads in `registrations` (a lower bound) and `refused_streams` (a refused stream is submitted again on a fresh connection by rule, so two connections are exact).

A resubmission handed to a connection that is closing spends one submission there. Whether a keyed resubmission should take a fresh connection is the maintainer's question, recorded in `M6.md`.
