#!/usr/bin/env sh
# Checks the OpenTofu project of the bench environment (deploy/bench/aws) without an account: `tofu fmt -check`,
# `tofu validate`, `tofu test` over mocked providers, the plan with no input given, and the shell test of the reset.
#
# OpenTofu is the pinned release, downloaded from its GitHub releases into the target directory and checked against the
# SHA-256 of its archive. The check never uses a tofu found on the machine and never passes without running one: when the
# pinned release or the providers cannot be fetched, the script says what it was fetching and fails.
#
# Nothing here reaches AWS: the providers are mocked, no credential is read, and the project's own files (.tf, .tftpl,
# .tftest.hcl, .sh and .yaml, and no other) are copied into the target directory first, so that its lock file and
# plugin directory never land in the tree and a tfvars file, a secret or a note never lands in the check.
#
# A check that runs nothing passes by itself, so the number of tests each part must run is held below, and a part that
# runs another number fails.
# Usage: scripts/bench-aws-check.sh
set -eu

version=1.13.12
root=$(cd "$(dirname "$0")/.." && pwd)
target=${CARGO_TARGET_DIR:-$root/target}
install=$target/opentofu-$version
project=$root/deploy/bench/aws
work=$target/bench-aws-check

# The variables the project requires and has no default for. A variable that gains a default, or a new one that has
# none, fails the check until this list says so.
required="admin_client_secret admin_client_secret_hash agent_trusted_role_arn client_secret client_secret_hash signing_keys"

# The runs of `tofu test` in tests/, and the checks each shell test prints. Whoever adds a run or a check changes the
# number here in the same commit.
expected_runs=69
expected_shell_checks="bench-cluster_test:266 bench-env_test:21 bench-aws_test:41"

fail() {
    echo "bench-aws-check: $*" >&2
    exit 1
}

case "$(uname -s)-$(uname -m)" in
    Linux-x86_64)
        platform=linux_amd64
        sha256=8b3aaaedb04ee0744419d9af85b19f86f7c2e9573c1624bb6cadd3d7ed4634db
        ;;
    Linux-aarch64 | Linux-arm64)
        platform=linux_arm64
        sha256=b7e63253f186194c3b6f3a394dc6b80ee3eda728d65014997cc38cec9d40f6cc
        ;;
    Darwin-arm64)
        platform=darwin_arm64
        sha256=bf62a19ec5c3b3fbaf7209240abdb6a93e0d446b105977a82c37734799c52151
        ;;
    Darwin-x86_64)
        platform=darwin_amd64
        sha256=2c49affe9dee02d066c03ea3c5f50222e89d3116bde0153029f6ce4d9295d033
        ;;
    *) fail "there is no OpenTofu $version release pinned for $(uname -s) on $(uname -m)" ;;
esac

sha256_of() {
    if command -v sha256sum > /dev/null 2>&1; then
        sha256sum "$1" | cut -d ' ' -f 1
    else
        shasum -a 256 "$1" | cut -d ' ' -f 1
    fi
}

tofu="$install/tofu"
if [ "$("$tofu" version 2> /dev/null | sed -n '1s/^OpenTofu v//p')" != "$version" ]; then
    url="https://github.com/opentofu/opentofu/releases/download/v$version/tofu_${version}_$platform.zip"
    rm -rf "$install"
    mkdir -p "$install"
    curl -fsSL --retry 3 -o "$install/tofu.zip" "$url" \
        || fail "could not download OpenTofu $version from $url; no check was run. This is the network, not a defect of the project."
    [ "$(sha256_of "$install/tofu.zip")" = "$sha256" ] \
        || fail "the archive downloaded from $url is not the OpenTofu $version release whose SHA-256 this script pins; no check was run"
    unzip -q -o "$install/tofu.zip" tofu -d "$install" || fail "could not unpack $install/tofu.zip"
    rm -f "$install/tofu.zip"
fi
[ "$("$tofu" version | sed -n '1s/^OpenTofu v//p')" = "$version" ] || fail "$tofu is not OpenTofu $version"

# No account: nothing may find a credential, a profile or an instance metadata service to call.
for variable in $(env | sed -n -E 's/^(AWS_[A-Z_]*|TF_VAR_[A-Za-z0-9_]*|TF_CLI_ARGS[A-Za-z_]*)=.*/\1/p'); do
    unset "$variable"
done
export AWS_CONFIG_FILE=/dev/null AWS_SHARED_CREDENTIALS_FILE=/dev/null AWS_EC2_METADATA_DISABLED=true
export TF_IN_AUTOMATION=1 TF_INPUT=0 CHECKPOINT_DISABLE=1
export TF_DATA_DIR="$target/bench-aws-check-data"
export TF_PLUGIN_CACHE_DIR="$target/opentofu-plugins"
# The project encrypts its state, and the passphrase of that comes from the environment, so the check gives it a
# throwaway one: no state is written by any of the commands below.
export TF_ENCRYPTION='key_provider "pbkdf2" "state" { passphrase = "bench-aws-check-not-a-secret-passphrase" }'

rm -rf "$work" "$TF_DATA_DIR"
mkdir -p "$work" "$TF_PLUGIN_CACHE_DIR"
# Only the kinds of file the project is made of are copied, by name and not by what git tracks (the dev container sees
# a worktree whose git directory is outside its mount): a tfvars file, a state file, an .envrc, a note or an ssh config
# in the directory never reaches the check, whatever it holds.
(cd "$project" && find . -name .terraform -prune -o -type f \( -name '*.tf' -o -name '*.tftpl' -o -name '*.tftest.hcl' -o -name '*.sh' -o -name '*.yaml' \) -print0 | tar --null -T - -cf -) | (cd "$work" && tar -xf -)

