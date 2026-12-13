# 0288. A listener that is full says so once, then counts the connections it refused each ten seconds

- Status: Accepted. Amends [0283](0283-a-connection-past-max-connections-is-closed-as-it-is-accepted-before-a-byte-of-it-is-read.md)
- Date: 2026-12-13

## Context

[0283](0283-a-connection-past-max-connections-is-closed-as-it-is-accepted-before-a-byte-of-it-is-read.md) logged a warning for every connection it refused. Once a listener is full, a peer that can reach the port sets the log rate, and `DEFERRED.md` leaned on the connection limits to bound the log volume of a refused user token.

## Decision

A full listener writes its first refusal at once and then at most one warning in ten seconds of the node's clock, which carries `refused`, the number of connections refused since the last line. The count is kept for the listener's serving task alone; nothing is shared.

## Consequences

- The log volume of a flood is one line in ten seconds per listener, and an operator still sees that it happened and how large it was.
- The line after the first is written by the next refusal after the interval, not by a timer: a flood that stops leaves its last count unwritten until the next refusal.
