#!/usr/bin/env sh
# Installs the one zig the release builds use, by its hash-checked wheel, into a virtual environment, and prints the
# directory to put on the PATH. cargo-zigbuild finds it through `python3 -m ziglang`.
# Usage: scripts/install-zig.sh <directory-for-the-environment>
set -eu

environment=$1
here=$(cd "$(dirname "$0")" && pwd)

python3 -m venv "$environment"
"$environment/bin/pip" install --quiet --require-hashes --requirement "$here/zig-requirements.txt"
echo "$environment/bin"
