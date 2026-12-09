#!/usr/bin/env bash
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# The nextest filter of `scripts/check-host.sh affected` (docs/development.md
# "Test speed"): the tests of the crates this branch changed and of every
# crate that depends on them.
#
# Usage: scripts/affected-filter.sh
#   Compares the working copy `@` with its fork point from `main` (or with
#   the revision in KISEKI_AFFECTED_REV). Three outcomes on standard output:
#     a filter   `rdeps(=a) | rdeps(=b)`: run those tests
#     nothing    run every test
#     `none`     run no test (documentation only)
#   What it chose and why goes to standard error.
#
# Rule: a changed path under `crates/<crate>/` selects that crate and its
# reverse dependencies. Documentation selects no test: `*.md` outside
# `crates/`, `.claude/`, and `docs/` except `docs/user/examples/` (the udev
# rule there is read by a kiseki-flash test, so that directory counts as
# code). A diff of documentation only runs no test. Any other path
# (configs, board files, `fw/`, `web/`, `scripts/`, `Cargo.toml`,
# `Cargo.lock`, `.cargo/`, `.config/`) selects every test, because tests read
# such files at run time or they change the build. No change at all selects
# every test (the decision to run none is about documentation-only diffs).
#
# Guard: if any Rust source under `crates/` or `fw/kiseki-fw-support`
# includes a file under `docs/` other than `docs/user/examples/`, the
# documentation rule is unsafe and every test runs.
set -euo pipefail
cd "$(dirname "$0")/.."

if grep -rEn --include='*.rs' '(include_str|include_bytes)!\(.*(docs|\.claude|\.md|AGENTS|README)' \
    crates fw/kiseki-fw-support 2>/dev/null | grep -v 'docs/user/examples/' >&2; then
    echo "affected: a source includes a documentation file (above); running every test" >&2
    exit 0
fi

from="${KISEKI_AFFECTED_REV:-heads(::@ & ::main)}"
summary="$(jj diff --from "$from" --to @ --summary)" || {
    echo "affected: jj diff failed; running every test" >&2
    exit 0
}

# Every path a line names: `M p`, `A p`, `D p`, and both sides of a rename
# or copy, `R pre{old => new}post`.
paths=()
while IFS= read -r line; do
    [ -n "$line" ] || continue
    p="${line#? }"
    if [[ "$p" == *"{"*" => "*"}"* ]]; then
        pre="${p%%\{*}"
        rest="${p#*\{}"
        mid="${rest%%\}*}"
        post="${rest#*\}}"
        for side in "${mid%% => *}" "${mid#* => }"; do
            q="$pre$side$post"
            paths+=("${q//\/\//\/}")
        done
    else
        paths+=("$p")
    fi
done <<<"$summary"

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
        docs/user/examples/*)
            echo "affected: $p is read by a test; running every test" >&2
            exit 0
            ;;
        docs/* | .claude/* | *.md) ;;
        *)
            echo "affected: $p is outside a single crate's directory; running every test" >&2
            exit 0
            ;;
    esac
done

if [ "${#crates[@]}" -eq 0 ]; then
    echo "affected: only documentation changed against $from; no test reads it, so no test is selected" >&2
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
