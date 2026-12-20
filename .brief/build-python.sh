#!/usr/bin/env sh
set -eux
cd /work/sdks/python
protoc --version
python3 -m venv .venv
.venv/bin/python -m pip install --quiet --disable-pip-version-check -e .
scripts/build-fixtures.sh
echo "=== smoke: no arguments"
set +e
fixtures/caller; echo "caller exit=$?"
fixtures/responder; echo "responder exit=$?"
fixtures/caller --endpoint http://127.0.0.1:1 --client-id a --secret b --exchange nonsense; echo "bad exchange exit=$?"
