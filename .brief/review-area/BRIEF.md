# Review brief shared by every M9 review sub-agent

You are one of several reviewers splitting the review of the ostrel M9 integration branch `wp/m9`,
worktree `/Users/naharoo/Projects/octobi/ostrel-wt/m9`, tip `251843db7`, against `master`
(`git diff master...HEAD -- <your paths>`). The Java SDK (`wp/m9d`, `sdks/java/ostrel-sdk` beyond the
skeleton) is NOT merged and is out of scope.

## Hard rules
- READ-ONLY. Never edit, commit, merge, push or publish anything in any worktree. Do not create files
  anywhere except your own report file in
  `/private/var/folders/x_/2_dp5k0j7rv7rw1xf7rzn7wh0000gn/T/opencode/m9-review/` (and scratch copies
  under a subdirectory of that same folder if you need to run a mutation on a COPY).
- Do NOT run cargo, just, gradle or anything heavy in the worktree directly. Cheap host-side
  commands (grep, git log/show/diff, shellcheck, python -I on a copied script, node/npx/vitest on a
  scratch COPY of a package) are fine. If you truly need cargo/just, use ONLY
  `/Users/naharoo/Projects/octobi/ostrel-wt/cargo-run.sh m9 <secs> <cmd...>` — two build slots are
  shared and another agent holds one, so it queues; prefer reading to running. Never run two at once.
  Note: `git` does not work inside that container.
- Do not trust the orchestrator's notes (`/Users/naharoo/Projects/octobi/ostrel-wt/M9-STATE.md`,
  `m9/.brief/assembly-notes.md`) — use them only to know what is CLAIMED, then check the claim in code.

## Repo rules to apply (read the files): `m9/AGENTS.md`, `m9/docs/CODESTYLE.md`, `m9/docs/TESTING.md`,
`m9/docs/GLOSSARY.md`, `m9/.opencode/skills/deterministic-tests/SKILL.md`.
Banned synonyms: provider/worker/callee/server → Responder; broker/store → Backend; scatter → Broadcast
(check identifiers, comments, docs, log text in your area — "server" in the gRPC-library sense of a
test server may be acceptable; judge and say). Comments only for what code cannot say; no ephemeral
references (spec § numbers, ADR numbers, line numbers, milestone numbers) in code comments; typed
errors; no flag arguments; normative names from the spec.

## What to hunt, in priority order
1. **A check that cannot fail** — the milestone's recurring defect (found ~20 times): a test that passes
   whatever the code does (asserting on a fake that shares the SDK's assumption, asserting a field that
   is always default, `toMatchObject`/subset matches that ignore what matters, an `expect` inside a
   callback that never runs, a loop over an empty collection, a try/except that swallows the failure,
   a test whose name claims more than its body checks), a loop counting a non-run as a pass, a
   mutation/sweep script that scores a compile failure / not-applied / hang as a kill, a gate or CI step
   that silently covers less than its name, a coverage exclusion hiding real code, a comment asserting
   an invariant the code does not hold. Prove each with file:line and, where possible, the concrete
   breaking change to the product code that the test would NOT catch.
2. For the load-bearing behaviours in your area, ask "what breaking change would go unnoticed?" and
   name it concretely.
3. **Deterministic-tests pass** (apply the skill, its "For reviewers" section): every `Duration`/
   timeout/sleep/setTimeout/asyncio.sleep in the changed tests — say whether it is a failure bound
   (fine) or an ordering assumption (finding); waits ordered on time instead of conditions; a negative
   asserted before the opposite had its chance; shared mutable state between tests (module-level
   globals, env vars, ports, temp dirs, singletons); ports chosen by bind-0-close-rebind; timers armed
   then dropped still counted; anything tuned until it passed; real wall clock used where an injected
   clock exists.
4. Repo-rule violations (glossary, layering, comments, typed errors, flag args).
5. Say what you could not check and why.

## Output
Write your report to the file named in your task, as a single prioritised list. Each finding:
`[MUST|SHOULD|NOTE] <short title>` — `file:line` (path relative to repo root, at tip 251843db7) —
what breaks / what change would go unnoticed — evidence (quote the lines or the command+output) —
what you would do. MUST = must fix before the PR opens (a real defect, a check that cannot fail on a
load-bearing behaviour, a determinism violation, a false claim in docs/ADRs about what is proven).
SHOULD = should fix. NOTE = worth stating in the PR. If a category yields nothing, say so explicitly.
End with "Could not check" and a list of what you examined (files read in full vs skimmed).
Be precise and evidence-based; no padding; verify every finding against the actual file before
reporting it — a false finding costs as much as a missed one. Your final reply should be a short
summary plus the report path.
