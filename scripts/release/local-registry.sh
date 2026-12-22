# shellcheck shell=sh disable=SC2154
# Sourced by the scripts that build a consumer of the three published crates from a local index and from nowhere
# else (install-crates.sh and consumers/consume-rust.sh). Needs `here` (the directory of release/), `crates` (the
# directory of the .crate files), `version`, `names` and `work` (a directory of the script's own).

registry_url="sparse+https://ostrel-local.invalid/"

# The settings, `paths` overrides, vendored sources and credentials of the machine are not in scope: cargo reads
# only the cargo home made here, and downloads the third-party crates into it. Lays the crates out as a registry.
local_registry_index() {
    CARGO_HOME=$work/cargo-home
    export CARGO_HOME
    mkdir -p "$CARGO_HOME"
    python3 -I "$here/crates_index.py" index "$crates" "$work/registry" --version "$version" --names "$names"
}

# Writes the settings of the consumer in $1 that replace the registry its manifest names with the local one.
local_registry_config() {
    mkdir -p "$1/.cargo"
    cat > "$1/.cargo/config.toml" <<CONFIG
[registries.ostrel-local]
index = "$registry_url"

[source.ostrel-local]
registry = "$registry_url"
replace-with = "ostrel-local-directory"

[source.ostrel-local-directory]
local-registry = "$work/registry"
CONFIG
}

# Reads the resolution of the consumer in the current directory back: the lock, then the directories compiled from.
local_registry_read_back() {
    python3 -I "$here/crates_index.py" lock Cargo.lock --source "$registry_url" --names "$names" \
        --crates "$crates" --version "$version" || return 1
    # Cargo unpacks the crates of a registry under the cargo home; a pin compiled from anywhere else was swapped.
    cargo metadata --format-version 1 --locked --filter-platform "$(rustc -vV | sed -n 's/^host: //p')" > "$work/metadata.json"
    python3 -I "$here/crates_index.py" sources "$work/metadata.json" --root "$CARGO_HOME/registry/src" --names "$names"
}
