# 0709. The combined step follows the claim's rules for every op, every path and every repeat

- Status: Accepted
- Date: 2026-12-18

## Context

[0702](0702-a-call-is-dispatched-and-claimed-for-a-local-registration-in-one-backend-step-that-never-jumps-a-queue.md) says the step claims only where a claim of the registration would, and that misuse is `Invalid` and writes nothing. A review of the two adapters found where they narrowed or disagreed: the check for an older invocation read only the call's own op, an already-elapsed queue expiry was claimed where a dispatch followed by a claim leaves it to the `Queue` reaper, a wrong group or op was `Invalid` only for an admitted call with a live registration, and the memory and Redis adapters answered a repeat differently.

## Decision

- **Every op of the registration.** An older invocation of any op the registration serves, in the group's queue or the unassigned queue, holds the step (`OlderInvocationWaits`), as a claim takes the oldest head across all its ops. The pass bound applies to each queue read.
- **A queue expiry that has come** is answered `QueueExpired` and the call is only dispatched, as a claim does not take an invocation whose queue expiry has come. It comes after `GroupAtLimit` and before `KeptFromTheRegistration` in the order: `CallNotAdmitted`, `RegistrationNotLive`, `NoCredits`, `GroupAtLimit`, `QueueExpired`, `KeptFromTheRegistration`, `OlderInvocationWaits`.
- **Misuse is decided before any write on every path.** A group or an op that is not the registration's is `Invalid` whenever the Backend still holds the registration (live or lapsed, held by any Session) and the call exists, whatever state the call is in. A registration the Backend does not hold cannot be checked and is `RegistrationNotLive`; one it still holds with its lease ended is checked and is `Invalid`. When a Backend stops holding a lapsed registration is its storage's own (Redis drops the hash at the lease end with its native expiry, memory when the registration is swept), so a step meant for a lapsed registration answers `Invalid` before that point and `RegistrationNotLive` after it; both answers are safe, and the conformance rows pin each side (a lapsed registration on the injected clock, a deregistered one).
- **A claim id belongs to the method that used it.** A claim id used by `claim_invocations` is a `Conflict` for `dispatch_and_claim` and the reverse; a repeat is recognised only within the same method.
- **Validation precedes recognition.** A step with a target, queue expiry, preference wait or lease the Backend cannot represent is `Invalid` also when it repeats a claimed step.
- **A repeat answers the claim, not the call.** A repeat of a claimed step answers `Claimed` with `Made::Replay` and no outcome, however far the call has gone; the outcome travels the result path.

Redis already held the last three; the memory adapter changed.

## Consequences

The two adapters answer one set of conformance rows (F444 to F454). A step for a multi-op registration falls back to the plain dispatch more often, never claims out of order. A caller that matched on `NotClaimed` meets one reason more.

## Alternatives considered

- Reporting an expired queue time as `KeptFromTheRegistration`: it names a different cause and the node's counters tell them apart.
- Remembering a degrade under its claim id: a plain dispatch already answers its repeat as stale.
