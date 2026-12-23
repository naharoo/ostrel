#!/usr/bin/env sh
# Tests scripts/sdk-versions.sh against fixture trees it builds itself: the script is run on a copy of the
# layout of the repository whose versions the test chooses, and its exit status and output are compared with
# exactly what it must say. Usage: scripts/sdk-versions-test.sh
set -eu

here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT INT TERM

failures=0
cases=0

# shellcheck source=version-lines-fixture.sh
. "$here/version-lines-fixture.sh"

fail() {
    echo "FAIL: $1" >&2
    failures=$((failures + 1))
}

# A tree whose workspace and SDK manifests all declare the versions given: workspace, java, ts root, ts sdk,
# ts testkit, python, and optionally the version of the SDK the ts test kit depends on (the workspace's when
# omitted). The dependencies of the published crates on ostrel-gateway-proto are at the version of the workspace;
# a case that moves one rewrites its line.
fixture() {
    root="$work/$1"
    mkdir -p "$root/scripts" "$root/sdks/java" "$root/sdks/ts/packages/sdk" "$root/sdks/ts/packages/testkit" "$root/sdks/python" \
        "$root/crates/ostrel-sdk" "$root/crates/ostrel-codegen" "$root/crates/ostrel-gateway-proto"
    cp "$here/workspace-version.sh" "$root/scripts/workspace-version.sh"
    printf '[workspace.package]\nversion = "%s"\nedition = "2024"\n' "$2" > "$root/Cargo.toml"
    printf 'group=io.github.naharoo\nversion=%s\n' "$3" > "$root/sdks/java/gradle.properties"
    printf '{\n  "name": "ostrel-sdks",\n  "version": "%s",\n  "private": true\n}\n' "$4" > "$root/sdks/ts/package.json"
    printf '{\n  "name": "@naharoo/ostrel-sdk",\n  "version": "%s"\n}\n' "$5" > "$root/sdks/ts/packages/sdk/package.json"
    printf '{\n  "name": "@naharoo/ostrel-testkit",\n  "version": "%s",\n  "dependencies": {\n    "@naharoo/ostrel-sdk": "%s"\n  }\n}\n' "$6" "${8:-$2}" > "$root/sdks/ts/packages/testkit/package.json"
    for crate in ostrel-sdk ostrel-codegen; do
        printf '[package]\nname = "%s"\nversion.workspace = true\n\n[dependencies]\nostrel-gateway-proto = { version = "=%s", path = "../ostrel-gateway-proto" }\n' "$crate" "$2" > "$root/crates/$crate/Cargo.toml"
    done
    printf '[package]\nname = "ostrel-gateway-proto"\nversion.workspace = true\n' > "$root/crates/ostrel-gateway-proto/Cargo.toml"
    printf '[project]\nname = "ostrel"\nversion = "%s"\n' "$7" > "$root/sdks/python/pyproject.toml"
    write_version_lines "$root" "$2"
}

# Runs the script on the fixture $1 and checks its exit status ($2) and its whole output ($3, one line per
# line, compared exactly).
check() {
    cases=$((cases + 1))
    name=$1
    expected_status=$2
    expected_output=$3
    status=0
    output=$(sh "$here/sdk-versions.sh" "$work/$name" 2>&1) || status=$?
    if [ "$status" != "$expected_status" ]; then
        fail "$name: exit status $status, expected $expected_status; output: $output"
    elif [ "$output" != "$expected_output" ]; then
        fail "$name: output was
$output
expected
$expected_output"
    fi
}

fixture agreeing 0.1.0 0.1.0 0.1.0 0.1.0 0.1.0 0.1.0
check agreeing 0 "sdk-versions: every SDK manifest is at 0.1.0"

fixture java_differs 0.1.0 0.2.0 0.1.0 0.1.0 0.1.0 0.1.0
check java_differs 1 "sdk-versions: sdks/java/gradle.properties is 0.2.0, the workspace is 0.1.0"

fixture ts_root_differs 0.1.0 0.1.0 0.2.0 0.1.0 0.1.0 0.1.0
check ts_root_differs 1 "sdk-versions: sdks/ts/package.json is 0.2.0, the workspace is 0.1.0"

fixture ts_sdk_differs 0.1.0 0.1.0 0.1.0 0.2.0 0.1.0 0.1.0
check ts_sdk_differs 1 "sdk-versions: sdks/ts/packages/sdk/package.json is 0.2.0, the workspace is 0.1.0"

