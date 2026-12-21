# 1068. The raw forms of a frame are checked when a scenario loads and resolved when the runner sends it

- Status: Accepted. Amended by [1072](1072-the-load-refuses-what-the-send-refuses-a-reply-a-raw-invoke-and-an-unknown-field-are-checked-and-a-token-body-takes-no-form.md)
- Date: 2026-12-21

## Context

A scenario is loaded and checked as a whole before anything runs. A frame can name captures (`$id`), which only exist during the run, so a frame cannot be encoded at load.

## Decision

At load, each `send` step's frame is walked against the descriptor of the message its rpc sends, without encoding it and without resolving a capture, and every refusal of the forms is a load error `step N: the frame is no <message>: <refusal>`. At send time the runner substitutes captures, resolves each form (a raw enum to its number, an unset field removed) and encodes the result with the same refusal of unknown fields as before. The resolution is one function used by both, so the load can never accept a frame the send refuses for a form.

## Consequences

A refused form fails the whole scenario file before a driver starts, as an unknown argument of a command does.
