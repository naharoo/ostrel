# 1205. The account guard reads the console's and OpenTofu's own shapes, lists what is not yet staged, and allows no public AWS account

- Status: Accepted
- Date: 2026-12-22

## Context

[1201](1201-the-account-guard-scans-what-git-lists-and-reads-an-account-marker-by-proximity.md) built the guard. A review of it found shapes it let through that a human or OpenTofu writes ordinarily, and false positives that a later stage would answer by weakening it. Stage 3 writes trust policies and bucket policies, so a guard that misses their shapes does not catch the mistake it exists for. Decisions 17 and 44 of the milestone name the forbidden files and the patterns; neither is silent on the intent, and every item below only widens what is refused, so none weakens a guarantee.

## Decision

1. **The console's own forms are account numbers.** Three groups of four digits joined by one dash, or by one space, are an account number, unless a letter touches the run or a further group of four continues it (a card-like or a hex id is not one). The groups must share their separator. `aws.amazon.com` is a marker, which covers `<id>.signin.aws.amazon.com` and the console hosts.
2. **A bare account id is read where it is written.** Beside `principal`, `identifiers`, the key `"AWS"`, `expected_bucket_owner`, `owner_id`, `registry_id` (and their CamelCase spellings, since the guard lowers a line before it reads markers) a 12-digit number is an account number, within the same 40 bytes as every other marker.
3. **An ARN has any partition.** `arn:<partition>:<service>:<region>:<account>` with a 12-digit account is an ARN with an account id whatever the partition is: `aws`, `aws-cn`, another word, or an interpolation of OpenTofu with spaces, quotes and a ternary inside `${...}`, which may be longer than the marker's reach. A field is cut at a terminator; the account field also ends at `{` and `}`, and `]` and `[` end any field. `arn:` must begin a word: `warn:`, `WARN:`, `yarn:` and `learn:` are not markers, while `role_arn:` and `(arn:` are. This amends 1201, where only `arn:aws…` was an ARN and another partition was a number beside `arn:`.
4. **A URL is read decoded.** `%3A` and `%2F`, in either case, are read as `:` and `/` before a line is scanned, so an ARN in a query string is an ARN. Other escapes (`:`, `%253A`) are not decoded.
5. **JSON variables files and saved plans are forbidden kinds**, and `*.tfvars.json`, `*.tfplan` and `tfplan` are required `.gitignore` entries. OpenTofu reads `terraform.tfvars.json` and `*.auto.tfvars.json` as it reads `*.tfvars`; `tofu plan -out=` writes a zip that holds the whole state, which no text scan reads. A saved plan is named as its writer pleases, so a file that begins `PK\x03\x04` and names `tfplan` is one whatever it is called, and its content is not read. A recipe that saves a plan writes it to `tfplan` or `*.tfplan`.
6. **Git is asked for what is not yet staged.** The listing is `--cached --others --exclude-standard`. 1201 implied that the git listing was the stronger of the two; it was the weaker one, because `git ls-files` alone lists the index and a new `.tf` with an ARN passed the gate on the host until it was staged, and CI saw it only after a push to a public remote. Now an unstaged file is scanned wherever git works, an ignored one is not, and a file that the repository does not ignore cannot be skipped by being new.
7. **The walk leaves out every path `.gitignore` must carry**, not only the forbidden kinds: `backend.hcl` at any depth and the two generated files of `deploy/bench/aws` at their paths now join the forbidden kinds, `.terraform/`, `crash.log`, `lcov.info`, `.DS_Store` and the root `bench-results` in what it skips. A maintainer's own `backend.hcl` holding a `role_arn`, or an `.envrc` exporting `TF_VAR_…=arn:…`, does not trip the gate. A test holds one sample path for each required entry, and the samples must cover exactly the entries, so adding an entry to one list and not the other fails.
8. **No allowance for a public AWS account.** AWS-owned accounts (the ELB log-delivery principal, AMI owners) have no placeholder: the only way past one is editing the guard. That is the intended outcome. A public principal that stage 3 needs is a variable, with its documented default in the runbook, never a literal in a `.tf` file; the guard is what forces that.

## Consequences

The shapes stage 3 writes (an assume-role policy naming a principal, a bucket policy with `expected_bucket_owner`, an ARN built from `data.aws_partition`) are caught, and so are a runbook's sign-in URL and the console's grouped number. A dashed or spaced group of four digits beside `account` in prose now trips, a rare case where the fix is to word the sentence otherwise. A 12-digit number next to `principal` or `identifiers` trips, so a fixture of another kind uses a placeholder. A UUID whose last group is twelve digits and which sits beside a marker still trips, as before.

What the guard still does not read: a number written in words, split across lines, escaped as `:` or encoded twice, an account id in a binary file whose bytes are not text, and a 12-digit number far from every marker. The guard is a net for the ordinary mistake, and a review still reads a diff.

Only the git listing sees a force-added variables, state, plan or lock file; the walk skips them by name, because it must not trip on the maintainer's own. A saved plan of any name is found by its content in either listing.

## Alternatives considered

- **Reading `.gitignore` in the walk.** Still a matcher for one check; samples held against the required entries give the same agreement for the entries that matter.
- **`partition` only `aws`, `aws-cn`, `aws-us-gov` or an interpolation.** A list to maintain for no gain: the account field is the identifying part, and a 12-digit field after three colons is an account whatever precedes it.
- **A marker `owner` or `aws:`.** Too common in the repository (lease owners, `aws:` in every ARN's own text) to keep the guard on; the named attributes are the ones OpenTofu's AWS provider takes an account id by.
- **Allowing the documented public accounts by a list.** Every entry is a way to pass the guard that is not a placeholder, and a list gets longer; a variable with a documented default needs no entry.
