# 0913. The SDKs share one version line taken from the workspace version, and a script checks every manifest

- Status: Accepted
- Date: 2026-12-19

## Context

[Spec §30.9](../spec/30-sdks-codegen.md) says the binary and every SDK share one semver version line, and [§4.3](../spec/04-repository-crates-build.md) says each SDK is published from `sdks/*` with the binary's version. The release workflow's tag check compares the tag with `scripts/workspace-version.sh`, which reads the Cargo workspace version. Three more manifests (a Gradle project, an npm workspace, a `pyproject.toml`) each hold a version of their own.

## Decision

The Cargo workspace version (`[workspace.package] version`, read by `scripts/workspace-version.sh`) is the only source. `scripts/sdk-versions.sh` reads the version each manifest declares (the Gradle project's `version`, each npm `package.json`, the `pyproject.toml` project version) and **fails, naming every manifest that differs**, when any differs from the workspace version. The release workflow runs it in the tag check beside the existing one, so a tag is refused unless the tag, the workspace and every SDK manifest agree; CI runs it on every pull request, so a change to the workspace version that forgets a manifest fails before a release is tagged. The script is tested with a deliberately mismatched fixture before it is trusted.

## Consequences

A version bump touches four files and the script says which one is missing; a tag cannot publish a package of another version.
