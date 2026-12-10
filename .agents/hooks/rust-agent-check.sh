#!/usr/bin/env bash
# Deterministic Rust feedback for coding agents, shared by the Claude Code hooks and the OpenCode plugin.
#
#   rust-agent-check.sh edit FILE...            rustfmt the edited files, then cargo check/clippy their packages
#   rust-agent-check.sh gate                    run the definition of done on every changed package
#   rust-agent-check.sh lints-changed OLD NEW   exit 1 when the [lints] tables of two Cargo.toml files differ
#   rust-agent-check.sh claude-post-edit        PostToolUse hook (Edit|Write|MultiEdit), JSON on stdin
#   rust-agent-check.sh claude-pre-edit         PreToolUse hook (Edit|Write|MultiEdit), JSON on stdin
#   rust-agent-check.sh claude-stop             Stop hook, JSON on stdin
#
# Exit status 2 means "the agent must act on stderr". Settings come from the environment or from
# .rust-agent.env at the repository root (KEY=value lines):
#
#   RUST_AGENT_EDIT_CHECK=check|clippy|none   per-edit check (default: check)
#   RUST_AGENT_EDIT_TIMEOUT=90                seconds before the per-edit check gives up
#   RUST_AGENT_GATE=on|off                    run the gate when the agent finishes (default: on)
#   RUST_AGENT_GATE_SCOPE=workspace|package   gate the whole workspace or only changed packages (default: workspace)
#   RUST_AGENT_GATE_CMD="just ready"          replace the built-in gate with the project's own command
#   RUST_AGENT_FEATURES="--all-features"      feature flags passed to clippy, test and doc (default: --all-features)
#   RUST_AGENT_TEST_RUNNER=auto|nextest|cargo (default: auto, nextest when installed)
#   RUST_AGENT_GATE_DOC=on|off                build docs with -D warnings in the gate (default: on)
#   RUST_AGENT_MAX_LINES=60                   lines of tool output passed back to the agent
#   RUST_AGENT_MAX_BLOCKS=3                   consecutive failed gates before the agent may stop anyway

set -u

ROOT="$(git rev-parse --show-toplevel 2>/dev/null || pwd)"
if [ -f "$ROOT/.rust-agent.env" ]; then
  set -a
  # shellcheck disable=SC1091
  . "$ROOT/.rust-agent.env"
  set +a
fi

EDIT_CHECK="${RUST_AGENT_EDIT_CHECK:-check}"
EDIT_TIMEOUT="${RUST_AGENT_EDIT_TIMEOUT:-90}"
GATE="${RUST_AGENT_GATE:-on}"
GATE_SCOPE="${RUST_AGENT_GATE_SCOPE:-workspace}"
GATE_CMD="${RUST_AGENT_GATE_CMD:-}"
FEATURES="${RUST_AGENT_FEATURES:---all-features}"
TEST_RUNNER="${RUST_AGENT_TEST_RUNNER:-auto}"
GATE_DOC="${RUST_AGENT_GATE_DOC:-on}"
MAX_LINES="${RUST_AGENT_MAX_LINES:-60}"
MAX_BLOCKS="${RUST_AGENT_MAX_BLOCKS:-3}"

# The output is parsed here and read by a model; colour codes break both.
export CARGO_TERM_COLOR=never

case ":$PATH:" in
  *":$HOME/.cargo/bin:"*) ;;
  *) [ -d "$HOME/.cargo/bin" ] && PATH="$HOME/.cargo/bin:$PATH" ;;
esac

have() { command -v "$1" >/dev/null 2>&1; }

# Nearest directory at or above $1 whose Cargo.toml declares a package.
package_dir() {
  local dir
  dir="$(cd "$(dirname "$1")" 2>/dev/null && pwd)" || return 1
  while [ -n "$dir" ] && [ "$dir" != "/" ]; do
    if [ -f "$dir/Cargo.toml" ] && grep -q '^[[:space:]]*\[package\]' "$dir/Cargo.toml"; then
      printf '%s\n' "$dir"
      return 0
    fi
    case "$dir" in "$ROOT") break ;; esac
    dir="$(dirname "$dir")"
  done
  return 1
}

workspace_manifest() {
  cargo locate-project --workspace --message-format plain --manifest-path "$1/Cargo.toml" 2>/dev/null ||
    printf '%s\n' "$1/Cargo.toml"
}

