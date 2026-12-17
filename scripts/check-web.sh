#!/usr/bin/env bash
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# Web front end (Node 22): only when `web/`, the telemetry format or
# `kiseki-api` changed.
#
# Usage: scripts/check-web.sh
set -euo pipefail
source "$(dirname "$0")/checks-lib.sh"

cd "$ROOT/web"
step npm ci
step npm run check
step npm run lint
step npm test
step npm run build
# Both pages are built: the printer page and Setup (`/setup/`).
step test -f dist/index.html -a -f dist/setup/index.html
finish
