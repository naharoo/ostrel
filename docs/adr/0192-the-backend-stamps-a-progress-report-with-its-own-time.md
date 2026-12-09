# 0192. The Backend stamps a progress report with its own time

- Status: Accepted
- Date: 2026-12-09

## Context

The `at` of a `Progress` report was never set, so two reports of equal content could not be told apart and a
stream never sent a report again that did not change ([ADR 0145](0145-a-caller-that-lists-progress-is-sent-the-latest-report-of-its-call-at-most-one-a-second-on-every-stream-of-it.md)).
Three clocks could stamp it: the responder's (not trusted), the node's (the nodes of a cluster disagree) and the
Backend's, which every node and every reader shares.

## Decision

- The Backend stamps the report it records with its own time, in `at`, whatever time the entry carried. A read
  returns it; the edge puts it unchanged in the `Progress` frame and in `GetCall`. A report recorded before this
  decision has no time and reads as none.
- Every `progress` entry that carries a report is a report: it is recorded with the time of its recording, renews
  the lease, re-arms the progress entry and announces the call. An entry delivered twice is recorded twice, the
  second with the later time; only its effect on the lease is idempotent. Nothing tells a report sent again from a
  new report of equal content, because no input presents one: the edge does not retry a heartbeat, the SDK sends a
  report once, and the Backend adapters do not repeat a call.
- A report of equal content with a later `at` is a new report for a stream: ADR 0145 already calls a report new
  when its percent, message or time differs, so a stream that is past its window sends it again. Nothing in
  `ostrel-core` changes for it.
- Redis keeps the report as sent in `progress` and its time in `progress_at`, both written inside the `progress`
  script, so the time is the script's own. No layout version: a record without `progress_at` reads no time
  ([ADR 0191](0191-storing-span-ids-needs-no-new-layout-version-and-a-record-without-them-reads-none.md) decides the
  same for span ids).

## Consequences

- The row *Progress report time* of `docs/DEFERRED.md` is closed.
- A caller can show when a report was made, in Backend time, and a repeated equal report reaches it.