edition_of() {
  local manifest="$1" edition
  edition="$(sed -n 's/^[[:space:]]*edition[[:space:]]*=[[:space:]]*"\([0-9]*\)".*/\1/p' "$manifest" | head -n 1)"
  if [ -z "$edition" ]; then
    edition="$(sed -n 's/^[[:space:]]*edition[[:space:]]*=[[:space:]]*"\([0-9]*\)".*/\1/p' \
      "$(workspace_manifest "$(dirname "$manifest")")" | head -n 1)"
  fi
  printf '%s\n' "${edition:-2024}"
}

truncate_output() {
  local lines
  lines="$(wc -l <"$1" | tr -d ' ')"
  if [ "$lines" -gt "$MAX_LINES" ]; then
    head -n "$MAX_LINES" "$1"
    printf '... (%s more lines; rerun the command to see them)\n' "$((lines - MAX_LINES))"
  else
    cat "$1"
  fi
}

# Runs "$@" with a time limit; exit status 124 on timeout.
with_timeout() {
  local limit="$1" pid watcher status
  shift
  "$@" &
  pid=$!
  (sleep "$limit" && kill "$pid" 2>/dev/null) &
  watcher=$!
  wait "$pid"
  status=$?
  if kill "$watcher" 2>/dev/null; then
    wait "$watcher" 2>/dev/null
  else
    status=124
  fi
  return "$status"
}

cmd_edit() {
  have cargo || return 0
  local file dir packages="" out status=0 pkg
  out="$(mktemp)"
  for file in "$@"; do
    case "$file" in
      *.rs | */Cargo.toml | Cargo.toml) ;;
      *) continue ;;
    esac
    [ -f "$file" ] || continue
    dir="$(package_dir "$file")" || continue
    if [ "${file##*.}" = "rs" ] && have rustfmt; then
      rustfmt --edition "$(edition_of "$dir/Cargo.toml")" "$file" >/dev/null 2>&1 || true
    fi
    case "
$packages
" in
      *"
$dir
"*) ;;
      *) packages="$packages
$dir" ;;
    esac
  done
  [ "$EDIT_CHECK" = "none" ] && { rm -f "$out"; return 0; }
  for pkg in $packages; do
    [ -n "$pkg" ] || continue
    : >"$out"
    (cd "$pkg" && with_timeout "$EDIT_TIMEOUT" cargo "$EDIT_CHECK" --quiet --all-targets --message-format=short) \
      >"$out" 2>&1
    case $? in
      124)
        printf 'cargo %s timed out after %ss in %s; run it yourself before finishing.\n' \
          "$EDIT_CHECK" "$EDIT_TIMEOUT" "${pkg#"$ROOT"/}" >&2
        ;;
      *)
        if grep -Eq '(^|: )(error|warning)(\[[A-Za-z0-9_]+\])?:' "$out"; then
          {
            printf 'cargo %s reports problems in %s (expected mid-change; fix them before finishing):\n' \
              "$EDIT_CHECK" "${pkg#"$ROOT"/}"
            grep -Ev '^(error|warning): (could not compile|build failed|`[^`]*` \((lib|bin|test)[^)]*\) generated)' "$out" |
              sed "s#^$pkg/##" >"$out.filtered"
            truncate_output "$out.filtered"
          } >&2
          status=2
        fi
        ;;
    esac
  done
  rm -f "$out" "$out.filtered"
  return "$status"
}

changed_rust_paths() {
  git -C "$ROOT" status --porcelain=v1 -uall 2>/dev/null |
    sed -e 's/^...//' -e 's/.* -> //' -e 's/^"\(.*\)"$/\1/' |
    grep -E '(\.rs|(^|/)Cargo\.(toml|lock)|(^|/)rust-toolchain(\.toml)?)$' || true
}

fingerprint() {
  {
    git -C "$ROOT" diff HEAD -- $(changed_rust_paths) 2>/dev/null
    for path in $(git -C "$ROOT" ls-files --others --exclude-standard 2>/dev/null |
      grep -E '(\.rs|Cargo\.(toml|lock))$'); do
      printf '%s\n' "$path"
      cat "$ROOT/$path" 2>/dev/null
    done
    printf '%s|%s|%s|%s|%s\n' "$GATE_SCOPE" "$GATE_CMD" "$FEATURES" "$TEST_RUNNER" "$GATE_DOC"
  } | (shasum 2>/dev/null || sha1sum) | cut -d ' ' -f 1
}

