# 1208. The account guard reads the index, blocks of lines and every escape, and the walk follows the gitignores of the tree

- Status: Accepted
- Date: 2026-12-22

## Context

[1201](1201-the-account-guard-scans-what-git-lists-and-reads-an-account-marker-by-proximity.md) and [1205](1205-the-account-guard-reads-the-consoles-and-opentofus-own-shapes-lists-what-is-not-yet-staged-and-allows-no-public-aws-account.md) built the guard. A second review found a hole (the index is what a commit holds, and the guard read the working copy), the shapes stage 3 writes on two lines (HCL puts one attribute per line), an escape that hid an ARN behind the guard's own word-boundary rule, and false positives its widening created.

## Decision

1. **The index is read.** `git ls-files` lists the index and the guard read the file on disk, so an id staged and then edited out of the working copy (`git add -p`) passed and was committed. For every path whose working copy differs from the index (`git diff --name-only -z`), the staged bytes (`git show :0:<path>`) are scanned too, as `<path> (as staged):<line>`. A path staged and then deleted is scanned as staged. A forbidden file name is reported once. The container's walk cannot see the index.
2. **A block marker marks a value on a later line.** `account`, `principal`, `owners` and `owner-id` also mark a 12-digit number on one of the **four** lines after them, when the number is written as a value: the last byte before it, spaces apart, is a quote, a bracket or a colon. Four lines holds the standard confused-deputy condition, a `jsonencode` principal and an AMI lookup, and a marker further up is a marker of something else. The value rule keeps `// the account` above `let started = <12 digits>;` from tripping. A generic marker (`owner_id`, `identifiers`) is never read across lines. `owners` and `owner-id` are markers on one line too.
3. **Every escape is undone.** `%XX`, `\uXXXX` below 128, and `\n`, `\r`, `\t` are decoded, up to three times, before a line is read, so an escaped quote or space before `arn:` is a boundary again and `%2522arn%253A…` is an ARN. A non-ASCII `\u` escape is left alone. 1205 decoded `%3A` and `%2F` only, which let `%22arn%3A…` decode to `%22arn:…`, where the `2` hid the ARN from the guard's own word-boundary rule.
4. **A UUID group is not an account.** A run of twelve digits that follows `-xxxx-` (four hex digits between hyphens) is the last group of a hyphenated UUID. The ids of this repository are prefixed UUIDv7s whose last group is often all digits, and `principal` is a domain word here. `111122223333` and `444455556666`, AWS's own documentation examples, are placeholders.
5. **The walk follows the `.gitignore` files of the tree.** It reads each directory's `.gitignore` and applies it below that directory: a name at any depth, a rooted or nested path, a leading star (`*.swp`) and a trailing slash (directories only). Whatever it cannot read (a star elsewhere, `?`, `[`, a backslash, and every line of a file that has a negation) leaves out nothing, so the walk reads more than git lists and never less. The list of names of 1201 disagreed with the repository's own files in both directions. `.git` and the forbidden kinds' names are the only omissions that are not a `.gitignore` line; the kinds `*.tfstate.*` and `tfplan`-named files are matched by name.
6. **What is read is bounded.** A file is read to 4 MiB at most; a file whose first 8 KiB holds a NUL byte is binary and is not read, unless it begins `PK\x03\x04`, because a saved plan is told by what it names. `mutants.out/` (the output of `cargo mutants`, which keeps test output) is ignored and a required `.gitignore` entry. Anything past 4 MiB, and an id inside a binary, is not seen.
7. **Git is run the same on every machine.** `GIT_CONFIG_GLOBAL` and `GIT_CONFIG_SYSTEM` are `/dev/null`, `core.excludesFile` is `/dev/null` (otherwise git reads `~/.config/git/ignore`, and a user's own ignore file hides a file from the listing) and `safe.directory` is the repository, because without the user's configuration its owner is otherwise not trusted.

## Consequences

The hole of an id in the commit and not on disk is closed wherever git works. Stage 3's shapes are caught on two lines. What the guard reads from the commit is decided by git's own listing and by no one's configuration. The cost is more reading: one `git diff`, and one `git show` for each file the working copy differs in.

Still not read: an id more than four lines from its marker, a value written other than after a quote, bracket or colon (`= <12 digits>` on a later line), a block marker in another language's word (`konto`), and the content of a binary. A suite that holds a long fixture of a real shape trips and says so; the fix is a placeholder.

## Alternatives considered

- **A byte window across lines.** A bigger window reaches prose and code that happen to hold a number; lines and a value rule keep the reading to what a block is.
- **Scanning the whole repository history.** The check is one of the working tree and the index; history is the maintainer's `git log`.
- **Reading each staged blob through `git cat-file --batch`.** Only the files that differ are read, which is few; a batch process adds a protocol for no saving.
