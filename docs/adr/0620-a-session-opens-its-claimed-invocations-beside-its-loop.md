# 0620. A Session opens its claimed invocations beside its loop

- Status: Accepted
- Date: 2026-12-17

## Context

Opening a claimed invocation, reading the types and streams it declares and opening the watch of its stream's call waited, inside the loop of the Session, for a key the provider could not give yet. For as long as one tenant's key was unreachable the Session read no frame, heartbeated nothing, claimed nothing and delivered nothing to any Responder on it, and calls queued behind it could expire. The safety of delivering only an attempt the Backend still lets run was closed beside this; the wait itself was left.

## Decision

- The opening is one step of the Session, run beside its other steps (a claim's invocations are spawned one by one, each as a `Delivery` step), in a bucket of its own that takes none of the slots `STEPS_IN_FLIGHT` bounds; the credits of the registrations bound it. The check that the attempt is still live after a wait stays in the opening, where it was.
- The loop writes the invocation when its step ends, books what it sent and gives the credit back for one that is not delivered. `Drained` and the end of a Session wait for the openings as for any other step.
- A stop for an attempt whose invocation is being opened is kept and told once after the invocation is written, so that the Responder never hears the stop of an invocation it was not sent; one kept for an invocation that is not delivered is dropped. The order of the invocations of one claim is the order their openings end in.
- A Session whose Responder stopped reading learns it when the opening ends, so a claim may begin meanwhile; one claim at most, as before the credit of an undelivered invocation is given back.

## Consequences

A key that never comes holds one invocation, bounded by the call's deadline, and no Session. A claim made for a Session that is gone is a call the Backend queues again after its lease.
