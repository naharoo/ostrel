#!/usr/bin/env sh
set -eu
cd /work
export OSTREL_E2E_POLYGLOT=1
cargo nextest run -p ostrel-e2e --all-features --locked \
  -E 'test(/^polyglot_window::/) + test(/polyglot::/)' 2>&1 | tail -8
sh /work/.brief/mutate-python.sh
