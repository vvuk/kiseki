#!/usr/bin/env bash
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# The nextest filter of the host tests selected by change: `land` and
# `affected` of the gate, scripts/landing_gate.py (docs/development.md "Tests
# selected by change"): the tests of the crates this branch changed and
# of every crate that depends on them, less the sweeps none of whose
# inputs changed.
#
# Usage: scripts/affected-filter.sh [--paths | --not-docs] [--stdin]
#   Compares the working copy `@` with its fork point from `main` (or with
#   the revision in KISEKI_AFFECTED_REV; KISEKI_AFFECTED_TO names another end
#   than `@`). Three outcomes on standard output:
#     a filter   `rdeps(=a) | rdeps(=b)`, or
#                `(rdeps(=a) | rdeps(=b)) & not (<sweeps left out>)`: run those
#     nothing    run every test
#     `none`     run no test (documentation only)
#   What it chose and why goes to standard error, as lines starting with
#   `affected: ` (the gate runner's summary repeats them).
#   --paths     prints instead every side of every change, one per line:
#               `<type><TAB><path>`, both sides of a rename or copy, the
#               absent side of an addition or deletion included. <type> is
#               jj's file type (`file`, `symlink`, `tree`, `git-submodule`,
#               `conflict`), `absent`, or `escaped` for a path with a
#               character jj escapes (a tab, newline, quote, backslash or
#               control character), printed in its escaped JSON form.
#   --not-docs  prints the sides that are not documentation (below), one
#               per line as `<path>` or `<path> (<type>)`: what
#               `landing-gate.sh docs-land` refuses.
#   --stdin     reads the sides from standard input, in the form `--paths`
#               prints, instead of asking jj (the filter's own checks,
#               scripts/test-affected-filter.sh).
#   It fails when jj does with `--paths` and `--not-docs`.
#
# Documentation, here and for `docs-land` alike (is_doc below): a regular
# file, or the absent side of an addition or deletion, named `*.md`, or
# `*.txt` outside `crates/`, `fw/`, `web/`, `data/` and `.config/` (tests,
# builds and this filter read such files there). Anything else under `docs/` or `.claude/` (the
# example settings file and udev rule in `docs/user/examples/` are read
# by tests) is not documentation.
#
# Rule: a changed path under `crates/<crate>/` selects that crate and its
# reverse dependencies, except the crate's `Cargo.toml`: a manifest can
# turn on a feature of a shared dependency, and cargo unifies features
# across the workspace's test build, so it selects every test.
# Documentation outside `crates/` selects no test; a diff of documentation
# only runs no test. Any other path (configs, board files, `fw/`, `web/`,
# `scripts/`, `docs/user/examples/`, `Cargo.toml`, `Cargo.lock`, `.cargo/`,
# `.config/`) selects every test, because tests read such files at run
# time or they change the build. No change at all selects every test (the
# decision to run none is about documentation-only diffs).
#
# The sweep tier (`.config/sweep-tier.txt`, user decision 2026-12-19): a
# binary listed there runs, when the rule above selected crates, only if
# its own crate or one of its inputs (a crate, or a path prefix) changed.
# A table that cannot be read selects every test.
set -euo pipefail
cd "$(dirname "$0")/.."

from="${KISEKI_AFFECTED_REV:-heads(::@ & ::main)}"
to="${KISEKI_AFFECTED_TO:-@}"
mode=filter stdin=0
for arg in "$@"; do
    case "$arg" in
        --paths) mode=paths ;;
        --not-docs) mode=not-docs ;;
        --stdin) stdin=1 ;;
        *) echo "usage: scripts/affected-filter.sh [--paths | --not-docs] [--stdin]" >&2; exit 2 ;;
    esac
done

