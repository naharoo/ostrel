# 1213. The bench-aws check runs a pinned OpenTofu it downloads and verifies, on a copy of the project, and never passes without running it

- Status: Accepted
- Date: 2026-12-22

## Context

`just ready` must check the OpenTofu project (`tofu fmt -check`, `tofu validate`, `tofu test` over mocked providers), and the dev container has no `tofu`, which is on the host only ([1103](1103-the-done-gate-runs-shellcheck-over-every-shell-script-with-the-version-ci-s-release-scripts-job-uses.md) is the precedent for a tool the image lacks). The check must also touch no account, and a gate must never pass by skipping what it checks.

## Decision

- **`just bench-aws-check` runs `scripts/bench-aws-check.sh`, and `ready` depends on it.** The script downloads OpenTofu 1.13.12 (the version the project's `required_version` pins) from the project's GitHub releases into `$CARGO_TARGET_DIR/opentofu-1.13.12`, for the platform it runs on, and compares the archive with the SHA-256 the script holds for each platform (linux amd64 and arm64, darwin amd64 and arm64; any other platform fails naming itself). It never uses a `tofu` found on the machine, so the check is the same on the host, in the dev container and in CI, and cannot be conditional on the tool being present. A download or checksum that fails ends the script, naming the URL and saying that the network is to blame and no check was run.
- **The providers** (`hashicorp/aws` 6.75.0 and `hashicorp/random` 3.9.1, exact in `required_providers`) are fetched by `tofu init` from registry.opentofu.org into a plugin cache under the target directory. A failed fetch ends the script naming the registry.
- **The project's own files are copied into the target directory first** (by name: `.tf`, `.tftpl`, `.tftest.hcl`, `.sh` and `.yaml`, and no other kind, because the dev container cannot read a worktree's git directory and so cannot ask git what is tracked), so a tfvars file, a state file, an `.envrc` or a note in the directory never reaches the check, and every command runs there, so no `.terraform` directory, plugin or lock file is written into the tree. The lock file is gitignored and per machine (decision 17), and a container's lock would otherwise hold hashes for Linux only and break a later `tofu init` on the maintainer's Mac.
- **No account.** The script unsets every `AWS_*`, `TF_VAR_*` and `TF_CLI_ARGS*` variable, points the config and credentials files at `/dev/null` and disables the metadata service, and the providers in the tests are `mock_provider`. A test that would call AWS cannot find a credential to call it with.
- **Inputs.** `tofu test` runs the suites in `tests/`; a second run of a suite that is given no input must fail, and the variables it reports as unset must be exactly the list in the script, so a variable that gains a default, or a required one that is added unannounced, fails the gate until the list is changed on purpose.
- **State encryption** needs a passphrase that only the environment may hold (`TF_ENCRYPTION`, decision 21); the check gives itself a throwaway one, since none of its commands writes state.
- **The gate counts what it ran.** `tofu test` exits 0 when it finds no test, so the script holds the number of runs (`expected_runs`) and the number of checks of each shell test (`expected_shell_checks`) and fails on any other number; whoever adds a run or a check changes the number in the same commit.
- **The shell tests** (`bench-cluster_test.sh`, `bench-env_test.sh` and `bench-aws_test.sh`, against stand-ins for `aws`, `rsync` and the harness) run in the same recipe, and shellcheck covers every script of the project through `just shellcheck`.
- **The deployed config is loaded by Ostrel.** A run of the suite requires the config tofu renders for its inputs to equal `tests/fixtures/node-config.yaml`, and the script runs `ostrel config check --no-secrets` (the workspace binary, through `cargo run`) over that fixture, then over a copy with the Backend kind broken, which must be refused. Only the values of the test inputs are loaded: the real hashes and the secrets the config names by environment variable never are.

## Consequences

`just ready` needs a read of GitHub releases and of the OpenTofu registry on a cold target directory, as it needs PyPI for shellcheck: that is the price of a gate that does not depend on what the machine has installed, and it is paid once for each target directory. CI gets the same check by running `just ready`; the `opentofu/setup-opentofu` step of decision 43 is a speed-up the later stage may add and is not what the gate depends on.

## Alternatives considered

- Adding `tofu` to the dev image: the image's Dockerfile is outside the repository, and the gate would be red for everyone until a rebuild.
- Skipping the check where `tofu` is missing: a gate that passes by not running is the failure [1103](1103-the-done-gate-runs-shellcheck-over-every-shell-script-with-the-version-ci-s-release-scripts-job-uses.md) rules out.
- Running in the tree: leaves a Linux lock file and a plugin directory on the maintainer's machine.
