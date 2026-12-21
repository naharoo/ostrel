# The driver line protocol

The driver of an SDK is a program the runner starts with `sh -c "exec <command>"`. It speaks JSON lines: one object
per line.

| Direction | Line | Meaning |
|---|---|---|
| driver → runner | `{"ready": true, "sdk": "<name>/<version>"}` | First line, once it can take commands. |
| runner → driver | `{"id": "<id>", "cmd": "<name>", …arguments}` | Run `cmd`. `id` and `cmd` are reserved; the arguments are the other keys. |
| driver → runner | `{"id": "<id>", "ok": <value>}` | `cmd` ended with that result. |
| driver → runner | `{"id": "<id>", "err": <value>}` | `cmd` ended with that error; a scenario may expect it. |
| driver → runner | `{"event": …}` | Allowed, ignored. |
| runner → driver | `{"id": "quit", "cmd": "quit"}` | Finish and exit with 0. |

Commands run concurrently: the driver reads the next line while a command is still running and answers each
under its own `id`, in any order. Standard error is for the person reading a failure; the runner shows it when the
driver exits abnormally. Any other line on standard output fails the scenario.

## The environment

| Variable | Value |
|---|---|
| `OSTREL_ENDPOINT` | `http://127.0.0.1:<port>`, the scripted gateway (plaintext HTTP/2). |
| `OSTREL_TOKEN_ENDPOINT` | `http://127.0.0.1:<port>`, the token endpoint (HTTP/1.1, `/oauth2/token`). |
| the scenario's `driver_env` | Added. |

## The time commands

Every port implements these; the SDK under test is built with the seam described in `README.md`.

| Command | Arguments | Answers |
|---|---|---|
| `advance` | `ms` | Moves the manual clock by `ms`, wakes every timer it reaches and answers `{"now_ms": n}` once each woken timer has ended (it was polled to its end and counted in `ended`) or been dropped. It does not wait for what the SDK does after its timer ended, such as writing a frame: a scenario orders that by reading what arrives. |
| `asleep` | `wait`, `count?` (1) or `began` | Completes once at least `count` timers named `wait` are asleep now, however long ago each began, or once `count` began since the last `advance` and none is asleep (a wait of no time begins and ends and is never asleep): `{"asleep": n, "ended": m}`, read at that moment. With `began: n` instead of `count` it completes once `n` timers named `wait` have begun in all, whether they are asleep, ended or dropped: `{"asleep": n, "ended": m}`, read at that moment. `count` and `began` are alternatives, and `began` is a positive whole number. |
| `waits` | | `{"asleep": {name: n}, "began": {name: n}, "ended": {name: n}}`. |
| `jitter` | `draw` in `[0, 1)` | Every back-off draws that fraction of its jitter range from now on. 0 by default. |

## The commands of the rpc vocabulary

The commands that start a call, serve, cancel and so on are listed beside the scenarios that use them, in
`vocabulary.md`.

## Frames a scenario writes that the proto's names cannot

The runner, not the driver, resolves `{$raw_enum: N}` and `{$unset: true}` in a frame the scripted node sends, so the
driver sees only the bytes: an enum field carrying a number its SDK's enum does not name, or a field that is not
present. A driver adds nothing for them. `$unset` changes no byte compared with leaving the key out; `$raw_enum`
writes the number as one varint, ten bytes when it is negative. The forms, where each may stand and what is refused
at load are in `README.md`, "Frames and patterns".

### Implementing the clock

- `advance` takes the timers whose moment it reached out of the asleep set, remembers them as woken, wakes them, and
  completes when none of them is still woken. A timer leaves the woken set when it is polled and ends, or when it is
  dropped (its task was cancelled). Count them and wait on the clock's own change signal; nothing sleeps.
- A timer is *asleep* from the first time it is polled and found not yet due until it ends or is dropped. A timer
  that is due the first time it is polled begins and ends without ever being asleep.
- A timer has *begun* when the SDK arms it, whether or not anything ever polls, awaits or completes it: a timer
  that is armed and dropped without a single poll has begun, and one that is polled many times has begun once. `began`
  and `asleep` with `began: n` count that instant, so the total never depends on when a runtime got round to polling
  a timer; it cannot say a timer was used. The count `asleep` reads for its second clause, what began since the last
  `advance` with none asleep, is of timers that were polled, because a timer that is armed and not yet polled is not
  asleep and an `advance` would miss it.
- `asleep` with `count` can be answered by a timer other than the one a scenario means. Its first clause is met by a timer
  that is asleep now, which is the old timer of a wait the SDK has yet to re-arm after reading a frame the scenario just
  sent; its second is met by a timer that began and was dropped since the last `advance`. `began` reads the total of timers
  that began, which only grows, so it names the timer: with `began: 2` after one timer began, it is the second. It assumes
  every SDK arms a new timer each time it waits for a frame, as the scenarios that count `ended` of a name already assume;
  an SDK that kept one timer and moved its deadline would stay at 1 and the step would never complete.
- What a scenario reads after an `advance` is `waits`: `ended` of a name is absent when its timer has not fired,
  which is how a scenario proves a wait is not over yet. It never proves that by waiting for a frame that does not
  come.
