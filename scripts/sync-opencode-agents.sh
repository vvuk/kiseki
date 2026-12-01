#!/usr/bin/env bash
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# Copy the Claude agent definitions in `.claude/agents/*.md` to OpenCode's
# `.opencode/agents/`, rewriting them for this repo's models.
#
#   opus   -> openrouter/~deepseek/deepseek-pro-latest
#   sonnet -> openrouter/~deepseek/deepseek-flash-latest
#
# What is rewritten:
#
#   * the frontmatter `model:` value is mapped to the fully qualified
#     provider/model reference above (an unknown value is kept, with a warning);
#   * `mode: subagent` is added when the file has no `mode:`, because these
#     agents are launched by the coordinator through the subagent tool;
#   * model names in the body text are replaced with the short model names
#     (`deepseek-pro-latest`, `deepseek-flash-latest`), so the in-prompt
#     dispatch instructions ("name its model (`sonnet` or `opus`)") stay true.
#
# Everything else (description, prompt) is copied verbatim. Re-run after
# editing `.claude/agents/`; existing files in `.opencode/agents/` are
# overwritten, files there with no source are left alone.
#
# Usage: scripts/sync-opencode-agents.sh [--check]
#   --check  write nothing; exit 1 if `.opencode/agents/` is out of date.

set -euo pipefail

root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
src_dir="$root/.claude/agents"
dst_dir="$root/.opencode/agents"

pro_model="openrouter/~deepseek/deepseek-pro-latest"
flash_model="openrouter/~deepseek/deepseek-flash-latest"
pro_short="deepseek-pro-latest"
flash_short="deepseek-flash-latest"

check=0
case "${1:-}" in
  "") ;;
  --check) check=1 ;;
  -h | --help)
    sed -n '2,/^# Usage/{/^# Usage/d;s/^# \{0,1\}//;p}' "$0"
    exit 0
    ;;
  *)
    echo "unknown argument: $1 (try --help)" >&2
    exit 2
    ;;
esac

# Map a frontmatter model value to a provider/model reference.
map_model() {
  case "${1,,}" in
    opus) echo "$pro_model" ;;
    sonnet) echo "$flash_model" ;;
    *) return 1 ;;
  esac
}

# Replace model names in prose (`opus`, `sonnet`) with this repo's models.
rename_models() {
  sed -E -e "s/\\bopus\\b/$pro_short/gI" -e "s/\\bsonnet\\b/$flash_short/gI" "$@"
}

# Rewrite one agent file into $2.
render() {
  local src=$1 dst=$2
  local tmp
  tmp=$(mktemp -d)

  # Split the frontmatter (between the first two `---` lines) from the body.
  : >"$tmp/fm"
  : >"$tmp/body"
  awk -v fm="$tmp/fm" -v body="$tmp/body" '
    NR == 1 && $0 == "---" { infm = 1; print > fm; next }
    infm && $0 == "---"    { infm = 0; closed = 1; print > fm; next }
    infm                   { print > fm; next }
    closed                 { print > body; next }
    { print > body }
  ' "$src"

  local -a fm_lines=()
  if [[ -s $tmp/fm ]]; then
    mapfile -t fm_lines <"$tmp/fm"
  fi

  local have_mode=0 line value mapped
  local -a out=()
  for line in ${fm_lines[@]+"${fm_lines[@]}"}; do
    if [[ $line == "---" ]]; then
      out+=("$line")
      continue
    fi
    if [[ $line =~ ^mode:[[:space:]]*[^[:space:]] ]]; then
      have_mode=1
    fi
    if [[ $line =~ ^model:[[:space:]]*(.*[^[:space:]])[[:space:]]*$ ]]; then
      value=${BASH_REMATCH[1]}
      if mapped=$(map_model "$value"); then
        line="model: $mapped"
      else
        echo "warning: $src: model '$value' is neither opus nor sonnet, kept as is" >&2
      fi
    else
      line=$(printf '%s\n' "$line" | rename_models)
    fi
    out+=("$line")
  done

  if [[ ${#out[@]} -gt 0 && $have_mode -eq 0 ]]; then
    # Insert `mode: subagent` before the closing delimiter.
    local last=$((${#out[@]} - 1))
    local -a with_mode=()
    local i
    for ((i = 0; i < last; i++)); do
      with_mode+=("${out[$i]}")
    done
    with_mode+=("mode: subagent")
    with_mode+=("${out[$last]}")
    out=(${with_mode[@]+"${with_mode[@]}"})
  fi

  {
    if [[ ${#out[@]} -gt 0 ]]; then
      printf '%s\n' ${out[@]+"${out[@]}"}
    fi
    rename_models "$tmp/body"
  } >"$dst"
  rm -rf "$tmp"
}

if [[ ! -d $src_dir ]]; then
  echo "no agent definitions at $src_dir" >&2
  exit 1
fi

status=0
mkdir -p "$dst_dir"
for src in "$src_dir"/*.md; do
  [[ -e $src ]] || continue
  name=$(basename "$src")
  dst="$dst_dir/$name"
  if [[ $check -eq 1 ]]; then
    tmp_out=$(mktemp)
    render "$src" "$tmp_out"
    if [[ ! -f $dst ]] || ! diff -q "$tmp_out" "$dst" >/dev/null; then
      echo "out of date: $dst" >&2
      status=1
    fi
    rm -f "$tmp_out"
  else
    render "$src" "$dst"
    echo "wrote ${dst#"$root"/}"
  fi
done

exit "$status"
