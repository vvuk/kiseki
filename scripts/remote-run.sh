#!/bin/sh
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# Cargo runner for the aarch64-unknown-linux-gnu target (.cargo/config.toml):
# copies the binary cargo built to the printer host named by
# KISEKI_REMOTE_HOST and runs it there over ssh, with the arguments given,
# in ~/kiseki/current (the last deploy, scripts/deploy.sh) so relative config
# paths resolve as in the source tree.
#
#   KISEKI_REMOTE_HOST=printer-host cargo zigbuild run --release \
#       --target aarch64-unknown-linux-gnu.2.36 -p kiseki-device -- --help
#
# The binary goes to ~/kiseki/run/bin/ on the host (replaced on every run;
# ~/kiseki/run/web points at the deployed web app so the daemon finds it).
# Test binaries go the same way: `cargo test --target aarch64-unknown-linux-gnu`.
# docs/development.md "Developing for a printer host that cannot build".
set -eu

if [ -z "${KISEKI_REMOTE_HOST:-}" ]; then
    echo "remote-run: KISEKI_REMOTE_HOST is not set (the ssh host of the printer's computer)" >&2
    exit 2
fi
if [ $# -lt 1 ]; then
    echo "remote-run: usage: remote-run.sh BINARY [ARGS...] (cargo's runner)" >&2
    exit 2
fi
host=$KISEKI_REMOTE_HOST
bin=$1
shift
name=$(basename "$bin")

# Binaries not used for two days go (test binaries carry a hash in their
# names and would pile up on a small disk). The copy keeps no time stamp, so
# a binary's mtime is when it was last copied for a run.
ssh -o BatchMode=yes "$host" 'mkdir -p kiseki/run/bin && find kiseki/run/bin -type f -mtime +1 -delete && { [ -e kiseki/run/web ] || ln -sfn ../current/web kiseki/run/web; }'
rsync -p --chmod=u+x "$bin" "$host:kiseki/run/bin/$name"

# Quote every argument for the remote shell.
args=
for a in "$@"; do
    q=$(printf "%s" "$a" | sed "s/'/'\\\\''/g")
    args="$args '$q'"
done
cd_current='if ! cd kiseki/current 2>/dev/null; then echo "remote-run: no ~/kiseki/current (scripts/deploy.sh), running in ~/kiseki" >&2; cd kiseki; fi'

# With a terminal on stdin, the program gets one on the host (-t): the TUIs
# need it, and Ctrl-C or a dropped connection reaches the program through it
# (SIGINT, SIGHUP). Without one (cargo test, nextest, a script) there is no
# terminal on the host either, so nothing would stop the program when the
# connection goes: there it runs under a wrapper with stdin from /dev/null,
# which stops it (SIGTERM) when the connection's stdin closes, and this side
# keeps that stdin open until ssh is done (a FIFO nobody writes to). A local
# Ctrl-C ends this script, which closes it.
if [ -t 0 ]; then
    exec ssh -t "$host" "$cd_current; exec ~/kiseki/run/bin/$name$args"
fi
# (A background job's stdin is /dev/null unless redirected: fd 3 carries it.)
remote="$cd_current; exec 3<&0; ~/kiseki/run/bin/$name$args </dev/null 3<&- & p=\$!; { cat >/dev/null 2>&1; kill -TERM \$p 2>/dev/null; } <&3 >/dev/null 2>&1 & w=\$!; exec 3<&-; wait \$p; s=\$?; kill \$w 2>/dev/null; exit \$s"
dir=$(mktemp -d)
trap 'rm -rf "$dir"' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
trap 'exit 129' HUP
mkfifo "$dir/hold"
ssh -T "$host" "$remote" <"$dir/hold" &
pid=$!
exec 3>"$dir/hold"
set +e
wait "$pid"
s=$?
exec 3>&-
exit "$s"