fixture ts_testkit_differs 0.1.0 0.1.0 0.1.0 0.1.0 0.2.0 0.1.0
check ts_testkit_differs 1 "sdk-versions: sdks/ts/packages/testkit/package.json is 0.2.0, the workspace is 0.1.0"

fixture python_differs 0.1.0 0.1.0 0.1.0 0.1.0 0.1.0 0.2.0
check python_differs 1 "sdk-versions: sdks/python/pyproject.toml is 0.2.0, the workspace is 0.1.0"

fixture workspace_moved 0.3.0 0.1.0 0.1.0 0.1.0 0.1.0 0.1.0
check workspace_moved 1 "sdk-versions: sdks/java/gradle.properties is 0.1.0, the workspace is 0.3.0
sdk-versions: sdks/ts/package.json is 0.1.0, the workspace is 0.3.0
sdk-versions: sdks/ts/packages/sdk/package.json is 0.1.0, the workspace is 0.3.0
sdk-versions: sdks/ts/packages/testkit/package.json is 0.1.0, the workspace is 0.3.0
sdk-versions: sdks/python/pyproject.toml is 0.1.0, the workspace is 0.3.0"

fixture prerelease_agrees 0.2.0-rc.1 0.2.0-rc.1 0.2.0-rc.1 0.2.0-rc.1 0.2.0-rc.1 0.2.0-rc.1
check prerelease_agrees 0 "sdk-versions: every SDK manifest is at 0.2.0-rc.1"

fixture prerelease_differs 0.2.0-rc.1 0.2.0-rc.1 0.2.0 0.2.0-rc.1 0.2.0-rc.1 0.2.0-rc.1
check prerelease_differs 1 "sdk-versions: sdks/ts/package.json is 0.2.0, the workspace is 0.2.0-rc.1"

fixture missing_manifest 0.1.0 0.1.0 0.1.0 0.1.0 0.1.0 0.1.0
rm "$work/missing_manifest/sdks/python/pyproject.toml"
check missing_manifest 1 "sdk-versions: sdks/python/pyproject.toml does not exist"

fixture no_version 0.1.0 0.1.0 0.1.0 0.1.0 0.1.0 0.1.0
printf '[project]\nname = "ostrel"\n' > "$work/no_version/sdks/python/pyproject.toml"
check no_version 1 "sdk-versions: sdks/python/pyproject.toml declares no version"

fixture no_workspace_version 0.1.0 0.1.0 0.1.0 0.1.0 0.1.0 0.1.0
printf '[workspace.package]\nedition = "2024"\n' > "$work/no_workspace_version/Cargo.toml"
check no_workspace_version 1 "sdk-versions: Cargo.toml declares no workspace version"

fixture sdk_crate_depends_on_another_gateway_proto 0.1.0 0.1.0 0.1.0 0.1.0 0.1.0 0.1.0
printf 'version.workspace = true\n\n[dependencies]\nostrel-gateway-proto = { version = "=0.2.0", path = "../ostrel-gateway-proto" }\n' > "$work/sdk_crate_depends_on_another_gateway_proto/crates/ostrel-sdk/Cargo.toml"
check sdk_crate_depends_on_another_gateway_proto 1 "sdk-versions: crates/ostrel-sdk/Cargo.toml depends on ostrel-gateway-proto 0.2.0, the workspace is 0.1.0"

fixture codegen_crate_depends_on_another_gateway_proto 0.1.0 0.1.0 0.1.0 0.1.0 0.1.0 0.1.0
printf 'version.workspace = true\n\n[dependencies]\nostrel-gateway-proto = { version = "=0.0.9", path = "../ostrel-gateway-proto" }\n' > "$work/codegen_crate_depends_on_another_gateway_proto/crates/ostrel-codegen/Cargo.toml"
check codegen_crate_depends_on_another_gateway_proto 1 "sdk-versions: crates/ostrel-codegen/Cargo.toml depends on ostrel-gateway-proto 0.0.9, the workspace is 0.1.0"

fixture crate_without_a_version_of_gateway_proto 0.1.0 0.1.0 0.1.0 0.1.0 0.1.0 0.1.0
printf 'version.workspace = true\n\n[dependencies]\nostrel-gateway-proto = { path = "../ostrel-gateway-proto" }\n' > "$work/crate_without_a_version_of_gateway_proto/crates/ostrel-sdk/Cargo.toml"
check crate_without_a_version_of_gateway_proto 1 "sdk-versions: crates/ostrel-sdk/Cargo.toml declares no version of ostrel-gateway-proto"

