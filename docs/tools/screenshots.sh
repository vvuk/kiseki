#!/bin/sh
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# Takes the screenshots of the user guide again, into docs/user/images/
# (docs/writing.md, "Screenshots"): the web interface (chapter 7), against
# a simulated printer (configs/printers/ender3-skr-mini-test-fixture.kdl)
# in the middle of a print of data/test-data/orca-exclude-object.gcode.
#
#   docs/tools/screenshots.sh
#
# Starts its own daemon on a private socket, data directory and port
# (KISEKI_SHOTS_PORT, default 18781; the daemon exits when it is in use),
# and stops it on exit, also on failure or Ctrl-C. Takes about a minute
# and a half, most of it waiting for the simulated heaters.
#
# Needs: the release builds of ks-printer and ks (cargo build --release
# --bin ks-printer --bin ks), the web app built (web/dist and
# web/node_modules: `npm ci && npm run build` in web/), Node 22, and a
# Chromium for playwright-core: $CHROMIUM, else Playwright's own download
# (web/README.md, "Chromium", also for the libraries it may lack).
# screenshots.mjs beside this script drives the browser.
set -eu

root="$(cd "$(dirname "$0")/../.." && pwd)"
out="$root/docs/user/images"
bin="$root/target/release"
config="$root/configs/printers/ender3-skr-mini-test-fixture.kdl"
gcode="$root/data/test-data/orca-exclude-object.gcode"
port="${KISEKI_SHOTS_PORT:-18781}"
# Simulated time runs at this many times real time: the heaters take
# about a minute, the print about 80 s.
pace=3

say() { printf 'screenshots: %s\n' "$*"; }
die() { say "$*" >&2; exit 1; }

for f in "$bin/ks-printer" "$bin/ks"; do
    [ -x "$f" ] || die "$f is missing: cargo build --release --bin ks-printer --bin ks"
done
[ -f "$root/web/dist/index.html" ] || die "web/dist is missing: (cd web && npm ci && npm run build)"
[ -d "$root/web/node_modules/playwright-core" ] || die "web/node_modules is missing: (cd web && npm ci)"

# A short path: a Unix socket's path is limited to about 100 bytes.
work="$(mktemp -d /tmp/kiseki-shots.XXXXXX)"
sock="$work/k.sock"
daemon=""
cleanup() {
    if [ -n "$daemon" ] && kill -0 "$daemon" 2> /dev/null; then
        # SIGTERM cancels the job and shuts the simulated machine down.
        kill "$daemon" 2> /dev/null || true
        i=0
        while kill -0 "$daemon" 2> /dev/null && [ $i -lt 50 ]; do sleep 0.2; i=$((i + 1)); done
        kill -9 "$daemon" 2> /dev/null || true
    fi
    rm -rf "$work"
}
trap cleanup EXIT
trap 'exit 130' INT TERM HUP

start=$(date +%s)
ks() { "$bin/ks" --socket "$sock" "$@"; }

say "starting a simulated printer on 127.0.0.1:$port"
mkdir -p "$work/data/files"
cp "$gcode" "$work/data/files/"
"$bin/ks-printer" serve --config "$config" --sim --sim-pace "$pace" \
    --socket "$sock" --listen "127.0.0.1:$port" --data "$work/data" \
    --static "$root/web/dist" > "$work/daemon.log" 2>&1 &
daemon=$!
i=0
until ks status > /dev/null 2>&1; do
    i=$((i + 1))
    [ $i -lt 100 ] || { cat "$work/daemon.log" >&2; die "the daemon did not come up"; }
    kill -0 "$daemon" 2> /dev/null || { cat "$work/daemon.log" >&2; die "the daemon exited"; }
    sleep 0.2
done

mkdir -p "$out"
say "the Calibrate tab, idle with X and Y homed"
ks enable > /dev/null
ks home x y > /dev/null
node "$root/docs/tools/screenshots.mjs" "http://127.0.0.1:$port/" "$out" idle

say "printing $(basename "$gcode")"
ks print "$(basename "$gcode")" --no-wait > /dev/null
# Wait until the heating is over and the print is under way (about 12 %).
i=0
while :; do
    pct=$(ks status | sed -n 's/^job .* running: \([0-9]*\)\..*/\1/p')
    [ -n "$pct" ] && [ "$pct" -ge 12 ] && break
    i=$((i + 1))
    [ $i -lt 150 ] || die "the print did not reach 12 % in 300 s"
    sleep 2
done

say "web pages"
node "$root/docs/tools/screenshots.mjs" "http://127.0.0.1:$port/" "$out" printing
ks status | grep -q 'running:' || die "the print ended before the last screenshot"

ls -l "$out"/*.png | awk '{ printf "  %7d  %s\n", $5, $NF }'
say "done in $(( $(date +%s) - start )) s"
