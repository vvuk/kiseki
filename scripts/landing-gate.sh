#!/bin/sh
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# The gate runner (docs/development.md "The gate runner"; `--help`).
exec python3 "$(dirname "$0")/landing_gate.py" "$@"
