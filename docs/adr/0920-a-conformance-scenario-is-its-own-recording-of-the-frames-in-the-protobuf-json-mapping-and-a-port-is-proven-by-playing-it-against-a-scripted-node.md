# 0920. A conformance scenario is its own recording of the frames in the protobuf JSON mapping, and a port is proven by playing it against a scripted node

- Status: Accepted
- Date: 2026-12-19

## Context

Four SDKs must speak one wire protocol the same way: the same frames in the same order, the same headers, the same
refusals. The Rust SDK is proven by its own tests and by the end-to-end scenarios against a real node. A port in
another language cannot reuse those, and a real node as the peer hides what a port got wrong when the node is lenient.
The milestone asks for recorded frame sequences that every port is played against.

## Decision

- **One format, written by hand and by recording alike.** A scenario is a YAML file under `sdks/conformance/scenarios`
  whose steps are the conversation: what the client is expected to send (`expect`), what the node sends (`send`,
  `reply`, `finish`, `reset`, `go_away`, `hangup`), and the commands the driver is given. A conversation seen
  elsewhere becomes a scenario by writing its frames in order. There is no second, binary, format.
- **Frames are the protobuf JSON mapping** with the proto field names (`call_id`), 64-bit integers as strings, enums
  by name, durations as `5s` and bytes as base64, for the types of `ostrel.gateway.v1`. A frame the node reads is
  rendered with every default present, so a scenario can say `cancel_requested: false`. A frame a scenario writes may
  leave fields out, and a field the type does not have fails the load: a typo is a failure before the run.
- **Matching is a pattern language** whose operators all start with `$` (captures, `$any`, `$absent`, `$uuid`,
  `$regex`, the comparisons, `$one_of`, `$csv_set`, `$csv_superset`, `$exact`, `$each`, `$len`, `$utf8`). An object
  matches by the keys it names; a capture binds once and later uses must agree; a failed match binds nothing.
- **The scripted node does only what a scenario says.** It serves the five rpcs of the Gateway service and the token
  endpoint on ports of its own, keeps what a client sends in order with its half-close or reset after it, and writes
  messages, trailers, `RST_STREAM`, `GOAWAY` and hang-ups only on a step. What the client did that no step accounts
  for (an rpc nobody accepted, a frame nobody read) fails the scenario after its last step.
- **Absences are fenced.** A negative is read only after a step that waits for something the client does; the loader
  refuses an `expect_none` whose `after` label is on any other step. No scenario waits for a time to pass; a bound
  only decides how soon a failure is reported.
- **The driver is a process.** A port is proven by a driver program in its language that speaks the line protocol
  (ADR 0921); the runner is the Rust crate `ostrel-sdk-conformance`, which no port reimplements.

## Consequences

- A scenario written once is a test of every port, and a failure says the step and where the frame differs.
- The runner is itself proven first, by self-test scenarios against a driver with no SDK (and the same scenarios
  against a driver that does nothing, which every one must fail).
- A port's driver must expose the commands the scenarios use, a cost paid once per language.
- YAML reads `YES` and `NO` as booleans: the enum values are quoted in scenarios, and the README says so.

## Alternatives considered

- **Binary captures of a real session.** They record what one implementation did, including what it did by accident, and
  cannot say which differences matter; a pattern says which do.
- **A scenario per language.** The protocol would drift apart, which is the failure this milestone exists to prevent.
- **The real node as the peer.** It is the end-to-end suite's job; here the peer must misbehave on cue.
