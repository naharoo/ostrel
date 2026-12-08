# 0153. A call of a generated client hands the reports of its responder to the function its caller gives

- Status: Accepted
- Date: 2026-12-08

## Context

A caller that lists `progress` is sent the latest report of its call on every stream of it, at most one a second ([ADR 0145](0145-a-caller-that-lists-progress-is-sent-the-latest-report-of-its-call-at-most-one-a-second-on-every-stream-of-it.md)), and a re-attached stream repeats the report the node last sent. The caller SDK delivers each report once, in order and never after the result (`CallHandle::result_reporting`). The spec ([§30.5](../spec/30-sdks-codegen.md)) names no surface for a generated call to show them.

## Decision

Every generated call has `on_progress(observe)`, taking a function `FnMut(ProgressReport) + Send + 'static`, beside `on_behalf_of` and `timeout`. The call keeps it in a `ProgressObserver` and hands it to the wait: a request-response call through `Client::call_reporting`, a Broadcast through `next_branch_reporting` and `collect_reporting`. A call with no function drops the reports. A function, not a stream, because the result of the call is awaited as one future and a report must never delay it.

## Consequences

Progress is observable for every op without a second return type. A function that blocks delays the wait that calls it; it runs on the caller's task.

## Alternatives considered

A stream of reports beside the result: two futures to drive, and a result that must wait for the stream to be read. A callback parameter on the generated method: a second signature per op.