state_dir() {
  local dir
  dir="$(git -C "$ROOT" rev-parse --absolute-git-dir 2>/dev/null)/rust-agent" || dir="${TMPDIR:-/tmp}/rust-agent"
  mkdir -p "$dir"
  printf '%s\n' "$dir"
}

run_step() {
  local name="$1" out="$2"
  shift 2
  if ! "$@" >"$out" 2>&1; then
    {
      printf 'Rust gate failed at: %s\n$ %s\n' "$name" "$*"
      truncate_output "$out"
    } >"$out.report"
    return 1
  fi
}

has_library() {
  cargo metadata --no-deps --format-version 1 2>/dev/null | grep -Eq '"kind":\["(lib|rlib|dylib|proc-macro)"'
}

# Runs the definition of done in the current directory; stops at the first failing step.
gate_target() {
  local runner="$1" out="$2" scope=""
  grep -q '^[[:space:]]*\[workspace\]' Cargo.toml && scope="--workspace"
  # shellcheck disable=SC2086
  run_step "format" "$out" cargo fmt --all --check || return 1
  # shellcheck disable=SC2086
  run_step "clippy" "$out" env CARGO_BUILD_WARNINGS=deny cargo clippy --quiet $scope --all-targets $FEATURES ||
    return 1
  if [ "$runner" = "nextest" ]; then
    # shellcheck disable=SC2086
    run_step "tests" "$out" cargo nextest run $scope $FEATURES --no-tests=warn --status-level fail \
      --final-status-level fail || return 1
    if has_library; then
      # shellcheck disable=SC2086
      run_step "doc tests" "$out" cargo test --quiet $scope $FEATURES --doc || return 1
    fi
  else
    # shellcheck disable=SC2086
    run_step "tests" "$out" cargo test --quiet $scope $FEATURES || return 1
  fi
  if [ "$GATE_DOC" = "on" ]; then
    # shellcheck disable=SC2086
    run_step "docs" "$out" env RUSTDOCFLAGS="-D warnings" cargo doc --quiet $scope --no-deps $FEATURES || return 1
  fi
}

gate_targets() {
  local path dir targets=""
  for path in $(changed_rust_paths); do
    case "$path" in
      */Cargo.lock | Cargo.lock | */rust-toolchain* | rust-toolchain*) dir="$(dirname "$ROOT/$path")"
        [ -f "$dir/Cargo.toml" ] || continue ;;
      *) [ -e "$ROOT/$path" ] || path="$(dirname "$path")/."
        dir="$(package_dir "$ROOT/$path")" || continue ;;
    esac
    if [ "$GATE_SCOPE" = "workspace" ]; then
      dir="$(dirname "$(workspace_manifest "$dir")")"
    fi
    case "
$targets
" in
      *"
$dir
"*) ;;
      *) targets="$targets
$dir" ;;
    esac
  done
  printf '%s\n' "$targets" | sed '/^$/d'
}

cmd_gate() {
  [ "$GATE" = "off" ] && return 0
  have cargo || return 0
  # Where the gate command's program is absent, the gate runs elsewhere (a build container).
  [ -z "$GATE_CMD" ] || have "${GATE_CMD%% *}" || return 0
  local state print target out runner
  [ -n "$(changed_rust_paths)" ] || return 0
  state="$(state_dir)"
  print="$(fingerprint)"
  if [ -f "$state/gate.pass" ] && [ "$(cat "$state/gate.pass")" = "$print" ]; then
    return 0
  fi
  out="$(mktemp)"
  if [ -n "$GATE_CMD" ]; then
    if ! (cd "$ROOT" && run_step "$GATE_CMD" "$out" sh -c "$GATE_CMD"); then
      cat "$out.report" >&2
      rm -f "$out" "$out.report"
      return 2
    fi
  else
    runner="$TEST_RUNNER"
    if [ "$runner" = "auto" ]; then
      if cargo nextest --version >/dev/null 2>&1; then runner=nextest; else runner=cargo; fi
    fi
    for target in $(gate_targets); do
      if ! (cd "$target" && gate_target "$runner" "$out"); then
        {
          printf 'In %s:\n' "${target#"$ROOT"/}"
          cat "$out.report"
          printf '\nFix the cause in the code. Do not edit tests, assertions, lint tables, clippy.toml, rustfmt.toml or\n'
          printf 'rust-toolchain.toml to get green. If the failure is outside your change, say so to the user instead.\n'
        } >&2
        rm -f "$out" "$out.report"
        return 2
      fi
    done
  fi
  rm -f "$out" "$out.report"
  printf '%s\n' "$print" >"$state/gate.pass"
  return 0
}

