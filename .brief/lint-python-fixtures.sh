#!/usr/bin/env sh
# What the gate of the Python SDK says about the matrix fixtures: ruff formats and lints them, mypy reads
# them against the generated modules the fixture build writes.
set -eux
cd /work/sdks/python
python3 -m venv .venv
.venv/bin/python -m pip install --quiet --disable-pip-version-check -e '.[dev]'
scripts/build-fixtures.sh
.venv/bin/ruff format fixtures/matrix
.venv/bin/ruff check fixtures/matrix --fix --no-cache --output-format concise
.venv/bin/mypy