"$tofu" -chdir="$work" fmt -check -recursive -diff -no-color || fail "tofu fmt -check: the project is not formatted; run tofu fmt -recursive in deploy/bench/aws"

"$tofu" -chdir="$work" init -backend=false -input=false -no-color > "$target/bench-aws-check-init.log" 2>&1 \
    || {
        cat "$target/bench-aws-check-init.log" >&2
        fail "tofu init could not fetch the providers hashicorp/aws and hashicorp/random from registry.opentofu.org; no check was run. This is the network or the registry, not a defect of the project."
    }

"$tofu" -chdir="$work" validate -no-color || fail "tofu validate failed"

# Every resource whose type takes tags sets them: the test suite lists the resources it checks, and this is what keeps
# a resource added later out of the gap between that list and the provider's schema.
"$tofu" -chdir="$work" providers schema -json | python3 -I -c '
import glob, json, re, sys
schema = json.load(sys.stdin)["provider_schemas"]
taggable = set()
for provider in schema.values():
    for name, resource in provider.get("resource_schemas", {}).items():
        if "tags" in resource["block"].get("attributes", {}):
            taggable.add(name)
missing = []
for path in sorted(glob.glob(sys.argv[1] + "/*.tf")):
    text = open(path).read()
    for match in re.finditer(r"^resource \"([a-z0-9_]+)\" \"([a-z0-9_]+)\" \{$", text, re.M):
        depth, end = 1, match.end()
        while depth:
            end += 1
            depth += {"{": 1, "}": -1}.get(text[end - 1], 0)
        if match.group(1) in taggable and not re.search(r"^\s*tags\s*=", text[match.end():end], re.M):
            missing.append("%s.%s in %s" % (match.group(1), match.group(2), path.rsplit("/", 1)[-1]))
if missing:
    sys.exit("resources that take tags and set none: " + ", ".join(missing))
' "$work" || fail "a resource that takes tags sets none"
"$tofu" -chdir="$work" test -no-color > "$target/bench-aws-check-test.log" 2>&1 || {
    cat "$target/bench-aws-check-test.log" >&2
    fail "tofu test failed"
}
cat "$target/bench-aws-check-test.log"
ran=$(sed -n 's/^Success! \([0-9]*\) passed, 0 failed\.$/\1/p' "$target/bench-aws-check-test.log")
[ "$ran" = "$expected_runs" ] || fail "tofu test passed '$ran' runs, and this script expects exactly $expected_runs: a run was added or lost, or none ran"

# A plan that is given no input must name exactly the variables that have no default, and fail.
if "$tofu" -chdir="$work" test -no-color -test-directory=tests_missing > "$target/bench-aws-check-missing.log" 2>&1; then
    fail "tofu test with no input given succeeded: a variable that must be supplied has a default"
fi
reported=$(sed -n 's/^.*The root module input variable "\([a-z_]*\)" is not set.*$/\1/p' "$target/bench-aws-check-missing.log" | sort -u | tr '\n' ' ' | sed 's/ $//')
if [ "$reported" != "$required" ]; then
    cat "$target/bench-aws-check-missing.log" >&2
    fail "the variables a plan asks for are '$reported' and this script lists '$required'"
fi

for entry in $expected_shell_checks; do
    name=${entry%%:*}
    sh "$work/scripts/$name.sh" > "$target/bench-aws-check-$name.log" 2>&1 || {
        cat "$target/bench-aws-check-$name.log" >&2
        fail "the shell test $name failed"
    }
    ran=$(sed -n "s/^$name: \\([0-9]*\\) checks passed\$/\\1/p" "$target/bench-aws-check-$name.log")
    [ "$ran" = "${entry#*:}" ] || fail "the shell test $name passed '$ran' checks, and this script expects exactly ${entry#*:}"
done

# The configs the nodes load are the configs Ostrel itself accepts: each fixture is what tofu renders for the test
# inputs of its Backend (a run of the test suite compares the two), and the workspace binary checks it, without the
# secrets it names. A copy with the Backend kind broken must be refused, or the check proves nothing.
command -v cargo > /dev/null 2>&1 || fail "cargo is needed to run ostrel config check over the deployed config; no check was run"
for kind in redis postgres; do
    case "$kind" in
        redis) fixture=$project/tests/fixtures/node-config.yaml ;;
        postgres) fixture=$project/tests/fixtures/node-config-postgres.yaml ;;
    esac
    (cd "$root" && cargo run -q -p ostrel -- --config "$fixture" config check --no-secrets) > "$target/bench-aws-check-config-$kind.log" 2>&1 || {
        cat "$target/bench-aws-check-config-$kind.log" >&2
        fail "ostrel config check refused the $kind config the bench environment deploys"
    }
    sed "s/^  kind: $kind\$/  kind: nonsense/" "$fixture" > "$target/bench-aws-check-broken.yaml"
    if cmp -s "$fixture" "$target/bench-aws-check-broken.yaml"; then
        fail "the broken copy of the $kind config is not broken"
    fi
    if (cd "$root" && cargo run -q -p ostrel -- --config "$target/bench-aws-check-broken.yaml" config check --no-secrets) > /dev/null 2>&1; then
        fail "ostrel config check accepted a config whose Backend kind is nonsense"
    fi
done
echo "bench-aws-check: OpenTofu $version: fmt, validate, test (mocked providers), the inputs a plan asks for, the shell tests, and ostrel config check over both deployed configs passed"
