# CI / publishing review — saved by the lead reviewer

Provenance: the sub-reviewer (ses_d6d3f7eb7ffeqWnqQVqbZQGaq4) could not write this file (permission block on the
review folder), so its text was returned inline and is saved here verbatim below the verification block. **It ran
nothing**: every finding is a reading of the code at 251843db7, no script, test, gate or registry was run.

## Lead reviewer's verification (read, at 251843db7; nothing run)

| Finding | Verdict | Evidence I read myself |
|---|---|---|
| H1 two-jar check | **TRUE, but its timing is narrower than stated** | Same `expected = listOf("ostrel-sdk-$version.jar", "ostrel-testkit-$version.jar")` in `install-maven.sh:26` and `check-published.sh:79`. `install-maven.sh` runs in `package-maven` (`release.yml:169`), which `preflight` needs (`:252`), so on a tag it fails **before anything publishes**. Its consumer also declares only `maven { url = file://staging }` (`install-maven.sh:21`), so with any third-party dependency it fails on *resolution*, not just the list. `check-published.sh` runs in `published` (`:468-490`), which needs `release`, which needs `maven-central` — strictly **after** Maven Central, crates.io, npm and PyPI are public. The trigger is real now: `wp/m9d`'s `ostrel-sdk/build.gradle.kts:30-40` declares protobuf-java, grpc-netty/stub/protobuf, netty and opentelemetry-api. Hazard: the fix 9d's merge is forced to make to `install-maven.sh` leaves `check-published.sh` untouched, its offline test uses a Gradle stand-in that never reads the build file, and the first failure is then in a job that runs after the irreversible steps (with `patiently` retrying a deterministic failure 30×30 s). |
| H2 0904 / clause 6 | **TRUE** | See the table in review-1.md. |
| H3 conformance only Rust | **TRUE** (independently found) | `ci.yml:58`, `justfile:233`. |
| M1 PyPI half-done | **TRUE** (read; PyPI's 400 on an existing file is from documentation) | `publish-pypi.sh:24-43` decides `skip` for the pair; the action at `release.yml:356-360` uploads all of `packages-dir`; `workflows.rs:558-565` forbids `skip-existing`. Guide `operations.md:115` promises the rerun completes the version. npm and crates are per package (`publish-npm.sh:33-49`, `publish-crates.sh:28-51`) and are not affected. |
| M2 `.yaml` ignored | **TRUE** | `workflows.rs:897` `extension == "yml"`. |
| M3 non-dotted secrets in gated jobs | **TRUE** | `secrets_named` splits on `"secrets."` only (`workflows.rs:235-248`); `names_a_secret` (broad) is used only for "ungated job holds a privilege". |
| M4 triggers unchecked | TRUE as a gap; the cache-poisoning chain is the reviewer's reasoning, not verified | |
| M5 tag-pinned actions + caches in building jobs | **TRUE** | `release.yml` `binaries`, `package-crates`: `Swatinem/rust-cache@v2`, `taiki-e/install-action@v2`; `package-image`: `docker/setup-qemu-action@v4`, `docker/setup-buildx-action@v4`; first-party `actions/*` all by tag. Only the secret-holding jobs pin by SHA. |
| M6, M7, L1–L6 | not independently verified | |

---

## Sub-reviewer's report, verbatim

(See the conversation record; the full text was returned by ses_d6d3f7eb7ffeqWnqQVqbZQGaq4 in its second reply and
is reproduced in substance in review-1.md, finding by finding, with the verdicts above. Sections: H1 two-jar check;
H2 ADR 0904/M9h/clause 6; H3 conformance only Rust; M1 PyPI half-done rerun; M2 `.yaml`; M3 secrets naming; M4
triggers; M5 unpinned actions and caches in building jobs; M6 `ready-java` proves little, Java coverage report-only;
M7 `package-maven.sh` passes with zero signatures; L1 `sdk-versions.sh` misses `runtime.ts`/`_version.py` constants,
the lock file and other exact pins, and bootstrap step 3 omits them; L2 `unittest discover` on 3.11 exits 0 with
no tests; L3 preflight reuses one npm OIDC token for two exchanges; L4 `require-free-image-tag.sh` reads
denied/unauthorized as free; L5 the signing job runs an unvalidated wrapper jar and unverified Gradle plugins;
L6 small items — `coverage` job `continue-on-error`, unpinned apt protoc, stale `ci:` recipe, duplicated
`release-dry-run` sequence, `polyglot-fixtures` Python-only, `engines.node >=22` vs 22.13 floor, shellcheck misses
justfile shebang recipes, `release.yml` header wording, `publish_policy.rs` accepts `publish = ["other-registry"]`.
Checked sound: tag gating, script re-check of the tag, top-level permissions, order/environment rules, sampled
mutation tests, `publish_policy.rs` reading `cargo metadata`, no other `set -e`-suspension bug in scripts/release,
crate comparison by per-file hash, Maven re-run handling, every part of `ready-all` has a CI job, `deny.toml`
unchanged.)
