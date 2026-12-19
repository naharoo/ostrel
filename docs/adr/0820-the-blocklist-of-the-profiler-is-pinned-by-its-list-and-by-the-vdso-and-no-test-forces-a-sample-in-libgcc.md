# 0820. The blocklist of the profiler is pinned by its list and by the vDSO, and no test forces a sample inside `libgcc`

- Status: Accepted
- Date: 2026-12-19

## Context

`Profiler::start` hands `BLOCKED_LIBRARIES` (`libgcc`, `pthread`, `vdso`) to `pprof`, which drops a sample whose
instruction pointer lies in one of them: unwinding from a signal handler inside the unwinder can take the lock
the interrupted code holds. Two tests pin it today: the profiler is given exactly that list, and a started
profiler takes no sample inside the vDSO where a profiler that blocks nothing does. The remaining wish was the same
behavioural test for `libgcc`.

## Attempt

A test that unwinds caught panics in a loop (most of the time spent inside the unwinder of `libgcc_s`) and compares
the stacks of a profiler that blocks nothing with those of the node's own. Read as every frame of every stack, both
profilers show addresses inside `libgcc_s`: an outer frame there only says the sampled code was called from the
unwinder, which the blocklist does not forbid. Read as the innermost frame, the control profiler showed no sample
inside `libgcc_s` either in two minutes of CPU, because the innermost frames of a stack taken from a signal handler
are the handler's own, so the instruction pointer that `pprof` tested cannot be told from the stack it returns.
A test that cannot show the control sampling there proves nothing about the blocked profiler.

## Decision

The pin stays as it is: the list is asserted, and the vDSO, whose samples are readable, is shown behaviourally.
No test forces a sample inside `libgcc` or `pthread`. The behaviour of those two entries is `pprof`'s own
(`is_blocklisted` against the library segments), and the list that reaches it is pinned.

## Consequences

If `pprof` stopped honouring a library name the vDSO test would still fail for the same code path, and the
unwinder entry would fail with it; a regression confined to `libgcc` alone is not caught. The profiler is a
diagnostic that is off unless the environment asks for it.
