# For ADR 1049 — what is now established about Python

*Written by assembly at `e5d841826`; replaces 1049's "Python's cause is not established" and its
conditional warning about construction counting, both of which are now out of date.*

**The conditional warning was right and the condition held.** Assembly moved Python's `began` to
count at the arming (`_Timer.__init__`), and moved the since-advance counter with it. That made
`asleep`'s second clause — enough begun since the last advance and none asleep — answerable by a
timer that was armed and not yet asleep, so the `advance` that followed would have missed it: the
same defect, by the same mechanism, as Rust's. It is fixed by the same split, with the same names:
`began` at the arming, `polled_since_advance` at the first poll.

**Two things qualify it.** First, **the state was unreachable through the seam the SDK uses**: no
`await` falls between `_Timer.__init__` and the registration into `_asleep`, so construction and
registration happen in one synchronous step and nothing can observe the gap — verified by reading
every `await` in the class and by a probe in which `settled` answered with the timer already asleep
and the following `advance` did not miss it. Python was therefore broken **in definition** and not
in behaviour, and was fixed for the definition: `PROTOCOL.md` and this ADR now define the two counts
differently, and a port agreeing by accident while contradicting the document is the divergence
worth closing. Second, **no Python test covered that clause at all** — Rust's
`settled_completes_once_enough_waits_are_asleep` caught the break immediately, where 1659 Python
tests and 125 scenarios were green with the defect in place.

**Python's original divergence now has a named cause, and it is not Rust's.** `Time.sleep_until` is
an `async def`, so what the SDK arms is a **coroutine**; `ManualClock.sleep_until` — the only place
the driver can count anything — does not run until the loop first steps that task. Measured:

    began before the loop steps the task: 0
    began after the task is cancelled:    0
    began after one step:                 1

So a timer the SDK arms and the select never reaches is counted **nowhere**, under either
definition, and **counting at `_Timer` construction cannot fix it**, because that construction is
itself inside the un-stepped coroutine. This is the shape of `Session.arm_timers`
(`responder/session.py:637`), which does `ensure_future(time.sleep_until(...))` for timers the loop
may never step.

**What would fix it is in the SDK, not the driver:** `Time.sleep_until` returning the source's
awaitable eagerly — a plain `def` returning `Awaitable[None]`, which is exactly what the
`TimeSource` protocol already declares at `timing.py:77`. `Time` adds a layer of laziness the
protocol does not require. **Assembly has not made that change**: it alters when a timer becomes
asleep and is therefore cross-port semantics, which is 9d's to rule on.

**What remains unestablished, stated as such.** That this mechanism is what makes `began: 2` fail
15 of 15 on Python is a **strong inference from the code and the numbers above, not a measurement**:
9d's `began: 2` scenario and the `begun` command row are not on assembly's tip, so the 15-play probe
still cannot be run there. The hypothesis wording in 1049 should not be softened on the strength of
this paragraph — what is established is the mechanism, not its responsibility for that symptom.
