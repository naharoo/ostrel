# 1058. The link check reads inline links outside code, with a placeholder exempt only in the ADR template, and GitHub's heading slugs

- Status: Accepted
- Date: 2026-12-21

## Context

The first review of the link check found that a rule meant to be narrow was not: a placeholder target (`…`, `NNNN-title.md`) was skipped in every file, so an ADR that left a link unfilled passed the gate, and ADR 1057's own examples had already grown the exempt set unnoticed. It also found links GitHub renders that were skipped, a fence that GitHub does not open, and heading slugs that differ from GitHub's, one of which would force a wrong repair. A checker that silently skips a broken link is worse than none.

## Decision

- **Inline code spans hold no links.** A run of backticks opens a span that the next run of the same length closes; a run that closes nothing is ordinary text. A link written inside a span is an example of one, as in a fence, so the index legend and ADR 1057's examples need no exemption.
- **The placeholder exemption is one file.** The targets `…` and `NNNN-title.md` are exempt only in `docs/adr/template.md`, the one file whose Status line is not inside a code span and stands for "a link goes here". In every other file, the index included, they are broken links. This amends the placeholder rule of ADR 1057, which exempted them everywhere.
- **A backtick run with a backtick after it is inline code, not a fence.** A line such as three backticks, a word and three backticks opens nothing, so it can no longer hide every link to the end of the file.
- **Inline links read as GitHub reads them:** whitespace around the target, a `<angle-bracketed>` target, and a title in double quotes, single quotes or parentheses. **Deliberately out of scope, each pinned by a test that says so:** reference definitions (`[x][a]` with `[a]: gone.md`), raw HTML (`<a href>`, `<img src>`), and a target broken across two lines. None occurs in the repository; a form that is written down and tested is a decision, and bringing one into scope is a change to this ADR's successor.
- **Heading slugs follow github-slugger on the rendered text.** `<tag>`s are not text; a code span keeps its content literally; an underscore that opens or closes emphasis is not text (`The _keep_ rule` is `the-keep-rule`), while one inside a word, alone or never closed is kept. A repeated heading takes the next numeric suffix no earlier anchor holds, so `Notes`, `Notes-1`, `Notes` are `notes`, `notes-1`, `notes-2`. The rule is matched, not recorded as a limitation; what stays unmatched is exotic Unicode categories and setext headings, as before.

## Consequences

The checker reads slightly fewer links (5838 against 5842 before), all of them real. An unfilled link in an ADR now fails `just ready`. A template that grows another placeholder file is a change to a constant a reviewer reads.
