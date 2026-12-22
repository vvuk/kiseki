#!/usr/bin/env bash
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# Web front end (Node 22): only when `web/`, the telemetry format or
# `kiseki-api` changed.
#
# Usage: scripts/check-web.sh [lint|tests]
#   (none)  both, in that order
#   lint    file names that clash when case is ignored, `npm ci`, then the
#           static checks (svelte-check, eslint). The landing
#           gate runs every part's static checks first
#   tests   the tests and the build, on the `node_modules` the lint stage
#           installed (`npm ci` first when there is none)
set -euo pipefail
source "$(dirname "$0")/checks-lib.sh"

lint=1 tests=1
case "${1:-}" in
    "") ;;
    lint) tests=0 ;;
    tests) lint=0 ;;
    *) echo "usage: $0 [lint|tests]" >&2; exit 2 ;;
esac
[ "$#" -le 1 ] || { echo "usage: $0 [lint|tests]" >&2; exit 2; }

cd "$ROOT/web"
if [ "$lint" = 1 ]; then
    # macOS ignores case: `./a.svelte` (meant for `a.svelte.ts`) would load
    # `A.svelte`. No two names may match without case and `.ts`/`.js`
    # (directories keep a `/`: `routes.ts` beside `routes/` is fine).
    clash=$(find . \( -name node_modules -o -name dist \) -prune -o \
        -type d -exec printf '%s/\n' {} + -o -print |
        sed 's/\.[tj]s$//' | tr '[:upper:]' '[:lower:]' | sort | uniq -d)
    [ -z "$clash" ] || { printf 'web/: names that clash on macOS:\n%s\n' "$clash" >&2; exit 1; }
    step npm ci
    step npm run check
    step npm run lint
fi
if [ "$tests" = 1 ]; then
    [ "$lint" = 1 ] || [ -d node_modules ] || step npm ci
    step npm test
    step npm run build
    # Both pages are built: the printer page and Setup (`/setup/`).
    step test -f dist/index.html -a -f dist/setup/index.html
fi
if [ "$lint" = 0 ]; then
    finish tests
elif [ "$tests" = 0 ]; then
    finish lint
else
    finish
fi