fixture testkit_depends_on_any_sdk 0.1.0 0.1.0 0.1.0 0.1.0 0.1.0 0.1.0 '*'
check testkit_depends_on_any_sdk 1 "sdk-versions: sdks/ts/packages/testkit/package.json depends on @naharoo/ostrel-sdk *, the workspace is 0.1.0"

fixture testkit_depends_on_another_sdk 0.1.0 0.1.0 0.1.0 0.1.0 0.1.0 0.1.0 0.0.9
check testkit_depends_on_another_sdk 1 "sdk-versions: sdks/ts/packages/testkit/package.json depends on @naharoo/ostrel-sdk 0.0.9, the workspace is 0.1.0"

fixture testkit_depends_on_a_range 0.1.0 0.1.0 0.1.0 0.1.0 0.1.0 0.1.0 '^0.1.0'
check testkit_depends_on_a_range 1 "sdk-versions: sdks/ts/packages/testkit/package.json depends on @naharoo/ostrel-sdk ^0.1.0, the workspace is 0.1.0"

fixture testkit_without_its_sdk 0.1.0 0.1.0 0.1.0 0.1.0 0.1.0 0.1.0
printf '{\n  "name": "@naharoo/ostrel-testkit",\n  "version": "0.1.0"\n}\n' > "$work/testkit_without_its_sdk/sdks/ts/packages/testkit/package.json"
check testkit_without_its_sdk 1 "sdk-versions: sdks/ts/packages/testkit/package.json declares no dependency on @naharoo/ostrel-sdk"

fixture crate_with_a_version_of_its_own 0.1.0 0.1.0 0.1.0 0.1.0 0.1.0 0.1.0
printf '[package]\nname = "ostrel-sdk"\nversion = "0.2.0"\n\n[dependencies]\nostrel-gateway-proto = { version = "=0.1.0", path = "../ostrel-gateway-proto" }\n' > "$work/crate_with_a_version_of_its_own/crates/ostrel-sdk/Cargo.toml"
check crate_with_a_version_of_its_own 1 "sdk-versions: crates/ostrel-sdk/Cargo.toml does not take the version of the workspace (version.workspace = true)"

fixture gateway_proto_with_a_version_of_its_own 0.1.0 0.1.0 0.1.0 0.1.0 0.1.0 0.1.0
printf '[package]\nname = "ostrel-gateway-proto"\nversion = "0.1.0"\n' > "$work/gateway_proto_with_a_version_of_its_own/crates/ostrel-gateway-proto/Cargo.toml"
check gateway_proto_with_a_version_of_its_own 1 "sdk-versions: crates/ostrel-gateway-proto/Cargo.toml does not take the version of the workspace (version.workspace = true)"

fixture missing_gateway_proto 0.1.0 0.1.0 0.1.0 0.1.0 0.1.0 0.1.0
rm "$work/missing_gateway_proto/crates/ostrel-gateway-proto/Cargo.toml"
check missing_gateway_proto 1 "sdk-versions: crates/ostrel-gateway-proto/Cargo.toml does not exist"

fixture crate_with_a_caret_on_gateway_proto 0.1.0 0.1.0 0.1.0 0.1.0 0.1.0 0.1.0
printf 'version.workspace = true\n\n[dependencies]\nostrel-gateway-proto = { version = "0.1.0", path = "../ostrel-gateway-proto" }\n' > "$work/crate_with_a_caret_on_gateway_proto/crates/ostrel-sdk/Cargo.toml"
check crate_with_a_caret_on_gateway_proto 1 "sdk-versions: crates/ostrel-sdk/Cargo.toml depends on ostrel-gateway-proto 0.1.0, which is not the exact requirement =0.1.0"

# The constants no manifest holds: what a runtime announces and the range it admits, and the range of every golden stub.
fixture ts_runtime_announces_another_version 0.2.0 0.2.0 0.2.0 0.2.0 0.2.0 0.2.0
printf "export const SDK_VERSION = '0.1.0';\n" > "$work/ts_runtime_announces_another_version/sdks/ts/packages/sdk/src/runtime.ts"
check ts_runtime_announces_another_version 1 "sdk-versions: sdks/ts/packages/sdk/src/runtime.ts does not hold export const SDK_VERSION = '0.2.0';"

fixture python_announces_another_version 0.2.0 0.2.0 0.2.0 0.2.0 0.2.0 0.2.0
printf 'SDK_VERSION = "0.1.0"\n' > "$work/python_announces_another_version/sdks/python/src/ostrel/_version.py"
check python_announces_another_version 1 'sdk-versions: sdks/python/src/ostrel/_version.py does not hold SDK_VERSION = "0.2.0"'

