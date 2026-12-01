#!/bin/sh
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# RUSTC_WRAPPER (fw/.cargo/config.toml): make the firmware image independent
# of where the tree and the cargo registry are on the build machine.
# Panic locations (`core::panic::Location`, one string per `unwrap`/index
# site) embed the path of the source file; without this the image size, and
# so the margin under the flash budget (fw/README.md "Size"), changes with
# the checkout path and the user's home. `trim-paths` would do it but is not
# stable. Usage: rustc-remap.sh <rustc | clippy-driver rustc> args...
root=$(cd "$(dirname "$0")/.." && pwd -P)
cargo_home=${CARGO_HOME:-$HOME/.cargo}
exec "$@" \
  "--remap-path-prefix=$root=/kiseki" \
  "--remap-path-prefix=$cargo_home=/cargo"
