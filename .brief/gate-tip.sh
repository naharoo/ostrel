#!/usr/bin/env sh
# The gate of this package on the merged tip: the Rust gate and the gate of the Python SDK, whose shared files
# this package touched.
set -u
cd /work
just ready
rust=$?
echo "=== just ready exit=$rust"
just ready-python
python=$?
echo "=== just ready-python exit=$python"
echo "=== GATE rust=$rust python=$python"
[ "$rust" -eq 0 ] && [ "$python" -eq 0 ]