fixture golden_declares_another_range 0.2.0 0.2.0 0.2.0 0.2.0 0.2.0 0.2.0
printf 'export const REQUIRED_RUNTIME = "^0.1.0";\n' > "$work/golden_declares_another_range/crates/ostrel-codegen/tests/golden/ts/acme/orders/v1/orders_ostrel.ts"
check golden_declares_another_range 1 'sdk-versions: crates/ostrel-codegen/tests/golden/ts/acme/orders/v1/orders_ostrel.ts does not hold export const REQUIRED_RUNTIME = "^0.2.0";'

fixture ts_check_names_another_range 0.2.0 0.2.0 0.2.0 0.2.0 0.2.0 0.2.0
printf 'export type AdmittedRanges = "^0.1.0";\n' > "$work/ts_check_names_another_range/crates/ostrel-codegen/tests/ts-check/surface/index.d.ts"
check ts_check_names_another_range 1 'sdk-versions: crates/ostrel-codegen/tests/ts-check/surface/index.d.ts does not hold export type AdmittedRanges = "^0.2.0";'

fixture example_runs_another_image 0.2.0 0.2.0 0.2.0 0.2.0 0.2.0 0.2.0
printf '          image: ghcr.io/naharoo/ostrel:0.1.0\n' > "$work/example_runs_another_image/deploy/examples/40-node.yaml"
check example_runs_another_image 1 'sdk-versions: deploy/examples/40-node.yaml does not hold image: ghcr.io/naharoo/ostrel:0.2.0'

fixture version_file_missing 0.1.0 0.1.0 0.1.0 0.1.0 0.1.0 0.1.0
rm "$work/version_file_missing/sdks/python/src/ostrel/_version.py"
check version_file_missing 1 "sdk-versions: sdks/python/src/ostrel/_version.py does not exist"

fixture prerelease_constants 0.2.0-rc.1 0.2.0-rc.1 0.2.0-rc.1 0.2.0-rc.1 0.2.0-rc.1 0.2.0-rc.1
check prerelease_constants 0 "sdk-versions: every SDK manifest is at 0.2.0-rc.1"

# The skills: each line a release moves must be at the version of the workspace.
fixture skill_declares_another_version 0.2.0 0.2.0 0.2.0 0.2.0 0.2.0 0.2.0
printf '  version: "0.1.0"\n**Written for Ostrel v0.2.0.**\nhttps://raw.githubusercontent.com/naharoo/ostrel/v0.2.0/docs/guide/deployment.md\n' > "$work/skill_declares_another_version/skills/ostrel-ops/SKILL.md"
check skill_declares_another_version 1 'sdk-versions: skills/ostrel-ops/SKILL.md does not hold   version: "0.2.0"'

fixture skill_written_for_another_release 0.2.0 0.2.0 0.2.0 0.2.0 0.2.0 0.2.0
printf '  version: "0.2.0"\n**Written for Ostrel v0.1.0.**\nhttps://raw.githubusercontent.com/naharoo/ostrel/v0.2.0/docs/guide/deployment.md\n' > "$work/skill_written_for_another_release/skills/ostrel-clients/SKILL.md"
check skill_written_for_another_release 1 'sdk-versions: skills/ostrel-clients/SKILL.md does not hold **Written for Ostrel v0.2.0.**'

fixture skill_pins_another_release 0.2.0 0.2.0 0.2.0 0.2.0 0.2.0 0.2.0
printf '  version: "0.2.0"\n**Written for Ostrel v0.2.0.**\nhttps://raw.githubusercontent.com/naharoo/ostrel/v0.1.0/docs/guide/deployment.md\n' > "$work/skill_pins_another_release/skills/ostrel-ops/SKILL.md"
check skill_pins_another_release 1 'sdk-versions: skills/ostrel-ops/SKILL.md does not hold naharoo/ostrel/v0.2.0/'

fixture skill_missing 0.2.0 0.2.0 0.2.0 0.2.0 0.2.0 0.2.0
rm "$work/skill_missing/skills/ostrel-clients/SKILL.md"
check skill_missing 1 'sdk-versions: skills/ostrel-clients/SKILL.md does not exist
sdk-versions: skills/ostrel-clients/SKILL.md does not exist
sdk-versions: skills/ostrel-clients/SKILL.md does not exist'

if [ "$failures" != 0 ]; then
    echo "sdk-versions-test: $failures of $cases cases failed" >&2
    exit 1
fi
echo "sdk-versions-test: $cases cases passed"
