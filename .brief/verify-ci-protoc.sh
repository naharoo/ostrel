#!/usr/bin/env sh
# The workflow parses, and the commands of the `Install protoc` step do what they claim: the pinned release is
# fetched, its checksum matches, and the binary the step installs says it is 28.3.
set -eux
cd /work
sdks/python/.venv/bin/python -m pip install --quiet --disable-pip-version-check pyyaml
sdks/python/.venv/bin/python - <<'PARSE'
import yaml
d = yaml.safe_load(open('.github/workflows/ci.yml'))
print('PROTOC pins:', {k: v for k, v in d['env'].items() if k.startswith('PROTOC')})
for job in ('e2e', 'ready-python'):
    steps = [s.get('name') or s.get('uses') or s.get('run', '').splitlines()[0] for s in d['jobs'][job]['steps']]
    print(job, '->', steps)
PARSE
version=$(sdks/python/.venv/bin/python -c "import yaml;print(yaml.safe_load(open('.github/workflows/ci.yml'))['env']['PROTOC_VERSION'])")
sha=$(sdks/python/.venv/bin/python -c "import yaml;print(yaml.safe_load(open('.github/workflows/ci.yml'))['env']['PROTOC_SHA256'])")
prefix=$(mktemp -d)
curl -fsSLo "$prefix/protoc.zip" "https://github.com/protocolbuffers/protobuf/releases/download/v$version/protoc-$version-linux-x86_64.zip"
echo "$sha  $prefix/protoc.zip" | sha256sum --check
unzip -q -o "$prefix/protoc.zip" -d "$prefix/usr" 'bin/protoc' 'include/*'
chmod 0755 "$prefix/usr/bin/protoc"
"$prefix/usr/bin/protoc" --version
test "$("$prefix/usr/bin/protoc" --version)" = "libprotoc $version"
echo "PROTOC STEP OK: the pinned release installs and reports libprotoc $version"
