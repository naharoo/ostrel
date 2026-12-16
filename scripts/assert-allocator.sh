#!/usr/bin/env sh
# Fails unless every binary named holds mimalloc. The release binaries are stripped, so no symbol names are left to
# look for; the string below is one the mimalloc C library carries for its own environment options, and it is in a
# binary only when the global allocator of `crates/ostrel/src/main.rs` links the library.
# Usage: scripts/assert-allocator.sh <binary>...
set -eu

[ "$#" -gt 0 ] || { echo "assert-allocator: no binary named" >&2; exit 2; }
for binary in "$@"; do
    [ -f "$binary" ] || { echo "assert-allocator: $binary does not exist" >&2; exit 2; }
    grep -aq 'environment option mimalloc_%s has an invalid value' "$binary" \
        || { echo "assert-allocator: $binary does not hold mimalloc: the musl allocator would serialise its allocations" >&2; exit 1; }
done
