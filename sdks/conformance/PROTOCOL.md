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
| `advance` | `ms` | Moves the manual clock by `ms`, wakes every timer it reaches and answers once the woken timers ran: `{"now_ms": n}`. |
| `asleep` | `wait`, `count?` (1) | Completes once a timer named `wait` began since the last `advance` and either `count` are asleep or it ended: `{"asleep": n, "ended": m}`. |
| `waits` | | `{"asleep": {name: n}, "began": {name: n}, "ended": {name: n}}`. |
| `jitter` | `draw` in `[0, 1)` | Every back-off draws that fraction of its jitter range from now on. 0 by default. |

## The commands of the rpc vocabulary

The commands that start a call, serve, cancel and so on are listed beside the scenarios that use them, in
`vocabulary.md`.
