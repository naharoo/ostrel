# 0470. A winning result is already answered with the attempts it superseded

- Status: Accepted
- Date: 2026-12-15

## Context

The `DEFERRED.md` row on superseded attempts said the move a completion answers names only the attempt that
completed, so the attempts the Backend ended because another result won had no `ostrel.attempt` span and no count
in `ostrel_attempts_total`. Two shapes were open: name them in the move, or mark them ended in the record with a
reason.

## Decision

Neither needs building. Both adapters already end a superseded attempt in the same step as the win
(`CANCELLED`, executed `UNKNOWN`, with its `ended_at`) and every move is the difference between the phases of all
the call's attempts before and after the step, so the move of a winning result already lists each superseded
attempt as `Running` or `Stopping` to `Ended`. The core already describes and counts every attempt of a move that
entered `Ended`. The smaller shape is therefore the one that exists: the move names them, and the record needs no
reason field.

What was missing was a pin: F35 covers a unicast call only. F385 pins it for a branch of a Broadcast on every
adapter, and a node test pins that the superseded attempt has its own span and is counted in
`ostrel_attempts_total`.

A Broadcast branch cancelled by a Collect Policy is not superseded: its attempt is told to stop and ends when it
answers or its stop grace runs out, which a move already describes.

## Consequences

- The row of `DEFERRED.md` is deleted; nothing is stored differently and the Redis layout version does not move.
- Conformance F385 (new) and the node test pass on arrival; each was seen to fail when the superseding step stops
  ending the attempt (memory and Redis) or when the node measures only the first attempt of a move.
