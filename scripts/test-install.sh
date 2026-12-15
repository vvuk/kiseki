#!/usr/bin/env bash
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# Runs scripts/install.sh end to end against small fake release packages
# served from a file:// directory, with HOME in a scratch directory and a
# fake systemctl. Needs curl, tar, setsid, python3. Systemd itself is not
# used; nothing outside the scratch directory is touched: HOME and every
# XDG variable are set here, to it.
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
work=$(mktemp -d)
trap 'kill $(cat "$work"/*.pid 2>/dev/null) 2>/dev/null || true; rm -rf "$work"' EXIT
export HOME=$work/home
export XDG_CONFIG_HOME=$HOME/.config XDG_DATA_HOME=$HOME/.local/share
export XDG_CACHE_HOME=$HOME/.cache XDG_STATE_HOME=$HOME/.local/state
export XDG_RUNTIME_DIR=$work/run
mkdir -p "$HOME" "$XDG_RUNTIME_DIR"
unset KISEKI_YES KISEKI_SERVICE KISEKI_FORCE KISEKI_DIR KISEKI_VERSION KISEKI_CONFIG KISEKI_DATA

case $(uname -s)-$(uname -m) in
Linux-x86_64) target=x86_64-unknown-linux-gnu.2.31 ;;
Linux-aarch64) target=aarch64-unknown-linux-gnu.2.31 ;;
*) echo "test-install: Linux x86_64 or aarch64 only"; exit 0 ;;
esac

# A fake systemctl: logs its arguments; "active" in $work/active says the
# service is running.
cat >"$work/systemctl" <<EOF
#!/bin/sh
echo "\$*" >>"$work/sd.log"
[ ! -e "$work/nobus" ] || exit 1
if [ "\$2" = is-active ]; then [ -e "$work/active" ] || exit 3; fi
exit 0
EOF
chmod +x "$work/systemctl"
export KISEKI_SYSTEMCTL=$work/systemctl
export KISEKI_BASE=file://$work/rel

# mkpkg TAG: a package with the real layout.
mkpkg() {
    local tag=$1 s=$work/stage-$1
    rm -rf "$s"
    mkdir -p "$s/kiseki/bin" "$s/kiseki/configs/printers" "$work/rel/$tag"
    printf '#!/bin/sh\necho %s\n' "$tag" >"$s/kiseki/bin/ks-printer"
    chmod +x "$s/kiseki/bin/ks-printer"
    mkdir -p "$s/kiseki/configs/machines"
    echo "shipped $tag" >"$s/kiseki/configs/printers/a.kdl"
    echo same >"$s/kiseki/configs/printers/same.kdl"
    echo "m $tag" >"$s/kiseki/configs/machines/m.kdl"
    echo fixed >"$s/kiseki/configs/machines/fixed.kdl"
    printf 'id       %s\ntarget   %s\n' "$tag" "$target" >"$s/kiseki/RELEASE"
    # The list as scripts/build-release-package.sh writes it (its own line).
    (
        pkg=$s/kiseki
        eval "$(grep 'CONFIGS.sha256' "$root/scripts/build-release-package.sh" | grep '^(cd')"
    )
    tar -C "$s" -czf "$work/rel/$tag/kiseki-$tag-$target.tar.gz" kiseki
}

fails=0
check() {
    if eval "$2"; then echo "ok   $1"; else
        echo "FAIL $1"; fails=$((fails + 1))
        sed 's/^/     out: /' "$work/out" | tail -n 8; tail -n 5 "$work/sd.log" | sed 's/^/     sd: /'
    fi
}
run() {
    # Never the real systemctl or the real home.
    [ -n "${KISEKI_SYSTEMCTL:-}" ] && [ "${HOME#"$work"/}" != "$HOME" ] || { echo "test-install: unsafe environment"; exit 1; }
    setsid -w bash "$root/scripts/install.sh" "$@" </dev/null >"$work/out" 2>&1
}
: >"$work/sd.log"

mkpkg v1
mkpkg v2

KISEKI_VERSION=v1 run
check "fresh install" '[ "$("$HOME/kiseki/bin/ks-printer")" = v1 ]'
check "no tty: no service" '[ ! -e "$HOME/.config/systemd/user/kiseki.service" ] && ! grep -q enable "$work/sd.log"'
check "no temp dir left" '[ -z "$(ls -A "$HOME" | grep install)" ]'

