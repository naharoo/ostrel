#!/usr/bin/env sh
# The gate of the Python SDK: formatting, lint, types, tests with coverage, the generated wire modules and licences, in a virtual
# environment of its own. It builds the matrix fixtures first, because the modules they import are generated and the types of the
# fixtures cannot be read without them. Usage: ./ready.sh (from sdks/python)
set -eu

cd "$(dirname "$0")"
python3 -m venv .venv
.venv/bin/python -m pip install --quiet --disable-pip-version-check -e '.[dev]'
scripts/build-fixtures.sh
.venv/bin/ruff format --check
.venv/bin/ruff check
.venv/bin/mypy
.venv/bin/pytest --cov --cov-report=term-missing --cov-report=xml
.venv/bin/python scripts/check-coverage.py
scripts/generate-wire.sh --check
scripts/check-licenses-test.sh
PATH="$PWD/.venv/bin:$PATH" scripts/check-licenses.sh
scripts/check-wheel.sh