lint_tables() {
  [ -f "$1" ] || return 0
  awk '
    /^[[:space:]]*\[/ {
      header = $0
      gsub(/[[:space:]]/, "", header)
      inside = (header ~ /^\[(workspace\.)?lints(\.|\])/)
    }
    /^[[:space:]]*(workspace\.)?lints[.[:space:]=]/ && !inside { print; next }
    inside { gsub(/[[:space:]]+$/, ""); if (length($0) > 0) print }
  ' "$1"
}

cmd_lints_changed() {
  [ "$(lint_tables "$1")" = "$(lint_tables "$2")" ]
}

json() { jq -r "$1 // empty" <<<"$INPUT"; }

claude_file() {
  json '.tool_input.file_path'
}

cmd_claude_post_edit() {
  INPUT="$(cat)"
  local file
  file="$(claude_file)"
  [ -n "$file" ] || return 0
  cmd_edit "$file"
}

protected_config() {
  case "$(basename "$1")" in
    clippy.toml | .clippy.toml | rustfmt.toml | .rustfmt.toml | rust-toolchain | rust-toolchain.toml | deny.toml | \
      .rust-agent.env | rust-agent-check.sh | rust-guard.ts) return 0 ;;
  esac
  case "$1" in
    */.claude/settings.json) return 0 ;;
  esac
  return 1
}

ask() {
  jq -n --arg reason "$1" '{hookSpecificOutput: {hookEventName: "PreToolUse", permissionDecision: "ask",
    permissionDecisionReason: $reason}}'
}

cmd_claude_pre_edit() {
  INPUT="$(cat)"
  local file proposed
  file="$(claude_file)"
  [ -n "$file" ] || return 0
  if protected_config "$file"; then
    ask "$(basename "$file") is protected quality configuration; the user must approve changes to it."
    return 0
  fi
  [ "$(basename "$file")" = "Cargo.toml" ] || return 0
  proposed="$(mktemp)"
  jq -r --rawfile current "$file" '
    def apply($text; $old; $new; $all):
      if $all then ($text | split($old) | join($new))
      else ($text | index($old)) as $at
        | if $at == null then $text else $text[:$at] + $new + $text[$at + ($old | length):] end
      end;
    if .tool_name == "Write" then .tool_input.content
    elif .tool_name == "MultiEdit" then
      reduce .tool_input.edits[] as $e ($current; apply(.; $e.old_string; $e.new_string; ($e.replace_all // false)))
    else apply($current; .tool_input.old_string; .tool_input.new_string; (.tool_input.replace_all // false))
    end' <<<"$INPUT" >"$proposed" 2>/dev/null || { rm -f "$proposed"; return 0; }
  if ! cmd_lints_changed "$file" "$proposed"; then
    ask "This edit changes the lint tables in $(basename "$(dirname "$file")")/Cargo.toml; the user must approve it."
  fi
  rm -f "$proposed"
  return 0
}

cmd_claude_stop() {
  INPUT="$(cat)"
  local state session count status
  state="$(state_dir)"
  session="$(json '.session_id' | tr -cd 'A-Za-z0-9_-')"
  count="$(cat "$state/blocks.$session" 2>/dev/null || echo 0)"
  cmd_gate
  status=$?
  if [ "$status" -eq 0 ]; then
    rm -f "$state/blocks.$session"
    return 0
  fi
  count=$((count + 1))
  if [ "$count" -gt "$MAX_BLOCKS" ]; then
    rm -f "$state/blocks.$session"
    jq -n --arg n "$MAX_BLOCKS" \
      '{systemMessage: ("The Rust gate still fails after " + $n + " attempts; the agent stopped without a green gate.")}'
    return 0
  fi
  printf '%s\n' "$count" >"$state/blocks.$session"
  return 2
}

mode="${1:-}"
[ $# -gt 0 ] && shift
case "$mode" in
  edit) cmd_edit "$@" ;;
  gate) cmd_gate ;;
  lints-changed) cmd_lints_changed "$@" ;;
  claude-post-edit) cmd_claude_post_edit ;;
  claude-pre-edit) cmd_claude_pre_edit ;;
  claude-stop) cmd_claude_stop ;;
  *)
    sed -n '2,9p' "$0" | sed 's/^# \{0,1\}//' >&2
    exit 64
    ;;
esac
