# 0294. The protobuf form of a broadcast response is `ostrel.gateway.v1.Final`

- Status: Accepted
- Date: 2026-12-13

## Context

[§24.3](../spec/24-edge-http.md) gives the JSON form of a broadcast response, `{"outcome": …, "branches": […]}`, and says nothing of the protobuf form a caller asks for with `Accept: application/x-protobuf`.

## Decision

The protobuf body of a broadcast response is `ostrel.gateway.v1.Final`, which already carries exactly an outcome and `repeated BranchResult`. No message is added. A protobuf caller reads the bytes gRPC delivers in its `Final` frame, and the JSON form is the proto3 JSON of the same message.

## Consequences

The contract has one broadcast result message for both edges and both encodings. A test over the two edges compares them.
