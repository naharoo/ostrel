# 0352. A long-poll that the drain ends reads the call once more

- Status: Accepted. Amends [0345](0345-a-request-or-wait-that-the-node-drains-is-answered-at-once-and-cancels-nothing.md)
- Date: 2026-12-14

## Context

ADR 0345 says that a long-poll GET answers "the status it last read" when the drain ends its wait, while the synchronous POST reads the call once more. When the call changed and the node started to drain in the same wake, the long-poll threw the change away and answered the older state, a `RUNNING` for a call that was `COMPLETED`, which the synchronous POST does not do.

## Decision

A long-poll that the drain ends reads the call once more and answers what it finds, like the synchronous POST does, with the `Preference-Applied` header it would have had. A read the Backend refuses is answered as that refusal. [§6.5](../spec/06-deployment-runtime.md) says "the status it reads as the drain ends its wait".

## Consequences

- The two answers of the drain decide the same race the same way, and no change announced before the drain is answered as if it had not happened.
- A drain costs a long-poll one more read of the Backend.
