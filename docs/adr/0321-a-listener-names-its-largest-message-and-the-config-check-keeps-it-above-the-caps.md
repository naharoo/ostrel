# 0321. A listener names its largest message, and the config check keeps it above the caps

- Status: Accepted; amended by [0326](0326-the-largest-message-of-a-grpc-listener-holds-the-larger-cap-and-its-framing.md)
- Date: 2026-12-14

## Context

The gateway server decoded and encoded messages up to a constant of 32 MiB, because `listeners[]` had no field for
it, while [§23.3](../spec/23-edge-grpc.md) says the maximum message size is a listener default of 32 MiB that is
at least the caps plus framing.

## Decision

`listeners[].max_message_bytes` is a size, 32 MiB by default, and the gRPC server of a listener decodes and
encodes no message past it. The config check refuses a zero, and refuses a value below the larger of
`caps.max_request_bytes` and `caps.max_response_bytes`. The spec leaves the framing unsaid, and the check adds none:
a limit equal to the larger cap passes, and a payload at the cap with its header may then be refused by the
server, which tells the caller `OUT_OF_RANGE`. An operator who raises a cap raises this key with it.

## Consequences

The key applies to the `grpc` kind; an `http` listener limits a body by `http.max_body_bytes`. The default of
32 MiB is above the default caps (16 MiB), so a default config is unchanged.
