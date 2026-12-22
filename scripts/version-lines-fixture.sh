#!/usr/bin/env sh
# Sourced by sdk-versions-test.sh and release-test.sh: writes into a fixture tree, at the paths of this repository,
# the source lines that carry a version the manifests do not: the SDK_VERSION a runtime announces, the range the
# TypeScript surface check admits, and the range every generated stub declares and the image a deployment example runs.

# write_version_lines <root> <version>
write_version_lines() {
    root=$1
    version=$2
    runtime=$root/sdks/ts/packages/sdk/src
    golden=$root/crates/ostrel-codegen/tests/golden
    check=$root/crates/ostrel-codegen/tests/ts-check
    mkdir -p "$runtime" "$root/sdks/python/src/ostrel" "$check/surface" \
        "$golden/java/io/acme/orders" "$golden/ts/acme/orders/v1" "$golden/ts-keys/acme/keys/v1" "$golden/python/acme/orders/v1"
    printf "export const SDK_NAME = 'ostrel-ts';\nexport const SDK_VERSION = '%s';\n" "$version" > "$runtime/runtime.ts"
    printf 'SDK_NAME = "ostrel-python"\nSDK_VERSION = "%s"\n' "$version" > "$root/sdks/python/src/ostrel/_version.py"
    printf 'export type AdmittedRanges = "^%s";\n' "$version" > "$check/surface/index.d.ts"
    printf 'export const matched: sdk.RuntimeAdmits<"^%s"> = true;\n' "$version" > "$check/usage_check.ts"
    printf 'pub const REQUIRED_RUNTIME: &str = "^%s";\n' "$version" > "$golden/acme.orders.v1.ostrel.rs"
    printf '    public static final String REQUIRED_RUNTIME = "^%s";\n' "$version" > "$golden/java/io/acme/orders/AcmeOrdersV1Descriptor.java"
    printf 'export const REQUIRED_RUNTIME = "^%s";\n' "$version" > "$golden/ts/acme/orders/v1/orders_ostrel.ts"
    printf 'export const REQUIRED_RUNTIME = "^%s";\n' "$version" > "$golden/ts-keys/acme/keys/v1/keys_ostrel.ts"
    printf 'REQUIRED_RUNTIME: _Final = "^%s"\n' "$version" > "$golden/python/acme/orders/v1/orders_ostrel.py"
    mkdir -p "$root/deploy/examples"
    for example in 30-migrate-job 40-node; do
        printf '          image: ghcr.io/naharoo/ostrel:%s\n' "$version" > "$root/deploy/examples/$example.yaml"
    done
}
