# 0192. The Backend stamps a progress report with its own time, and the node gives each report an id

- Status: Accepted
- Date: 2026-12-09

## Context

The `at` of a `Progress` report was never set, so two reports of equal content could not be told apart and a
stream never sent a report again that did not change ([ADR 0145](0145-a-caller-that-lists-progress-is-sent-the-latest-report-of-its-call-at-most-one-a-second-on-every-stream-of-it.md)).
Three clocks could stamp it: the responder's (not trusted), the node's (the nodes of a cluster disagree) and the
Backend's, which every node and every reader shares. A heartbeat that a lost answer made the sender repeat reaches
the Backend twice with the same entry; stamping each arrival would give one report two times.

## Decision

- The Backend stamps the report it records with its own time, in `at`, whatever time the entry carried. A read
  returns it; the edge puts it unchanged in the `Progress` frame and in `GetCall`. A report recorded before this
  decision has no time and reads as none.
- A report in an entry is a `ReportedProgress`: the `Progress` and a `ReportId` the node draws for it, like a span
  id. An entry whose id is that of the report its branch recorded last is the same report sent again: it renews the
  lease, keeps the first time, re-arms no progress entry and announces nothing. Any other id is a new report, also
  when its content equals the last one's, and also when it is an old id another report replaced since (the Backend
  compares with the latest alone and keeps no list).
- A report of equal content with a later `at` is a new report for a stream: ADR 0145 already calls a report new
  when its percent, message or time differs, so a stream that is past its window sends it again. Nothing in
  `ostrel-core` changes for it.
- Redis keeps the report as sent in `progress`, its time in `progress_at` and the id of each branch's last report in
  `br:{branch}:progress_id`, all inside the `progress` script, so the time is the script's own. No layout version:
  nodes of the previous layout ignore the fields, and a record without `progress_at` reads no time ([ADR 0191](0191-storing-span-ids-needs-no-new-layout-version-and-a-record-without-them-reads-none.md)
  decides the same for span ids).

## Consequences

- The row *Progress report time* of `docs/DEFERRED.md` is closed.
- A caller can show when a report was made, in Backend time, and a repeated equal report reaches it.
- An id is per entry, not per heartbeat: a node that sends a report in two heartbeats gives it two ids unless it
  keeps the id, which the node does not (the SDK sends a report once).
