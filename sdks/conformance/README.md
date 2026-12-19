# SDK protocol conformance

One set of scenarios proves that every SDK speaks the gateway protocol the same way. A scripted HTTP/2 node
plays the gateway and the token endpoint; a driver (a small program written with an SDK) is told what to do on its
standard input; the runner checks, step by step, that what the SDK put on the wire is what the scenario says and
that it did nothing else.

```
just sdk-conformance rust        # the Rust SDK, through crates/ostrel-sdk-conformance/src/bin/rust_driver.rs
ostrel-sdk-conformance run --driver "<command>" [--scenarios <dir>] [--scenario <name-with-stars>] [--junit <file>]
```

The runner exits 0 when every scenario passed, 1 when one failed, 2 when nothing could be played. It prints `PASS` or
`FAIL <name>: <why>` per scenario and, with `--junit`, writes a JUnit report.

| Path | What |
|---|---|
| `scenarios/caller/`, `scenarios/responder/` | The scenarios every port must pass. |
| `selftest/` | Scenarios that prove the runner against a driver with no SDK; not for ports. |
| `PROTOCOL.md` | The driver line protocol, its commands and the time seam. |

## A scenario

```yaml
name: reattach_after_loss          # unique, [a-z0-9_]; the file is named after it
summary: one line a person reads in a failure
covers: ["§22.4 re-attach"]        # what it proves, for the coverage check
driver_env: {SOME_SETTING: x}      # optional, added to the driver's environment
steps:
  - command: {cmd: invoke, as: c1, wait: false, with: {op: acme.orders.v1.Orders/Create}}
  - accept: {rpc: Invoke, as: s1, headers: {ostrel-sdk: {$regex: '^ostrel-[a-z]+/\d+\.\d+\.\d+$'}}}
  - expect: {from: s1, frame: {header: {op: acme.orders.v1.Orders/Create, timeout: {$le: 60s}}}}
  - send: {to: s1, frame: {accepted: {call_id: c-1, keepalive_interval: 5s}}}
```

A scenario is loaded and checked as a whole before anything runs: an unknown field, a name used before it is
introduced, a pattern that does not compile or a step in the wrong place fails the load, never the run.

### Steps

| Step | Does |
|---|---|
| `command: {cmd, as?, wait?, with?, result?, error?}` | Tells the driver to run `cmd`. With `wait` (the default) it waits for the answer and matches `result` (or `error`, the error the driver reports). Without, `as` names it for a later `completes`. |
| `completes: {command, result?, error?}` | Waits for a command that was started with `wait: false`. |
| `accept: {rpc, as, connection?, headers?, request?}` | Waits for the next rpc of that kind the client opened and names it. `rpc` is `Invoke`, `Attach`, `Cancel`, `GetCall`, `Session` or `Token`. `headers` are matched with the pseudo-headers (`:path`, `:method`, `:authority`); `connection` is the number of the connection (1, 2, …, in the order they were made); `request` is the one message of a unary rpc, or `{form: …}`, `{json: …}` or `{raw: …}` for a token request. |
| `expect: {from, frame}` or `{from, end}` | The next thing the client sent on a stream: a frame matched against the pattern, or its end: `half_close`, `reset` or `reset:CODE`. |
| `send: {to, frame}` | A frame the node writes on a streaming rpc. |
| `reply: {to, message}` or `{to, http_status, body}` | The one answer of a unary rpc, or of a token request. |
| `finish: {stream, status?, message?}` | Ends a stream with a gRPC status (`OK` by default). |
| `reset: {stream, code}` | `RST_STREAM` with an HTTP/2 error code by name. |
| `go_away: {connection, graceful?, code?}` | `GOAWAY`: graceful by default; with `code` it is abrupt with that code. |
| `hangup: {connection}` | Drops the connection without a word. |
| `connections: accept \| refuse` | Whether the node takes the connections it is offered. |
| `until: {connections?, refused?, exchanges?}` | Waits until the node has counted at least that many. |
| `expect_none: {after, rpc \| stream}` | An absence: no rpc of that kind is waiting unaccepted, or nothing is unread on that stream. |

Any step can carry `label: name`, which `expect_none.after` refers to.

### Frames and patterns

Frames are written in the protobuf JSON mapping with proto field names: `call_id`, not `callId`; 64-bit integers
as strings; enums by name; durations as `5s`; bytes as base64 (`{$utf8: text}` says it in text). A frame
the node reads is turned into that JSON with every default present, so a pattern can say `cancel_requested: false`.
A frame the scenario writes may leave out any field.