KISEKI_VERSION=v1 run
check "same version stops" 'grep -q already "$work/out" && [ -d "$HOME/kiseki" ]'

mkdir -p "$HOME/kiseki/builds/x" "$HOME/kiseki/fw/target"
echo b >"$HOME/kiseki/builds/x/img"
echo t >"$HOME/kiseki/fw/target/c"
echo mine >"$HOME/kiseki/configs/printers/own.kdl"
echo changed >"$HOME/kiseki/configs/printers/a.kdl"
KISEKI_VERSION=v2 KISEKI_SERVICE=yes run
check "upgrade" '[ "$("$HOME/kiseki/bin/ks-printer")" = v2 ] && [ "$("$HOME/kiseki.prev/bin/ks-printer")" = v1 ]'
check "upgrade keeps own config, not builds/ or fw/target (now in the data directory)" \
    '[ ! -e "$HOME/kiseki/builds" ] && [ ! -e "$HOME/kiseki/fw/target" ] && [ -f "$HOME/kiseki/configs/printers/own.kdl" ]'
check "an edited shipped config stays, the release's copy is beside it" \
    '[ "$(cat "$HOME/kiseki/configs/printers/a.kdl")" = changed ] && [ "$(cat "$HOME/kiseki/configs/printers/a.kdl.new")" = "shipped v2" ] && grep -q "a.kdl.new" "$work/out"'
check "an unedited shipped config takes the release's copy" '[ "$(cat "$HOME/kiseki/configs/machines/m.kdl")" = "m v2" ] && [ ! -e "$HOME/kiseki/configs/machines/m.kdl.new" ]'
unit=$HOME/.config/systemd/user/kiseki.service
check "unit written, enabled not started (no config)" \
    'grep -q "^ExecStart=$HOME/kiseki/bin/ks-printer serve" "$unit" && grep -q "^Environment=KISEKI_CONFIG=$HOME/.config/kiseki/printer.kdl$" "$unit" && grep -q "^Environment=KISEKI_DATA=$HOME/.local/share/kiseki$" "$unit" && grep -q "enable kiseki" "$work/sd.log" && ! grep -q -- "--now" "$work/sd.log"'

mkdir -p "$HOME/.config/kiseki"
touch "$HOME/.config/kiseki/printer.kdl"
: >"$work/sd.log"
KISEKI_VERSION=v1 KISEKI_FORCE=1 KISEKI_SERVICE=yes run
check "force reinstall, unit with a config starts" 'grep -q -- "enable --now" "$work/sd.log"'
KISEKI_VERSION=v1 KISEKI_FORCE=1 KISEKI_SERVICE=yes KISEKI_DATA=$HOME/kd run
check "the unit names the data directory of the installing shell" 'grep -q "^Environment=KISEKI_DATA=$HOME/kd$" "$unit"'

touch "$work/active"
: >"$work/sd.log"
KISEKI_VERSION=v2 run || true
check "running service, no tty: refused" 'grep -q "is running" "$work/out" && [ "$("$HOME/kiseki/bin/ks-printer")" = v1 ]'
KISEKI_VERSION=v2 KISEKI_YES=1 run
check "running service, yes: stopped, started again" \
    '[ "$("$HOME/kiseki/bin/ks-printer")" = v2 ] && grep -q "stop kiseki" "$work/sd.log" && grep -q -- "--now" "$work/sd.log"'
rm -f "$work/active"

echo foreign >"$unit"
KISEKI_VERSION=v1 KISEKI_FORCE=1 KISEKI_SERVICE=yes run
check "foreign unit left alone" '[ "$(cat "$unit")" = foreign ]'

# The user's edits of the shipped configs (finding: calibrations lost).
# v2 -> v3: m.kdl was edited by the user and also changed by v3; same.kdl
# was edited, the release kept it; a symlink and an old-list-less install.
rm -f "$unit"
mkpkg v3
echo "m changed in v3" >"$work/stage-v3/kiseki/configs/machines/m.kdl"
(cd "$work/stage-v3" && pkg=$PWD/kiseki && eval "$(grep 'CONFIGS.sha256' "$root/scripts/build-release-package.sh" | grep '^(cd')" &&
    tar -czf "$work/rel/v3/kiseki-v3-$target.tar.gz" kiseki)
