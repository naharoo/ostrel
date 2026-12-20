#!/bin/sh
# The driver of the Python SDK, as the conformance runner starts it.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
python=${OSTREL_PYTHON:-$here/../.venv/bin/python}
PYTHONPATH="$here${PYTHONPATH:+:$PYTHONPATH}" exec "$python" -u -m conformance_driver