# is_doc type path: the side is documentation (the definition above).
is_doc() {
    case "$1" in
        file | absent) ;;
        *) return 1 ;;
    esac
    case "$2" in
        crates/*.txt | fw/*.txt | web/*.txt | data/*.txt | .config/*.txt) return 1 ;;
        *.md | *.txt) return 0 ;;
        *) return 1 ;;
    esac
}

# Every side of every entry: types[i], paths[i] (see the usage above).
types=()
paths=()
escaped=0
if [ "$stdin" = 1 ]; then
    while IFS=$'\t' read -r t p; do
        [ -n "$t" ] || continue
        [ "$t" != escaped ] || escaped=1
        types+=("$t")
        paths+=("$p")
    done
    from="(standard input)"
else
    # One line per changed entry: source path, target path (JSON-quoted, so
    # no name can split a line or a field), source type, target type (`:`
    # and the type, only `:` when that side is absent: `read` would merge
    # empty fields).
    entries="$(jj ${KISEKI_AFFECTED_TO:+--ignore-working-copy} diff --from "$from" --to "$to" -T 'source.path().display().escape_json() ++ "\t" ++ target.path().display().escape_json() ++ "\t:" ++ source.file_type() ++ "\t:" ++ target.file_type() ++ "\n"')" || {
        [ "$mode" = filter ] || { echo "affected: jj diff failed" >&2; exit 1; }
        echo "affected: jj diff failed; running every test" >&2
        exit 0
    }
    side() { # json-quoted path, type
        local q="$1" t="${2#:}"
        t="${t:-absent}"
        if [[ "$q" == *\\* ]]; then
            escaped=1
            types+=(escaped)
            paths+=("$q")
            return
        fi
        q="${q#\"}"
        q="${q%\"}"
        types+=("$t")
        paths+=("$q")
    }
    while IFS=$'\t' read -r src dst st dt; do
        [ -n "$src" ] || continue
        side "$src" "$st"
        [ "$dst" = "$src" ] && [ "$dt" = "$st" ] || side "$dst" "$dt"
    done <<<"$entries"
fi

case "$mode" in
    paths)
        for i in "${!paths[@]}"; do
            printf '%s\t%s\n' "${types[$i]}" "${paths[$i]}"
        done
        exit 0
        ;;
    not-docs)
        for i in "${!paths[@]}"; do
            if ! is_doc "${types[$i]}" "${paths[$i]}"; then
                case "${types[$i]}" in
                    file | absent) printf '%s\n' "${paths[$i]}" ;;
                    *) printf '%s (%s)\n' "${paths[$i]}" "${types[$i]}" ;;
                esac
            fi
        done
        exit 0
        ;;
esac

if [ "$escaped" = 1 ]; then
    echo "affected: a changed path has a character jj escapes; running every test" >&2
    exit 0
fi

if [ "${#paths[@]}" -eq 0 ]; then
    echo "affected: no change against $from; running every test" >&2
    exit 0
fi

crates=()
for i in "${!paths[@]}"; do
    p="${paths[$i]}"
    case "$p" in
        crates/*/Cargo.toml)
            echo "affected: $p: a crate's manifest can change the features of the whole workspace's build; running every test" >&2
            exit 0
            ;;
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
        *)
            if is_doc "${types[$i]}" "$p"; then
                continue
            fi
            echo "affected: $p is outside a single crate's directory and is not documentation; running every test" >&2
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

# The sweep tier: leave out each listed binary none of whose inputs changed.
table=.config/sweep-tier.txt
changed_input() { # package input...: one of them changed
    local i c p
    for i in "$@"; do
        case "$i" in
            */)
                for p in "${paths[@]}"; do
                    [[ "$p" != "$i"* ]] || return 0
                done
                ;;
            *)
                for c in "${crates[@]}"; do
                    [ "$c" != "$i" ] || return 0
                done
                ;;
        esac
    done
    return 1
}
left_out=() ran=() out=()
if [ -e "$table" ]; then
    rc=0
    lines="$(grep -v '^[[:space:]]*\(#\|$\)' "$table")" || rc=$?
    if [ "$rc" -gt 1 ]; then
        echo "affected: cannot read $table; running every test" >&2
        exit 0
    fi
    while read -r pkg bin inputs; do
        [ -n "$pkg" ] || continue
        if [ -z "$bin" ] || [[ ! "$pkg$bin" =~ ^[A-Za-z0-9_-]+$ ]]; then
            echo "affected: $table: a line without <package> <binary>, or with other characters in them: '$pkg $bin'; running every test" >&2
            exit 0
        fi
        # shellcheck disable=SC2086 # the inputs are words
        if changed_input "$pkg" $inputs; then
            ran+=("$pkg $bin")
        else
            left_out+=("$pkg $bin")
            out+=("(package(=$pkg) & binary(=$bin))")
        fi
    done <<<"$lines"
fi
if [ "${#ran[@]}" -gt 0 ]; then
    echo "affected: sweep tier: an input changed, so these run if selected: $(IFS=,; echo "${ran[*]}" | sed 's/,/, /g')" >&2
fi
if [ "${#out[@]}" -gt 0 ]; then
    echo "affected: sweep tier: none of their inputs changed, so these do not run: $(IFS=,; echo "${left_out[*]}" | sed 's/,/, /g')" >&2
    filter="($filter) & not ($(IFS='|'; echo "${out[*]}" | sed 's/|/ | /g'))"
fi
printf '%s\n' "$filter"
