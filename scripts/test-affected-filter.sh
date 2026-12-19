#!/usr/bin/env bash
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# The checks of scripts/affected-filter.sh: which tests a changed path
# selects, and what `docs-land` refuses. Each case feeds the sides of a
# synthetic diff (`<type><TAB><path>` lines) through `--stdin`, so no jj
# history is needed; the crates and the sweep table are the repository's.
# check-host.sh runs it first (about a second).
#
# Usage: scripts/test-affected-filter.sh
set -euo pipefail
cd "$(dirname "$0")/.."

F=scripts/affected-filter.sh
failures=0
# sides "type path" ... as the filter's input lines.
sides() {
    local s
    for s in "$@"; do printf '%s\t%s\n' "${s%% *}" "${s#* }"; done
}
# expect WANT SIDE...: the filter prints WANT (`every`: nothing, `none`, or
# a glob the filter must match).
expect() {
    local want="$1" got
    shift
    got="$(sides "$@" | "$F" --stdin 2>/dev/null)" || got="(exit $?)"
    case "$want" in
        every) [ -z "$got" ] && return ;;
        *) [[ "$got" == $want ]] && return ;;
    esac
    echo "FAIL: $* -> '$got', want '$want'" >&2
    failures=$((failures + 1))
}
# not_docs WANT SIDE...: `--not-docs` lists exactly WANT (lines joined by `;`).
not_docs() {
    local want="$1" got
    shift
    got="$(sides "$@" | "$F" --not-docs --stdin | paste -sd ';')" || got="(exit $?)"
    [ "$got" = "$want" ] && return
    echo "FAIL: --not-docs $* -> '$got', want '$want'" >&2
    failures=$((failures + 1))
}

# A crate's sources select it and its dependents.
expect 'rdeps(=kiseki-gui)' "file crates/kiseki-gui/src/lib.rs"
expect 'rdeps(=kiseki-api)' "file crates/kiseki-api/src/lib.rs"
expect 'rdeps(=kiseki-kdl) | rdeps(=kiseki-printer)' \
    "file crates/kiseki-kdl/src/lib.rs" "file crates/kiseki-printer/src/lib.rs"
# A crate's documentation selects the crate (doc-tests may include it).
expect 'rdeps(=kiseki-time)' "file crates/kiseki-time/README.md"
# The sweep tier: a change none of the sweeps' inputs has leaves them out;
# a change of one of their path inputs keeps them.
expect '(rdeps(=kiseki-machine)) & not (*binary(=screens)*)' "file crates/kiseki-machine/src/lib.rs"
expect 'rdeps(=kiseki-tui)' "file crates/kiseki-tui/tests/fixtures/idle.json"
expect '(rdeps(=kiseki-tui)) & not (*binary(=stop)*)' "file crates/kiseki-tui/src/lib.rs"
# A crate's manifest can turn on features of shared dependencies, which
# cargo unifies across the workspace: every test.
expect every "file crates/kiseki-device/Cargo.toml"
expect every "file crates/kiseki-gui/src/lib.rs" "file crates/kiseki-gui/Cargo.toml"
# A crate directory with no package (deleted or moved): every test.
expect every "absent crates/kiseki-nosuch/src/lib.rs"
# Outside crates/: anything not documentation selects every test.
expect every "file Cargo.lock"
expect every "file Cargo.toml"
expect every "file configs/printers/x.kdl"
expect every "file scripts/check-host.sh"
expect every "file .config/nextest.toml"
expect every "file .config/sweep-tier.txt"
expect every "file docs/user/examples/gui.kdl"
expect every "file docs/user/examples/60-kiseki-rp2040.rules"
expect every "file docs/x/build.rs"
expect every "file .claude/settings.json"
expect every "file data/test-data/notes.txt"
expect every "symlink docs/a.md"
expect every 'escaped "docs/a\tb.md"'
expect every "file docs/dev/README.md" "file docs/user/examples/gui.kdl"
# Documentation only: no test.
expect none "file docs/dev/README.md"
expect none "absent docs/old.md" "file .claude/agents/fixer.md" "file NOTES.txt"
# Documentation next to a crate's change: that crate.
expect 'rdeps(=kiseki-gui)' "file docs/dev/README.md" "file crates/kiseki-gui/src/view.rs"
# No change at all: every test.
expect every

# docs-land refuses exactly what the selection does not count as documentation.
not_docs "" "file docs/dev/README.md" "absent docs/old.md" "file NOTES.txt" "file crates/x/README.md"
not_docs "docs/user/examples/gui.kdl;.config/sweep-tier.txt;crates/x/notes.txt;docs/a.md (symlink)" \
    "file docs/user/examples/gui.kdl" "file .config/sweep-tier.txt" "file crates/x/notes.txt" "symlink docs/a.md"

if [ "$failures" -gt 0 ]; then
    echo "test-affected-filter: $failures failed" >&2
    exit 1
fi
echo "test-affected-filter: all passed" >&2