YAML reads `YES`, `NO`, `ON`, `OFF` and `NULL` as other types. Quote the values of those enums:
`executed: 'YES'`.

A pattern is a value that must equal what arrived, an object matching by the keys it names (others may be
there), or one of these:

| Pattern | Matches |
|---|---|
| `"$name"` | anything; binds `name` once, and a later `"$name"` must agree. A failed match binds nothing. `"$$x"` is the literal `$x`. |
| `{$any: true}` / `{$absent: true}` | any value / no such field (null counts as absent) |
| `{$uuid: true}`, `{$regex: '…'}` | a UUID, a string matching the regular expression |
| `{$eq: x}`, `{$ne}`, `{$lt}`, `{$le}`, `{$gt}`, `{$ge}` | comparisons of numbers and durations, exactly (the operand may be a capture) |
| `{$one_of: [..]}` | one of the values |
| `{$csv_set: [..]}`, `{$csv_superset: [..]}` | a comma separated string with exactly / at least those items, in any order |
| `{$exact: {..}}` | an object with exactly those keys |
| `{$each: p}`, `{$len: n}` | every item of an array matches `p`; the array has `n` items |
| `{$utf8: text}` | base64 bytes of the text |

Values bound by a capture are used in later steps as templates: `send: {frame: {accepted: {call_id: $id}}}`.

### What fails a scenario besides a step

After the last step the node's run ends, the driver is told to quit, and everything the clients wrote is read.
The scenario fails on: an rpc nobody accepted, a frame, half-close or reset on an accepted stream nobody read, a path
the node does not serve, anything the driver wrote outside the protocol, or a driver that exited abnormally.
What the node itself does to a connection (`go_away`, `hangup`) or after the run has ended is never recorded as
the client's.

### Absences

A negative is read only after the opposite had its chance: `expect_none.after` names a step that waits for
something the client does (an `accept`, `expect`, `completes` or `until`); a label on any other step is refused when
the scenario loads. Across connections nothing orders the arrival of what two clients sent, so a scenario that
reads an absence of another connection first waits on `until: {exchanges: n}`.

No scenario waits for a time to pass. A step that waits for something that never comes fails after a bound that
decides only how soon the failure is reported (`--bound-seconds`, 30 by default).

### Recorded frame sequences

A scenario is the recording of a conversation: the `accept`, `expect`, `send`, `reply`, `finish`, `reset` and
`go_away` steps in order, each frame in the JSON mapping above. A conversation seen on a wire (a Rust test, a
gateway log) becomes a scenario by writing its frames in order, the client's as `expect`, the node's as `send`.
There is no second format. Why: ADR 0920.

## The time seam a port needs

A port that sleeps on a real clock cannot be ordered: the scenarios would wait for a keepalive silence in real
time. A port therefore reads time through one seam, as the Rust SDK does (ADR 0228), and the driver fills it
with a manual clock:

- Every timer of the SDK has a name (the Rust SDK's are `sdk-keepalive-silence`, `sdk-detach-grace`,
  `sdk-call-deadline`, `sdk-resubmission-window`, `sdk-resubmission-backoff`, `sdk-reattach-backoff`,
  `sdk-reattach-deadline`, `sdk-token-request`, `sdk-session-heartbeat`, `sdk-session-progress`,
  `sdk-session-drain`, `sdk-session-settle`, `sdk-reconnect-backoff`, `sdk-reconnect-deadline`,
  `sdk-handler-deadline`, … a port uses the same names).
- The seam gives a monotonic reading, a wall reading and `sleep_until(name, moment)`. The sleep is lazy: nothing
  is registered before it is first polled.
- The driver's manual clock stands still until the `advance` command moves it, and then wakes every timer it
  reaches. It counts, per name, the waits that began, that are asleep and that ended.
- `asleep` completes once a timer of that name began and is either asleep or over (a wait whose draw was zero is
  never asleep), so a scenario orders its `advance` on a condition and never on a delay.
- The jitter of a back-off is drawn from a fixed value the scenario sets with `jitter`, so the instant a back-off
  ends is a number the scenario can name.
- Nothing else in the port may read a clock or sleep.

`PROTOCOL.md` gives the commands. The runner itself never waits on time and is never moved by it.