KISEKI_VERSION=v1 KISEKI_FORCE=1 run
echo calibrated >"$HOME/kiseki/configs/machines/m.kdl"
echo calibrated >"$HOME/kiseki/configs/printers/same.kdl"
ln -s "$work/dotfile" "$HOME/kiseki/configs/machines/link.kdl"
echo fixed-edit >"$HOME/kiseki/configs/machines/fixed.kdl"
KISEKI_VERSION=v3 run
check "upgrade: user-edited file kept, release copy beside it" \
    '[ "$(cat "$HOME/kiseki/configs/machines/m.kdl")" = calibrated ] && [ "$(cat "$HOME/kiseki/configs/machines/m.kdl.new")" = "m changed in v3" ]'
check "upgrade: edited, release unchanged: no .new" '[ "$(cat "$HOME/kiseki/configs/printers/same.kdl")" = calibrated ] && [ ! -e "$HOME/kiseki/configs/printers/same.kdl.new" ]'
check "upgrade lists the .new files" 'grep -q "m.kdl.new" "$work/out" && ! grep -q "same.kdl.new" "$work/out"'
check "upgrade carries a symlink" '[ -L "$HOME/kiseki/configs/machines/link.kdl" ] && [ "$(readlink "$HOME/kiseki/configs/machines/link.kdl")" = "$work/dotfile" ]'
# An old install with no list: every differing file counts as edited.
rm "$HOME/kiseki/CONFIGS.sha256"
KISEKI_VERSION=v2 KISEKI_FORCE= run
check "no list in the old install: differing files are edited" \
    '[ "$(cat "$HOME/kiseki/configs/printers/a.kdl")" = changed ] && [ "$(cat "$HOME/kiseki/configs/printers/a.kdl.new")" = "shipped v2" ] && [ "$(cat "$HOME/kiseki/configs/machines/m.kdl")" = calibrated ]'

# An existing ~/kiseki.prev that is not ours blocks an upgrade, before
# anything is downloaded or stopped.
rm -rf "$HOME/kiseki.prev"
mkdir "$HOME/kiseki.prev"
echo notes >"$HOME/kiseki.prev/notes"
: >"$work/sd.log"
touch "$work/active"
KISEKI_VERSION=v3 KISEKI_FORCE=1 KISEKI_YES=1 run && ok=1 || ok=
check "foreign kiseki.prev: refused, nothing stopped, kept" \
    '[ -z "$ok" ] && [ "$(cat "$HOME/kiseki.prev/notes")" = notes ] && ! grep -q stop "$work/sd.log" && grep -q "not a Kiseki release" "$work/out"'
rm -f "$work/active"
rm -rf "$HOME/kiseki.prev"

KISEKI_VERSION=v3 run
# A failure after the service was stopped starts it again.
mkdir -p "$work/fakebin"
real_cp=$(command -v cp) real_mv=$(command -v mv)
printf '#!/bin/sh\n[ -z "$FAKE_CP_FAIL" ] || exit 1\nexec %s "$@"\n' "$real_cp" >"$work/fakebin/cp"
printf '#!/bin/sh\nfor a; do last=$a; done\nif [ "$last" = "$FAKE_MV_FAIL" ] && [ ! -e "$FAKE_MV_FAIL.once" ]; then touch "$FAKE_MV_FAIL.once"; exit 1; fi\nexec %s "$@"\n' "$real_mv" >"$work/fakebin/mv"
chmod +x "$work/fakebin/cp" "$work/fakebin/mv"
mkdir -p "$HOME/kiseki/marker/y"
touch "$work/active"
: >"$work/sd.log"
PATH=$work/fakebin:$PATH FAKE_CP_FAIL=1 KISEKI_VERSION=v2 KISEKI_YES=1 run && ok=1 || ok=
check "failed copy: service started again, said so, old tree intact" \
    '[ -z "$ok" ] && grep -q "^stop\|--user stop" "$work/sd.log" && grep -q -- "--user start" "$work/sd.log" && grep -q "failed" "$work/out" && [ "$("$HOME/kiseki/bin/ks-printer")" = v3 ]'
: >"$work/sd.log"
PATH=$work/fakebin:$PATH FAKE_MV_FAIL=$HOME/kiseki KISEKI_VERSION=v2 KISEKI_YES=1 run && ok=1 || ok=
check "failed swap: old tree restored, service started again" \
    '[ -z "$ok" ] && [ "$("$HOME/kiseki/bin/ks-printer")" = v3 ] && [ -d "$HOME/kiseki/marker/y" ] && grep -q -- "--user start" "$work/sd.log" && grep -q restored "$work/out"'
