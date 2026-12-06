#!/bin/sh
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# Build the static HTML site of the Markdown guides into docs/_site/.
#
#   docs/build-html.sh [--out DIR] [--repo-url URL] [SET ...]
#
# SET: a directory under docs/ with a README.md and chapter files (default:
# user dev). Needs Node 22; the first run installs the pinned dependencies
# of docs/tools (the only step that uses the network). The result opens
# from the file system: docs/_site/index.html.
set -eu
tools="$(cd "$(dirname "$0")/tools" && pwd)"
if [ ! -d "$tools/node_modules" ] || [ "$tools/package-lock.json" -nt "$tools/node_modules/.package-lock.json" ]; then
    (cd "$tools" && npm ci --no-audit --no-fund)
fi
exec node "$tools/build.mjs" "$@"
