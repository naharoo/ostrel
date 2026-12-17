# 0588. The TLS files of a port are read on a blocking thread, and a look that is still going on is not begun again

- Status: Accepted. Amends [0348](0348-a-listeners-tls-material-is-read-again-on-the-nodes-clock-and-a-reload-that-fails-keeps-the-old.md). Amended by [0674](0674-a-look-at-the-tls-files-that-panics-is-said-in-the-log-and-never-stops-the-looks-after-it.md)
- Date: 2026-12-16

## Context

The reload of a port's certificate and key ran in the `select!` that accepts its connections, reading the files synchronously, so a stalled secret mount stalled accepting on that port for as long as the read blocked.

## Decision

- The look at the files runs on a blocking thread. The accept loop awaits it in the same `select!`, which is a wait, not a read, so an accept is served meanwhile with the acceptor then held: a connection accepted during a look gets the old or the new certificate, never an error, because the swap is made under a lock held only to replace it.
- The wait for the next look is made at once, on the node's clock as before, and a look that is still going on when it ends is not begun again, so looks never pile up behind a read that does not end. A look says how many have ended (`Reloadable::looks`), which the tests wait on.
- A look that fails keeps the acceptor held and says so in the log as before, on the subscriber of the task that began it.

## Consequences

A hung mount costs a port its renewals, not its accepts. A node that stops while a read is stuck waits for that read at runtime shutdown.
