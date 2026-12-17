#!/usr/bin/env bash
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# The nextest filter of `scripts/check-host.sh affected` (docs/development.md
# "Test speed"): the tests of the crates this branch changed and of every
# crate that depends on them.
#
# Usage: scripts/affected-filter.sh [--paths]
#   Compares the working copy `@` with its fork point from `main` (or with
#   the revision in KISEKI_AFFECTED_REV). Three outcomes on standard output:
#     a filter   `rdeps(=a) | rdeps(=b)`: run those tests
#     nothing    run every test
#     `none`     run no test (documentation only)
#   What it chose and why goes to standard error. With `--paths` it prints
#   instead every side of every change, one per line: `<type><TAB><path>`,
#   both sides of a rename or copy, the absent side of an addition or
#   deletion included. <type> is jj's file type (`file`, `symlink`, `tree`,
#   `git-submodule`, `conflict`), `absent`, or `escaped` for a path with a
#   character jj escapes (a tab, newline, quote, backslash or control
#   character), printed in its escaped JSON form. It fails when jj does
#   (landing-gate.sh `docs-land` checks the list).
#
# Rule: a changed path under `crates/<crate>/` selects that crate and its
# reverse dependencies. Documentation selects no test: `*.md` outside
# `crates/`, `.claude/`, and everything under `docs/` (user decision
# 2026-12-09, even though a kiseki-flash test reads the udev rule in
# `docs/user/examples/`). A diff of documentation only runs no test. Any
# other path
# (configs, board files, `fw/`, `web/`, `scripts/`, `Cargo.toml`,
# `Cargo.lock`, `.cargo/`, `.config/`) selects every test, because tests read
# such files at run time or they change the build. No change at all selects
# every test (the decision to run none is about documentation-only diffs).
set -euo pipefail
cd "$(dirname "$0")/.."

from="${KISEKI_AFFECTED_REV:-heads(::@ & ::main)}"
only_paths=0
case "${1:-}" in
    "") ;;
    --paths) only_paths=1 ;;
    *) echo "usage: scripts/affected-filter.sh [--paths]" >&2; exit 2 ;;
esac
# One line per changed entry: source path, target path (JSON-quoted, so no
# name can split a line or a field), source type, target type (`:` and the
# type, only `:` when that side is absent: `read` would merge empty fields).
entries="$(jj diff --from "$from" --to @ -T 'source.path().display().escape_json() ++ "\t" ++ target.path().display().escape_json() ++ "\t:" ++ source.file_type() ++ "\t:" ++ target.file_type() ++ "\n"')" || {
    [ "$only_paths" = 0 ] || { echo "affected: jj diff failed" >&2; exit 1; }
    echo "affected: jj diff failed; running every test" >&2
    exit 0
}

# Every side of every entry as `<type><TAB><path>` (see the usage above).
sides=()
paths=()
escaped=0
side() { # json-quoted path, type
    local q="$1" t="${2#:}"
    t="${t:-absent}"
    if [[ "$q" == *\\* ]]; then
        escaped=1
        sides+=("escaped"$'\t'"$q")
        return
    fi
    q="${q#\"}"
    q="${q%\"}"
    sides+=("$t"$'\t'"$q")
    paths+=("$q")
}
while IFS=$'\t' read -r src dst st dt; do
    [ -n "$src" ] || continue
    side "$src" "$st"
    [ "$dst" = "$src" ] && [ "$dt" = "$st" ] || side "$dst" "$dt"
done <<<"$entries"

if [ "$only_paths" = 1 ]; then
    [ "${#sides[@]}" -eq 0 ] || printf '%s\n' "${sides[@]}"
    exit 0
fi

if [ "$escaped" = 1 ]; then
    echo "affected: a changed path has a character jj escapes; running every test" >&2
    exit 0
fi

if [ "${#paths[@]}" -eq 0 ]; then
    echo "affected: no change against $from; running every test" >&2
    exit 0
fi

crates=()
for p in "${paths[@]}"; do
    case "$p" in
        crates/*/*)
            dir="${p#crates/}"
            dir="${dir%%/*}"
            name="$(sed -n 's/^name = "\(.*\)"$/\1/p' "crates/$dir/Cargo.toml" 2>/dev/null | head -n 1 || true)"
            if [ -z "$name" ]; then
                echo "affected: $p: no package in crates/$dir; running every test" >&2
                exit 0
            fi
            crates+=("$name")
            ;;
        docs/* | .claude/* | *.md) ;;
        *)
            echo "affected: $p is outside a single crate's directory; running every test" >&2
            exit 0
            ;;
    esac
done

if [ "${#crates[@]}" -eq 0 ]; then
    echo "affected: only documentation changed against $from; no test is selected" >&2
    echo none
    exit 0
fi

mapfile -t crates < <(printf '%s\n' "${crates[@]}" | sort -u)
filter=""
for c in "${crates[@]}"; do
    filter="${filter:+$filter | }rdeps(=$c)"
done
echo "affected: changed crates ${crates[*]}; tests of those and their dependents: $filter" >&2
printf '%s\n' "$filter"
