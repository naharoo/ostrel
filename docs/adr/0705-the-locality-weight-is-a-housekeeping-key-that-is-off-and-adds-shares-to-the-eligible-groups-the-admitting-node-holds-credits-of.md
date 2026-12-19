# 0705. The locality weight is a housekeeping key that is off and adds shares to the eligible groups the admitting node holds credits of

- Status: Accepted
- Date: 2026-12-18

## Context

M8 steers a call to a group its admitting node holds a registration with credits of, so that the call can be dispatched and claimed in one Backend step ([ADR 0702](0702-a-call-is-dispatched-and-claimed-for-a-local-registration-in-one-backend-step-that-never-jumps-a-queue.md)). The maintainer decided that this is a weight among the groups eligible today, never a filter and never above [ADR 0119](0119-selection-weighs-a-groups-room-a-foreign-resume-is-refused-and-a-session-takes-over-only-the-attempts-of-its-registrations.md)'s eligibility rules, off by default until a benchmark says what it should be.

## Decision

- The key is `housekeeping.local_group_weight`, an integer from 0, default 0. It sits in `housekeeping` because the dispatcher already takes that section for its other tunings (`claim_grace`, `wait_recheck_interval`) and the key tunes the dispatch, not the traffic; a section of one key was not worth the plumbing.
- The weight is a number of extra shares. The draw of an `ANY` call asks for a number below `candidates + weight x (candidates with local credits)`; the first shares are the candidates, once each, and the rest go round the candidates with local credits. A candidate with local credits therefore counts `1 + weight` times against 1 for the others. "Local credits" is the part of a group's advertised credits that `members` says belong to the asking node ([ADR 0701](0701-members-takes-the-asking-node-and-each-group-carries-the-askers-slice-of-it.md)): a registration on this node that has advertised none earns no share.
- Weight zero asks the draw the bound `select` asks and takes what it takes for every draw, which `a_weight_of_zero_asks_the_draw_what_select_asks_it_and_takes_what_select_takes` pins by driving both through the same draws.
- `PREFERRED` and `TARGETED` take no weight; their locality comes from the combined step when their fixed group happens to be served here.
- The weight applies where the node dispatches an admitted call (the admission, and the waiting calls' dispatcher). The queue reaper's reselection of an unclaimed invocation, which no combined step follows, draws as before.

## Consequences

An operator turns locality on by one key and off by zero. The default changes nothing. What the weight should be is the benchmark package's finding.

## Alternatives considered

- A probability of taking a local group outright: a filter in all but name, and it would override the eligibility tiers.
- A multiplier on the share of the local groups (`1 + weight` as a fraction): the same effect with a float in the config for no gain.
