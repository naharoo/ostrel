#!/usr/bin/env sh
# Prints the version of the workspace, the one every crate and the released binary carry.
set -eu
sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n 1
