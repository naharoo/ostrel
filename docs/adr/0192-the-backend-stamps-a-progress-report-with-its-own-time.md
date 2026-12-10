# 0192. The Backend stamps a progress report with its own time, and a report carries an id that tells it from another of equal content

- Status: Accepted
- Date: 2026-12-09

## Context

The `at` of a `Progress` report was never set, so two reports of equal content could not be told apart and a
stream never sent a report again that did not change ([ADR 0145](0145-a-caller-that-lists-progress-is-sent-the-latest-report-of-its-call-at-most-one-a-second-on-every-stream-of-it.md)).
Three clocks could stamp it: the responder's (not trusted), the node's (the nodes of a cluster disagree) and the
Backend's, which every node and every reader shares.

[§19.3](../spec/19-backend-abstraction.md) says that a method a node may retry after a timeout is idempotent: the
same request yields the same result and no extra effect. `progress` is in its list. A stamp that is the time of
each delivery would make a repeat a different recording (a later `at`, so a duplicate frame to the callers of
ADR 0145 and a re-armed Progress entry), so the repeat of a report must be told from a new report of equal
content, and that cannot be done by comparing content.

## Decision

- The Backend stamps the report it records with its own time, in `at`, whatever time the entry carried. A read
  returns it; the edge puts it unchanged in the `Progress` frame and in `GetCall`.
- **A report carries an id, and a repeat of the same entry is the same report.** The id is drawn once for each
  report the node receives from a responder, where the Session frame is turned into a heartbeat entry
  (`ReportId`, drawn from the `SpanIdDraw` of the node's `ResponderSessions`). It stays with that entry for every
  send of it to the Backend. A `progress` call that failed in a way that may have applied the entry (a lost answer, a
  timeout) or that was not executed leaves the report with the Session, which sends it again with the same id at
  its next heartbeat pass, until a pass is answered, the attempt ends, a newer report of the attempt replaces it
  (the newer one is sent and the older dropped, so a node never sends report A after report B) or the Session ends.
  A pure lease heartbeat is unaffected. Two reports from a responder have two ids, whatever their content.
- The Backend compares the id of an entry that carries a report with the one it recorded last **for that branch**,
  together with the attempt number: the same id on the next attempt of a branch is a new report, and so is the same
  id on another branch of a Broadcast. An entry with the same id and attempt is that report sent again: it keeps
  the first stamp, announces nothing and re-arms nothing, and its effect on the lease is the renewal any heartbeat
  has. Any other entry that carries a report is recorded with the time of its recording, renews the lease,
  re-arms the progress entry and announces the call.
- **Only the last id of a branch is remembered**, so a report A, then B, then A again is A recorded anew. That narrows
  nothing any node does: a Session never sends A after B, since a newer report of an attempt replaces its unanswered
  older one. A node that did would send a duplicate, which
  ADR 0145 already sends a stream at most once a second.
- A report of equal content with a later `at` is a new report for a stream: ADR 0145 already calls a report new
  when its percent, message or time differs, so a stream that is past its window sends it again. Nothing in
  `ostrel-core` changes for it.
- Redis keeps the report as sent in `progress`, its stamp in `progress_at` (microseconds) and, for each branch,
  `{attempt}:{report id}` in `br:{branch}:progress_id`, all written by the one `progress` script, which compares
  the entry's pair with the stored one.

## Consequences

- `progress` is idempotent as §19.3 says: a repeat of an entry changes nothing but the lease renewal every
  heartbeat makes.
- A caller can show when a report was made, in Backend time, and a repeated equal report reaches it.
- The row *Progress report time* of `docs/DEFERRED.md` is closed.
- Every Backend and the fake of `ostrel-core` keep an id and an attempt number for each branch (one pair), and the
  conformance cases F261 to F263, F279 and F280 pin the rules for each of them.

## Alternatives considered

- **Every entry that carries a report is a new report.** The previous form of this record. Rejected: it makes a
  repeat a different recording, against §19.3.
- **Compare the content of the report.** Rejected: two reports of equal content are two reports (the stamp
  differs, which is what a stream needs).
