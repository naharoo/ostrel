# 1103. The done-gate runs shellcheck over every shell script, with the options CI's release-scripts job uses

- Status: Accepted
- Date: 2026-12-22

## Context

`just ready` is the definition of done, and it passed on a commit whose first CI run failed: the `release-scripts` job of CI runs shellcheck over every shell script the repository tracks, and nothing in `just ready` did. Six findings in scripts the milestone added (an unquoted `export OSTREL_IMAGE=$image` twice, and four single-quoted literals of Gradle and TypeScript source) reached a runner instead of failing where the change was made.

The dev image carries no shellcheck, and the dev container cannot run `git ls-files` (the worktree's git directory is outside what the container mounts), which CI's command relies on.

## Decision

- A `shellcheck` recipe runs `scripts/shellcheck.sh` and is a prerequisite of `ready`.
- The script installs a pinned shellcheck (the PyPI package of that name, version 0.10.0.1) into a virtual environment under the target directory, so the gate needs python3 and a registry read and changes neither the dev image nor the machine. Where no prebuilt wheel exists (aarch64) the package builds from its sdist, which needs `wheel` and no build isolation.
- The scripts are listed by `find`, pruning `.git`, `.agents`, `.brief`, `target`, `build`, `node_modules` and `.venv`, with the same two exclusions as CI (`.agents/` and `.brief/`). An empty list fails: a gate that checked nothing must not pass.
- A suppression of a shellcheck finding is written at its site as `# shellcheck disable=SCnnnn # <why>`; a literal of another language that the shell must not expand is the usual reason.

- The environment is built with `--clear` and its pip is proven to run before anything is installed with it. `python3 -m venv` leaves the directory in place when its bundled pip does not land, and `Swatinem/rust-cache` restores and prunes the target directory between runs, so a reused environment can hold a pip whose package directory survived without its entry point. The environment stays under the target directory, which on a developer's machine is a container volume and therefore already separated per platform; a copy in the worktree would be built for one platform and read by another.

## Consequences

A shell defect fails `just ready` locally. **`just ready` now needs a registry read on a cold target directory**: PyPI for `shellcheck-py`, and on Linux aarch64, where PyPI holds no wheel, the GitHub releases of shellcheck as well. That is the cost of the decision. It is paid once per target directory: a virtual environment holding the pinned version is reused, and a failed install stops the gate with a message naming PyPI and what was being fetched, so an unreachable registry is never read as a defect of a script. The licence of the package is MIT; the binary it fetches is GPL-3.0, used as a tool and never linked or shipped. CI's own step stays, as the check on a runner whose shellcheck is not this pin; a finding that only one of the two versions reports shows up as a disagreement to resolve by moving the pin.

## Alternatives considered

- Adding shellcheck to the dev image: the image's Dockerfile lives outside the repository, so the gate would be red for everyone until a rebuild, and nothing in the tree would say what it needs.
- Skipping the check when no shellcheck is installed: a gate that passes by not running is the failure this decision exists to end.
- `git ls-files` as CI does: it fails in the dev container.
