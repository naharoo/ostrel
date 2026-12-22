# 1201. The account guard scans what git lists and reads an account marker by proximity

- Status: Accepted; amended in place by the stage 1 fix round, and extended by [1205](1205-the-account-guard-reads-the-consoles-and-opentofus-own-shapes-lists-what-is-not-yet-staged-and-allows-no-public-aws-account.md)
- Date: 2026-12-22

## Context

M11 puts a benchmark environment for one AWS account in a public repository. The milestone requires that no tracked file identifies an account, and a check, `cargo xtask account-guard`, that fails on a 12-digit number beside `arn:`, `account` or `amazonaws.com`, on an `arn:aws…:` with an account field, on an access key id, and on a tracked `.tfvars` (other than `.tfvars.example`), `.tfstate` or `.terraform.lock.hcl`. The milestone leaves open how the files are listed, what "beside" means, what is a placeholder, and where the generated SSH config lives. The repository is full of 12-digit numbers that name no account (timestamps, nanosecond counts, fixture ids), so a guard that over-matches would be turned off.

The dev container cannot run `git ls-files` (the worktree's git directory is outside what it mounts), as [1103](1103-the-done-gate-runs-shellcheck-over-every-shell-script-with-the-version-ci-s-release-scripts-job-uses.md) found; CI runs outside a container, where git works.

## Decision

- **Listing.** The guard asks `git ls-files -z --cached --others --exclude-standard`: what is staged, and what is not yet but is not ignored. Where git cannot be asked it walks the tree, pruning by name what builds and tools leave (the entries the link check prunes, plus `.terraform` at any depth and `bench-results` at the root) and leaving out every path `.gitignore` is required to ignore: the forbidden kinds, `backend.hcl`, the two generated files of `deploy/bench/aws` at their paths, `lcov.info`, `.DS_Store` and `crash.log`. When the environment variable `CI` is set the fallback is an error, so a CI run is never quietly weaker than the listing it was meant to scan. The report says which listing it used. Only the git listing can see a force-added `.tfvars`, `.tfstate` or lock file; the walk cannot, because it must not trip on the maintainer's own untracked ones.
- **The gitignore is part of the check.** The guard fails when `.gitignore` lacks, as a whole line, any of: `*.tfvars`, `*.auto.tfvars`, `backend.hcl`, `.terraform/`, `*.tfstate`, `*.tfstate.*`, `.terraform.lock.hcl`, `crash.log`, `deploy/bench/aws/ssh_config`, `deploy/bench/aws/.envrc`, `/bench-results/`. The walk's omissions are the paths those entries name, and a test holds the two lists together, so a path the walk skips is a path `.gitignore` keeps out and the maintainer's own `backend.hcl` or `.envrc` never trips the gate; a file the repository does not ignore is read, however new. The generated SSH config has no name in the milestone; it is `deploy/bench/aws/ssh_config`, and the recipe that writes it writes there.
- **Beside.** A 12-digit number is beside a marker when both are on one line and no more than 40 bytes lie between them, before or after; markers are matched without regard to case. A number is a run of exactly twelve digits that no letter touches, so a longer number and an id inside a word or a hash do not count.
- **ARNs.** The terminators of a field are white space and `"` `'` `` ` `` `,` `)` `<` `>` `;` `\` `[` `]`, and an account field also ends at `{` and `}`. A token that begins `arn:` as a word, with any partition, whose fifth colon-separated field is exactly 12 digits is an ARN with an account field; an empty field, a name such as `aws`, a template and a field of other length are not. An ARN is reported once, never again as a number beside `arn:`. [1205](1205-the-account-guard-reads-the-consoles-and-opentofus-own-shapes-lists-what-is-not-yet-staged-and-allows-no-public-aws-account.md) widens the partition and the markers.
- **Placeholders.** The account numbers `000000000000` (the fake KMS) and `123456789012` (the one AWS's documentation uses) and an access key id ending in `EXAMPLE` (AWS's documented one) are placeholders and never trip the guard. A fixture of a new kind uses one of them.
- **Access key ids.** `AKIA` or `ASIA` followed by sixteen uppercase letters or digits, with no letter or digit before or after.
- **Forbidden files** are recognised by name at any depth: ends in `.tfvars`, ends in `.tfstate` or holds `.tfstate.`, or is `.terraform.lock.hcl`. They are reported by path and their content is not read.
- A report names the file, the line and the kind of every finding and never prints what it found.
- The guard's own tests, and any file that must show a pattern, build it at run time from parts, so no file holds a match to be excused.

## Consequences

A force-added variables or state file is caught in CI and on any machine where git works, and not in the dev container, where the check still catches every pattern in file content and the missing gitignore entries. A file that is not yet staged is scanned wherever git works, so the host is never weaker than CI; only the container's walk differs, and it reads more, never less, apart from what the repository ignores. `backend.hcl` is gitignored and its entry is required, but a tracked copy is not reported as a file, since the milestone's list of forbidden files does not name it; a bucket name in it would be seen only if it sat beside a marker. A 12-digit number far from any marker is not caught, which is the price of a guard that can stay on. A marker split across lines is not read.

## Alternatives considered

- **`git ls-files` only.** Fails in the dev container, which is where the gate runs for agents.
- **Reading `.gitignore` to skip ignored files in the walk.** A gitignore matcher is a dependency or a hundred lines for one check, and requiring the entries and skipping by name gives the same result for the entries that matter.
- **Any 12-digit number.** Rejected: the repository holds thousands of timestamps and ids that name nothing.
