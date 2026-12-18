#!/bin/sh
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# Takes the screenshots of the touchscreen interface's chapter again, into
# docs/user/images/gui-*.png (docs/writing.md, "Screenshots"): ks-gui itself
# draws each one through its preview back end (--preview), from the state
# documents of the terminal interface's tests (crates/kiseki-tui/tests/
# fixtures/), and the script taps it through the preview's touch endpoint
# to reach each screen.
#
#   docs/tools/gui-screenshots.sh
#
# A small stand-in on a private socket answers the stop's connection with
# a greeting, so the stop's line is up as on a running printer; it does
# nothing else, and no tap here touches the stop. Uses ports from
# KISEKI_GUI_SHOTS_PORT (default 18791) up. Takes about half a minute.
#
# Needs: the release build of ks-gui (cargo build --release --bin ks-gui),
# curl and python3.
set -eu

root="$(cd "$(dirname "$0")/../.." && pwd)"
out="$root/docs/user/images"
gui="$root/target/release/ks-gui"
fixtures="$root/crates/kiseki-tui/tests/fixtures"
port="${KISEKI_GUI_SHOTS_PORT:-18791}"

say() { printf 'gui-screenshots: %s\n' "$*"; }
die() { say "$*" >&2; exit 1; }

[ -x "$gui" ] || die "$gui is missing: cargo build --release --bin ks-gui"
command -v curl > /dev/null || die "curl is missing"
command -v python3 > /dev/null || die "python3 is missing"

work="$(mktemp -d /tmp/kiseki-gui-shots.XXXXXX)"
sock="$work/k.sock"
stand_in=""
shown=""
cleanup() {
    for p in $shown $stand_in; do
        kill "$p" 2> /dev/null || true
    done
    rm -rf "$work"
}
trap cleanup EXIT
trap 'exit 130' INT TERM HUP

# The stand-in: greets each connection, then reads and drops what comes.
python3 -I - "$sock" << 'EOF' &
import socket, sys, threading
s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
s.bind(sys.argv[1])
s.listen(8)
hello = b'{"type":"hello","api":0,"daemon":"0","printer":"ender3","instance":"shots","methods":[]}\n'
def serve(c):
    try:
        c.sendall(hello)
        while c.recv(4096):
            pass
    except OSError:
        pass
while True:
    c, _ = s.accept()
    threading.Thread(target=serve, args=(c,), daemon=True).start()
EOF
stand_in=$!
i=0
while [ ! -S "$sock" ] && [ $i -lt 50 ]; do sleep 0.1; i=$((i + 1)); done
[ -S "$sock" ] || die "the stand-in did not start"

settings="$work/gui.kdl"
cat > "$settings" << 'EOF'
format-version 1
EOF

# start SIZE FIXTURE [FLAGS...]: ks-gui on the next port, its first frame
# drawn.
start() {
    size=$1
    fixture=$2
    shift 2
    port=$((port + 1))
    "$gui" --socket "$sock" --fixture "$fixtures/$fixture.json" \
        --preview "127.0.0.1:$port" --size "$size" --settings "$settings" \
        --backlight none --touch none "$@" 2> "$work/ks-gui.log" &
    shown=$!
    i=0
    until curl -fs -o /dev/null "http://127.0.0.1:$port/seq"; do
        i=$((i + 1))
        [ $i -lt 100 ] || die "ks-gui did not start: $(cat "$work/ks-gui.log")"
        sleep 0.1
    done
    # The stop's line comes up, the 500 ms waits pass.
    sleep 1
}

# tap X Y: a touch, down and up, at display pixels (X, Y).
tap() {
    for kind in down up; do
        curl -fs -o /dev/null -X POST -H 'X-Ks-Touch: 1' \
            "http://127.0.0.1:$port/touch?kind=$kind&x=$1&y=$2"
    done
    sleep 0.8
}

# shot NAME: the frame as it is now. A picture whose pixels have not
# changed is left as it is, so a rerun leaves the files as they were.
shot() {
    curl -fs -o "$work/shot.png" "http://127.0.0.1:$port/frame.png"
    if [ -f "$out/gui-$1.png" ] &&
        python3 -I "$root/docs/tools/same-pixels.py" "$work/shot.png" "$out/gui-$1.png"; then
        say "gui-$1.png: unchanged"
    else
        mv "$work/shot.png" "$out/gui-$1.png"
        say "gui-$1.png"
    fi
}

stop() {
    kill "$shown" 2> /dev/null || true
    wait "$shown" 2> /dev/null || true
    shown=""
}

mkdir -p "$out"

# The medium layout (800 x 480): the screens from the rail (not Files: a
# state document lists no files).
start 800x480 printing
shot medium-home
tap 38 307
shot medium-heat
stop

start 800x480 idle
tap 38 237
shot medium-move
tap 38 376
shot medium-calibrate
tap 38 445
shot medium-more
stop

# The halt banner with Recover's question.
start 800x480 halted
tap 690 100
shot medium-ask-recover
stop

# The other size classes.
start 480x272 printing
shot small-home
stop
start 1024x600 printing
shot large-home
stop
start 1920x360 printing
shot strip-home
stop
start 160x160 printing
shot glance-printing
stop
start 160x160 idle
shot glance-idle
stop

say "done"