rm -f "$work/active" "$HOME/kiseki.once"
check "no temp dir left after the failures" '[ -z "$(ls -A "$HOME" | grep install)" ]'

# A ks-printer started by hand is noticed (a warning, nothing is killed).
mkdir -p "$work/hand/bin"
printf '#!/bin/sh\nsleep 60\n' >"$work/hand/bin/ks-printer"
chmod +x "$work/hand/bin/ks-printer"
setsid sh -c "echo \$\$ >'$work/hand.pid'; exec sh '$work/hand/bin/ks-printer' serve" </dev/null >/dev/null 2>&1 &
for _ in 1 2 3 4 5 6 7 8 9 10; do [ -s "$work/hand.pid" ] && break; sleep 0.1; done
KISEKI_VERSION=v2 run
check "a hand-started ks-printer serve is warned about" 'grep -q "this script did not stop" "$work/out"'
kill "$(cat "$work/hand.pid")" 2>/dev/null || true
rm -f "$work/hand.pid"

# No reachable user manager: no stop, no service steps, install goes on.
touch "$work/nobus"
KISEKI_VERSION=v3 KISEKI_SERVICE=yes run
check "no user bus: warned, install done, service steps skipped" \
    'grep -q "cannot talk to the systemd user manager" "$work/out" && [ "$("$HOME/kiseki/bin/ks-printer")" = v3 ] && [ ! -e "$unit" ]'
rm -f "$work/nobus"

# A real terminal: the answer is read from it (a pty from python).
ptyrun() { # ANSWER VERSION
    printf '%s\n' "$1" | KISEKI_VERSION=$2 python3 -I -c '
import os, pty, sys
sys.exit(os.waitstatus_to_exitcode(pty.spawn(["bash", sys.argv[1]])))' "$root/scripts/install.sh" >"$work/out" 2>&1
}
touch "$work/active"
: >"$work/sd.log"
ptyrun n v2 && ok=1 || ok=
check "tty, answer n: refused" '[ -z "$ok" ] && [ "$("$HOME/kiseki/bin/ks-printer")" = v3 ] && ! grep -q "stop kiseki" "$work/sd.log"'
ptyrun y v2 && ok=1 || ok=
check "tty, answer y: stopped, upgraded, started again" \
    '[ -n "$ok" ] && [ "$("$HOME/kiseki/bin/ks-printer")" = v2 ] && grep -q "stop kiseki" "$work/sd.log" && grep -q "start kiseki" "$work/sd.log"'
rm -f "$work/active"

# KISEKI_DIR spellings.
KISEKI_DIR=$HOME/dd// KISEKI_VERSION=v1 run
KISEKI_DIR=$HOME/dd// KISEKI_VERSION=v2 run
check "trailing slashes in KISEKI_DIR: install and upgrade" '[ "$("$HOME/dd/bin/ks-printer")" = v2 ] && [ -d "$HOME/dd.prev" ]'
KISEKI_DIR=$HOME/x/../y KISEKI_VERSION=v1 run && ok=1 || ok=
check "KISEKI_DIR with .. refused" '[ -z "$ok" ] && [ ! -e "$HOME/y" ]'
KISEKI_DIR=$HOME/'k$x' KISEKI_VERSION=v1 KISEKI_SERVICE=yes run && ok=1 || ok=
check "a \$ in KISEKI_DIR: no unit with it" '! grep -q "k\$x" "$unit" 2>/dev/null'

# Not glibc: the warning, not silence.
printf '#!/bin/sh\nexit 1\n' >"$work/fakebin/getconf"
chmod +x "$work/fakebin/getconf"
PATH=$work/fakebin:$PATH KISEKI_DIR=$work/musl KISEKI_VERSION=v1 run
check "no glibc: warning, install goes on" 'grep -q "not glibc" "$work/out" && [ -x "$work/musl/bin/ks-printer" ]'
rm "$work/fakebin/getconf"

# The latest release (through a fake curl that answers the redirect).
printf '#!/bin/sh\ncase "$*" in *url_effective*) echo https://github.com/vvuk/kiseki/releases/tag/v2; exit 0 ;; esac\nexec %s "$@"\n' "$(command -v curl)" >"$work/fakebin/curl"
chmod +x "$work/fakebin/curl"
PATH=$work/fakebin:$PATH KISEKI_DIR=$work/latest run
check "latest release found from the redirect" '[ "$("$work/latest/bin/ks-printer")" = v2 ]'
printf '#!/bin/sh\ncase "$*" in *url_effective*) echo https://github.com/vvuk/kiseki/releases; exit 0 ;; esac\nexec %s "$@"\n' "$(command -v curl)" >"$work/fakebin/curl"
PATH=$work/fakebin:$PATH KISEKI_DIR=$work/latest2 run && ok=1 || ok=
check "no release: says so" '[ -z "$ok" ] && grep -q "cannot find the latest release" "$work/out"'
rm "$work/fakebin/curl"

