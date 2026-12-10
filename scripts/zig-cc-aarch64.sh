#!/bin/sh
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# Linker for the aarch64-unknown-linux-gnu target (.cargo/config.toml): zig
# through cargo-zigbuild, linking against glibc 2.31, so the binaries run on
# any printer host with glibc 2.31 or newer (Debian 11 and later). `cargo
# zigbuild` sets its own linker and does not use this; plain cargo commands that cannot go through zigbuild
# (`cargo nextest archive --target aarch64-unknown-linux-gnu`) do.
# docs/development.md "Developing for a printer host that cannot build".
exec cargo-zigbuild zig cc -- -g -fno-sanitize=all -target aarch64-linux-gnu.2.31 "$@"