# wget instead of curl: a PATH without curl and a wget that reads file://.
mkdir -p "$work/nocurl"
for f in /usr/bin/* /bin/*; do
    case ${f##*/} in curl) ;; *) [ -e "$work/nocurl/${f##*/}" ] || ln -s "$f" "$work/nocurl/${f##*/}" ;; esac
done
rm -f "$work/nocurl/wget"
printf '#!/bin/sh\nout=; url=\nwhile [ $# -gt 0 ]; do case $1 in -O) out=$2; shift ;; -q) ;; *) url=$1 ;; esac; shift; done\ncp "${url#file://}" "$out"\n' >"$work/nocurl/wget"
chmod +x "$work/nocurl/wget"
PATH=$work/nocurl KISEKI_DIR=$work/viawget KISEKI_VERSION=v1 run
check "wget instead of curl" '[ "$("$work/viawget/bin/ks-printer")" = v1 ]'

# Refusals: each leaves its directory as it was.
mkdir -p "$work/d1/current" "$work/d2"
echo keep >"$work/d2/file"
KISEKI_DIR=$work/d1 KISEKI_VERSION=v1 run && ok=1 || ok=
check "deploy tree refused" '[ -z "$ok" ] && [ -d "$work/d1/current" ] && [ ! -e "$work/d1/bin" ]'
KISEKI_DIR=$work/d2 KISEKI_VERSION=v1 run && ok=1 || ok=
check "foreign directory refused" '[ -z "$ok" ] && [ "$(cat "$work/d2/file")" = keep ]'

# Bad packages.
bad() { # NAME: the tarball in $work/rel/bad/ is already made
    KISEKI_DIR=$work/b-$1 KISEKI_VERSION=bad run && ok=1 || ok=
    check "bad package: $1" '[ -z "$ok" ] && [ ! -e "$work/b-$1" ]'
}
mkdir -p "$work/rel/bad" "$work/e/other"
echo x >"$work/e/other/f"
tar -C "$work/e" -czf "$work/rel/bad/kiseki-bad-$target.tar.gz" other
bad outside
tar -C "$work/e" -czf "$work/rel/bad/kiseki-bad-$target.tar.gz" --transform 's,^other,kiseki/../x,' other
bad dotdot
tar -C "$work/e" -czf "$work/rel/bad/kiseki-bad-$target.tar.gz" -P --transform "s,^other,$work/abs," other
bad absolute
echo junk >"$work/rel/bad/kiseki-bad-$target.tar.gz"
bad garbage
mkpkg wrong
sed -i 's/^id .*/id       other/' "$work/stage-wrong/kiseki/RELEASE"
tar -C "$work/stage-wrong" -czf "$work/rel/bad/kiseki-bad-$target.tar.gz" kiseki
bad "RELEASE id mismatch"
KISEKI_DIR=$work/b-missing KISEKI_VERSION=nope run && ok=1 || ok=
check "missing download" '[ -z "$ok" ] && [ ! -e "$work/b-missing" ]'

# Package members that are links: tar must not write through them.
mkdir -p "$work/victim" "$work/lk/kiseki"
ln -s "$work/victim" "$work/lk/kiseki/l"
mkdir -p "$work/lk2/kiseki/l"
echo pwn >"$work/lk2/kiseki/l/pwn"
mkdir -p "$work/rel/bad"
tar -C "$work/lk" -cf "$work/lk.tar" kiseki
tar -C "$work/lk2" -rf "$work/lk.tar" kiseki/l/pwn
gzip -c "$work/lk.tar" >"$work/rel/bad/kiseki-bad-$target.tar.gz"
bad "symlink member then a file through it"
check "nothing written through the package symlink" '[ -z "$(ls -A "$work/victim")" ]'

run --help
check "--help" 'grep -q KISEKI_VERSION "$work/out"'

[ "$fails" = 0 ] || { echo "test-install: $fails failed"; exit 1; }
echo "test-install: all passed"
