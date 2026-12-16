#!/usr/bin/env bash
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# Runs scripts/install.sh end to end against small fake release packages
# served from a file:// directory, with HOME in a scratch directory and a
# fake systemctl and a fake rustup. Needs curl, tar, setsid, python3.
# Systemd and Rust themselves are not used; nothing outside the scratch
# directory is touched: HOME, every XDG variable, CARGO_HOME and
# RUSTUP_HOME are set here, to it, and no network is used.
set -euo pipefail

root=$(cd "$(dirname "$0")/.." && pwd)
work=$(mktemp -d)
trap 'kill $(cat "$work"/*.pid 2>/dev/null) 2>/dev/null || true; rm -rf "$work"' EXIT
export HOME=$work/home
export XDG_CONFIG_HOME=$HOME/.config XDG_DATA_HOME=$HOME/.local/share
export XDG_CACHE_HOME=$HOME/.cache XDG_STATE_HOME=$HOME/.local/state
export XDG_RUNTIME_DIR=$work/run
mkdir -p "$HOME" "$XDG_RUNTIME_DIR"
unset KISEKI_YES KISEKI_SERVICE KISEKI_FORCE KISEKI_DIR KISEKI_VERSION KISEKI_CONFIG KISEKI_DATA KISEKI_RUST
unset KISEKI_NO_MODIFY_PATH ZDOTDIR RUSTUP_TOOLCHAIN
export SHELL=/bin/bash
export CARGO_HOME=$HOME/.cargo RUSTUP_HOME=$HOME/.rustup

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

# A fake rustup (and cc) first on PATH: the state is in $work/rust
# (active: the toolchain cargo would use, empty for none; version: its
# Rust, empty when it is not installed; targets, components); every call
# is logged to $work/rust.log (`show active-toolchain` with its working
# directory); "fail" there makes `target add` fail. By default everything
# a firmware build needs is there, on stable.
mkdir -p "$work/rustbin" "$work/rust"
cat >"$work/rustup" <<EOF
#!/bin/sh
s=$work/rust
a=\$(cat "\$s/active" 2>/dev/null)
case "\$1 \$2" in
"show active-toolchain") echo "rustup \$* in \$(pwd)" >>"$work/rust.log" ;;
*) echo "rustup \$*" >>"$work/rust.log" ;;
esac
case "\$1 \$2" in
"show active-toolchain")
    [ -n "\$a" ] || { echo "error: no active toolchain" >&2; exit 1; }
    [ -s "\$s/version" ] || { echo "error: override toolchain '\$a' is not installed: the RUSTUP_TOOLCHAIN environment variable specifies an uninstalled toolchain" >&2; exit 1; }
    echo "\$a (default)"; exit 0 ;;
"toolchain list") [ -s "\$s/version" ] && echo "\$a (active, default)"; exit 0 ;;
"run \$a") echo "rustc \$(cat "\$s/version") (fake)"; exit 0 ;;
"target list") cat "\$s/targets" 2>/dev/null; exit 0 ;;
"component list") cat "\$s/components" 2>/dev/null; exit 0 ;;
"target add") [ ! -e "\$s/fail" ] || exit 1; shift 4; for t; do echo "\$t" >>"\$s/targets"; done; exit 0 ;;
"component add") echo llvm-tools-x86_64-unknown-linux-gnu >>"\$s/components"; exit 0 ;;
"update \$a" | "toolchain install") echo 1.96.0 >"\$s/version"; exit 0 ;;
"default stable") echo stable-x86_64-unknown-linux-gnu >"\$s/active"; echo 1.96.0 >"\$s/version"; exit 0 ;;
esac
exit 2
EOF
chmod +x "$work/rustup"
cp "$work/rustup" "$work/rustbin/rustup"
printf '#!/bin/sh\nexit 0\n' >"$work/rustbin/cc"
chmod +x "$work/rustbin/cc"
STABLE=stable-x86_64-unknown-linux-gnu
rust_all() {
    echo "$STABLE" >"$work/rust/active"
    echo 1.95.0 >"$work/rust/version"
    printf '%s\n' thumbv6m-none-eabi thumbv7em-none-eabihf thumbv7m-none-eabi x86_64-unknown-linux-gnu >"$work/rust/targets"
    echo llvm-tools-x86_64-unknown-linux-gnu >"$work/rust/components"
    rm -f "$work/rust/fail"
    : >"$work/rust.log"
}
rust_all
export PATH=$work/rustbin:$PATH

# mkpkg TAG: a package with the real layout.
mkpkg() {
    local tag=$1 s=$work/stage-$1
    rm -rf "$s"
    mkdir -p "$s/kiseki/bin" "$s/kiseki/configs/printers" "$s/kiseki/fw" "$work/rel/$tag"
    : >"$s/kiseki/fw/Cargo.toml"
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
cfg=$HOME/.config/kiseki/printer.kdl
check "fresh install" '[ "$("$HOME/kiseki/bin/ks-printer")" = v1 ]'
check "no tty: no service" '[ ! -e "$HOME/.config/systemd/user/kiseki.service" ] && ! grep -q enable "$work/sd.log"'
check "an empty printer config is created, and said so" \
    'grep -qx "format-version 1" "$cfg" && grep -q "^// include \"printers/<name>.kdl\"" "$cfg" && grep -q "$HOME/kiseki/configs/printers" "$cfg" && grep -q "created an empty printer config, $cfg" "$work/out"'
check "Rust all there: no question, no note" '! grep -q "firmware build" "$work/out" && grep -q "show active-toolchain" "$work/rust.log" && ! grep -q " add \| install \|update stable" "$work/rust.log"'
check "Rust: the toolchain is the one cargo resolves in the package's fw/" 'grep -qx "rustup show active-toolchain in $HOME/kiseki/fw" "$work/rust.log" && grep -q "run $STABLE rustc" "$work/rust.log"'
check "no profile at all: ~/.profile created with the PATH line, said so" \
    '[ "$(grep -c "kiseki-install" "$HOME/.profile")" = 1 ] && grep -q "$HOME/kiseki/bin" "$HOME/.profile" && [ ! -e "$HOME/.bashrc" ] && [ ! -e "$HOME/.zshenv" ] && grep -q "put $HOME/kiseki/bin on PATH in: $HOME/.profile; open a new shell" "$work/out"'
check "the PATH line guards itself: sourced twice, PATH has it once" \
    '[ "$(env -i HOME="$HOME" PATH=/usr/bin:/bin sh -c ". \"\$HOME/.profile\"; . \"\$HOME/.profile\"; echo \"\$PATH\"" | tr : "\n" | grep -cx "$HOME/kiseki/bin")" = 1 ]'
cp "$HOME/.profile" "$work/profile.1"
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
check "unit written, no --board-dir, enabled not started (the config is still the empty one)" \
    'grep -qx "ExecStart=$HOME/kiseki/bin/ks-printer serve" "$unit" && grep -q "^Environment=KISEKI_CONFIG=$HOME/.config/kiseki/printer.kdl$" "$unit" && grep -q "^Environment=KISEKI_DATA=$HOME/.local/share/kiseki$" "$unit" && grep -q "enable kiseki" "$work/sd.log" && ! grep -q -- "--now" "$work/sd.log" && grep -q "has no printer in it yet" "$work/out" && grep -q "not started: the printer config is empty" "$work/out" && ! grep -q "kept the existing systemd unit" "$work/out"'
check "an upgrade in the same directory leaves the profile as it was, says nothing about it" \
    'cmp -s "$HOME/.profile" "$work/profile.1" && ! grep -q "on PATH in" "$work/out"'

# The empty config is decided by content: a stub from another KISEKI_DIR,
# one with edited comments, a bare format-version all count; a printer
# in it does not.
cp "$cfg" "$work/stub.kdl"
for c in other-dir edited bare; do
    case $c in
    other-dir) sed "s|$HOME/kiseki|$HOME/elsewhere|g" "$work/stub.kdl" >"$cfg" ;;
    edited) sed 's|^// The Kiseki|//   my notes: the Kiseki|; s|^// include|//include|' "$work/stub.kdl" >"$cfg" ;;
    bare) printf 'format-version 1 // mine\n\n' >"$cfg" ;;
    esac
    : >"$work/sd.log"
    KISEKI_VERSION=v1 KISEKI_FORCE=1 KISEKI_SERVICE=yes run
    check "empty config ($c): enabled, not started" 'grep -q "enable kiseki" "$work/sd.log" && ! grep -q -- "--now" "$work/sd.log" && grep -q "has no printer in it yet" "$work/out"'
done

# An existing unit is never rewritten (an old one with the flag, here):
# kept, said once, and enabled and started with a config.
sed -i 's|^ExecStart=.*|& --board-dir '"$HOME"'/kiseki/configs/boards|' "$unit"
cp "$unit" "$work/unit.old"
printf 'format-version 1\ninclude "printers/a.kdl"\n' >"$cfg"
: >"$work/sd.log"
KISEKI_VERSION=v1 KISEKI_FORCE=1 KISEKI_SERVICE=yes run
check "KISEKI_SERVICE=yes, a unit exists: kept as it is, enabled and started" \
    'cmp -s "$unit" "$work/unit.old" && grep -q -- "enable --now" "$work/sd.log" && [ "$(grep -c "kept the existing systemd unit" "$work/out")" = 1 ]'
check "the user's config is left alone" '[ "$(cat "$cfg")" = "$(printf "format-version 1\ninclude \"printers/a.kdl\"")" ] && ! grep -q "empty printer config\|no printer in it" "$work/out"'
: >"$work/sd.log"
KISEKI_VERSION=v2 run
check "an upgrade keeps the existing unit, says so, asks nothing" \
    'cmp -s "$unit" "$work/unit.old" && grep -q "kept the existing systemd unit" "$work/out" && ! grep -q "enable\|daemon-reload" "$work/sd.log"'
rm "$unit"
KISEKI_VERSION=v1 KISEKI_FORCE=1 KISEKI_SERVICE=yes KISEKI_DATA=$HOME/kd run
check "the unit names the data directory of the installing shell" 'grep -q "^Environment=KISEKI_DATA=$HOME/kd$" "$unit" && grep -q "An upgrade leaves this file" "$unit"'

touch "$work/active"
: >"$work/sd.log"
KISEKI_VERSION=v2 run || true
check "running service, no tty: refused" 'grep -q "is running" "$work/out" && [ "$("$HOME/kiseki/bin/ks-printer")" = v1 ]'
KISEKI_VERSION=v2 KISEKI_YES=1 run
check "running service, yes: stopped, started again, the unit kept" \
    '[ "$("$HOME/kiseki/bin/ks-printer")" = v2 ] && grep -q "stop kiseki" "$work/sd.log" && grep -q -- "--user start kiseki" "$work/sd.log" && ! grep -q "daemon-reload" "$work/sd.log" && grep -q "service started again" "$work/out"'
rm -f "$work/active"

echo foreign >"$unit"
KISEKI_VERSION=v1 KISEKI_FORCE=1 KISEKI_SERVICE=yes run
check "foreign unit left alone" '[ "$(cat "$unit")" = foreign ]'
mv "$unit" "$work/unit.target"
ln -s "$work/unit.target" "$unit"
KISEKI_VERSION=v2 KISEKI_SERVICE=yes run
check "a symlinked unit is left alone" '[ "$(readlink "$unit")" = "$work/unit.target" ] && [ "$(cat "$work/unit.target")" = foreign ]'
rm -f "$unit"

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

# No reachable user manager: no stop, no service steps, install goes on;
# the empty config is still written.
touch "$work/nobus"
mv "$cfg" "$work/cfg.saved"
KISEKI_VERSION=v3 KISEKI_SERVICE=yes run
check "no user bus: warned, install done, service steps skipped" \
    'grep -q "cannot talk to the systemd user manager" "$work/out" && [ "$("$HOME/kiseki/bin/ks-printer")" = v3 ] && [ ! -e "$unit" ]'
check "no user bus: the empty config is created all the same" 'grep -qx "format-version 1" "$cfg" && grep -q "created an empty printer config" "$work/out"'
rm -f "$work/nobus"
# A symlink there (dangling or not) is never touched.
rm -f "$cfg"
ln -s "$work/elsewhere.kdl" "$cfg"
KISEKI_VERSION=v3 KISEKI_FORCE=1 run
check "a symlinked config is left alone" '[ "$(readlink "$cfg")" = "$work/elsewhere.kdl" ] && [ ! -e "$work/elsewhere.kdl" ] && ! grep -q "empty printer config" "$work/out"'
rm -f "$cfg"
mv "$work/cfg.saved" "$cfg"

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
check "--help" 'grep -q KISEKI_VERSION "$work/out" && grep -q KISEKI_RUST "$work/out"'
KISEKI_RUST=maybe KISEKI_DIR=$work/rbad KISEKI_VERSION=v1 run && ok=1 || ok=
check "KISEKI_RUST other than yes or no: refused before anything" '[ -z "$ok" ] && [ ! -e "$work/rbad" ] && grep -q "KISEKI_RUST is yes or no" "$work/out"'

# The Rust step: what a firmware build needs, offered last.
rust_all
sed -i '/thumbv7m-none-eabi/d' "$work/rust/targets"
KISEKI_DIR=$work/r1 KISEKI_VERSION=v1 run
check "Rust: a target missing, no tty: said, the note, nothing installed, exit 0" \
    'grep -q "needs: the targets thumbv7m-none-eabi (for $STABLE, the toolchain ks-fw builds with)$" "$work/out" && [ "$(grep -c "this is optional" "$work/out")" = 1 ] && grep -q "Building on another machine" "$work/out" && ! grep -q "add" "$work/rust.log" && [ -x "$work/r1/bin/ks-printer" ]'
KISEKI_RUST=no KISEKI_DIR=$work/r2 KISEKI_VERSION=v1 run
check "Rust: KISEKI_RUST=no: the note once, nothing installed" '[ "$(grep -c "this is optional" "$work/out")" = 1 ] && ! grep -q "add" "$work/rust.log"'
KISEKI_RUST=yes KISEKI_DIR=$work/r3 KISEKI_VERSION=v1 run
check "Rust: yes: only the missing target added" \
    'grep -qx "rustup target add --toolchain $STABLE thumbv7m-none-eabi" "$work/rust.log" && ! grep -q "component add\|update\|toolchain install" "$work/rust.log" && grep -q "Rust for firmware builds is installed (toolchain $STABLE)" "$work/out" && ! grep -q "not on PATH" "$work/out"'
rust_all
echo 1.90.0 >"$work/rust/version"
sed -i '/llvm-tools/d' "$work/rust/components"
KISEKI_YES=1 KISEKI_DIR=$work/r4 KISEKI_VERSION=v1 run
check "Rust: KISEKI_YES=1, stable too old: updated (said so), llvm-tools added, no target" \
    'grep -q "the toolchain $STABLE is Rust 1.90.0, older than 1.95: running rustup update $STABLE" "$work/out" && grep -qx "rustup update $STABLE" "$work/rust.log" && grep -qx "rustup component add --toolchain $STABLE llvm-tools" "$work/rust.log" && ! grep -q "target add" "$work/rust.log"'
rust_all
sed -i '/thumbv6m/d' "$work/rust/targets"
touch "$work/rust/fail"
KISEKI_RUST=yes KISEKI_DIR=$work/r5 KISEKI_VERSION=v1 run && ok=1 || ok=
check "Rust: a failed rustup is not a failed install: the commands by hand, exit 0" \
    '[ -n "$ok" ] && grep -q "rustup target add failed; Kiseki itself is installed" "$work/out" && grep -q "rustup target add --toolchain $STABLE thumbv6m-none-eabi thumbv7em-none-eabihf thumbv7m-none-eabi" "$work/out" && [ -x "$work/r5/bin/ks-printer" ]'
rm -f "$work/rust/fail"

# The toolchain ks-fw builds with is not stable.
rust_all
echo nightly-x86_64-unknown-linux-gnu >"$work/rust/active"
echo 1.97.0 >"$work/rust/version"
sed -i '/thumbv7em/d' "$work/rust/targets"
KISEKI_RUST=yes KISEKI_DIR=$work/r5n KISEKI_VERSION=v1 run
check "Rust: a recent nightly is the active toolchain: the target added to it, named" \
    'grep -qx "rustup target add --toolchain nightly-x86_64-unknown-linux-gnu thumbv7em-none-eabihf" "$work/rust.log" && grep -q "for nightly-x86_64-unknown-linux-gnu, the toolchain ks-fw builds with" "$work/out"'
rust_all
echo 1.85.0-x86_64-unknown-linux-gnu >"$work/rust/active"
echo 1.85.0 >"$work/rust/version"
KISEKI_RUST=yes KISEKI_DIR=$work/r5p KISEKI_VERSION=v1 run && ok=1 || ok=
check "Rust: a pinned toolchain older than 1.95: said, with the commands, nothing installed, exit 0" \
    '[ -n "$ok" ] && grep -q "builds with the Rust toolchain 1.85.0-x86_64-unknown-linux-gnu .*Rust 1.85.0, older than 1.95: switch to stable (rustup default stable" "$work/out" && grep -q "rustup target add --toolchain stable thumbv6m" "$work/out" && ! grep -q "update\| add \|default" "$work/rust.log"'
rust_all
: >"$work/rust/active"
KISEKI_RUST=yes KISEKI_DIR=$work/r5d KISEKI_VERSION=v1 run
check "Rust: rustup with no active toolchain: rustup default stable, then the rest on it" \
    'grep -q "installing for firmware builds: Rust 1.95 or newer (stable), the targets" "$work/out" && grep -qx "rustup default stable" "$work/rust.log" && grep -qx "rustup target add --toolchain $STABLE thumbv6m-none-eabi thumbv7em-none-eabihf thumbv7m-none-eabi" "$work/rust.log"'
rust_all
echo beta-x86_64-unknown-linux-gnu >"$work/rust/active"
: >"$work/rust/version"
KISEKI_RUST=yes KISEKI_DIR=$work/r5m KISEKI_VERSION=v1 run
check "Rust: the active toolchain is named but not installed: installed" \
    'grep -q "the Rust toolchain beta-x86_64-unknown-linux-gnu (not installed)" "$work/out" && grep -qx "rustup toolchain install beta-x86_64-unknown-linux-gnu" "$work/rust.log" && grep -q "target add --toolchain beta-x86_64-unknown-linux-gnu" "$work/rust.log"'

# No rustup at all: a PATH without rustup, cargo, rustc or cc, and a curl
# that serves a fake rustup installer for https://sh.rustup.rs.
mkdir -p "$work/norust" "$work/rustnet"
for f in /usr/bin/* /bin/*; do
    case ${f##*/} in rustup | cargo | rustc | cc | gcc | curl) ;; *) [ -e "$work/norust/${f##*/}" ] || ln -s "$f" "$work/norust/${f##*/}" ;; esac
done
cat >"$work/rustnet/curl" <<EOF
#!/bin/sh
for a; do last=\$a; done
case \$last in
https://sh.rustup.rs) echo "curl \$*" >>"$work/rust.log"; o=; while [ \$# -gt 0 ]; do [ "\$1" != -o ] || o=\$2; shift; done; cp "$work/rustup-init.sh" "\$o" ;;
*) exec "$(command -v curl)" "\$@" ;;
esac
EOF
cat >"$work/rustup-init.sh" <<EOF
echo "rustup-init \$*" >>"$work/rust.log"
mkdir -p "\$CARGO_HOME/bin"
cp "$work/rustup" "\$CARGO_HOME/bin/rustup"
printf '#!/bin/sh\\nexit 0\\n' >"\$CARGO_HOME/bin/cargo"
chmod +x "\$CARGO_HOME/bin/cargo"
echo "$STABLE" >"$work/rust/active"
echo 1.96.0 >"$work/rust/version"
: >"$work/rust/targets"
: >"$work/rust/components"
EOF
chmod +x "$work/rustnet/curl"
norust() { PATH=$work/rustnet:$work/norust "$@"; }
rust_all
: >"$work/rust/version"
: >"$work/rust/active"
KISEKI_RUST=no KISEKI_DIR=$work/r6 KISEKI_VERSION=v1 norust run
check "no rustup, answer no: all of it named, the note, no download" \
    'grep -q "needs: rustup, Rust 1.95 or newer (stable), the targets thumbv6m-none-eabi thumbv7em-none-eabihf thumbv7m-none-eabi, the llvm-tools component" "$work/out" && [ "$(grep -c "this is optional" "$work/out")" = 1 ] && ! grep -q "sh.rustup.rs\|rustup-init" "$work/rust.log" && ! grep -q "C compiler" "$work/out"'
KISEKI_DIR=$work/r7 KISEKI_VERSION=v1 norust run
check "no rustup, no tty: the note once, no question, exit 0" \
    '[ "$(grep -c "this is optional" "$work/out")" = 1 ] && ! grep -q "\[y/N\]" "$work/out" && ! grep -q "rustup-init" "$work/rust.log"'
KISEKI_RUST=yes KISEKI_DIR=$work/r8 KISEKI_VERSION=v1 norust run
check "no rustup, yes: the installer downloaded and run with -y, then the targets and llvm-tools" \
    'grep -q "curl .*https://sh.rustup.rs" "$work/rust.log" && grep -qx "rustup-init -y --default-toolchain stable" "$work/rust.log" && grep -qx "rustup target add --toolchain $STABLE thumbv6m-none-eabi thumbv7em-none-eabihf thumbv7m-none-eabi" "$work/rust.log" && grep -q "component add" "$work/rust.log" && grep -q "cargo is in $HOME/.cargo/bin, which is not on PATH here" "$work/out" && grep -q "C compiler (cc), not found" "$work/out"'
# rustup and cargo in ~/.cargo/bin, not on PATH: found there, and said
# that cargo is not on PATH though nothing is missing.
rust_all
KISEKI_DIR=$work/r9 KISEKI_VERSION=v1 norust run
check "rustup in ~/.cargo/bin only: found, nothing missing, cargo off PATH said" \
    '! grep -q "firmware build on this computer needs" "$work/out" && grep -q "show active-toolchain" "$work/rust.log" && grep -q "cargo is in $HOME/.cargo/bin, which is not on PATH here (ks-fw runs cargo from PATH): open a new shell, or run: . \"$HOME/.cargo/env\"" "$work/out"'
rm -rf "$HOME/.cargo"

# The package's bin/ on PATH in the shell profiles.
cp "$work/profile.1" "$HOME/.profile"
KISEKI_DIR=$work/p1 KISEKI_VERSION=v1 run
check "PATH: another KISEKI_DIR replaces the marked line, adds none" \
    '[ "$(grep -c "kiseki-install" "$HOME/.profile")" = 1 ] && grep -q "\"$work/p1/bin:" "$HOME/.profile" && ! grep -q "$HOME/kiseki/bin" "$HOME/.profile" && grep -q "on PATH in: $HOME/.profile;" "$work/out"'
cp "$HOME/.profile" "$work/profile.2"
KISEKI_NO_MODIFY_PATH=1 KISEKI_DIR=$work/p2 KISEKI_VERSION=v1 run
check "PATH: KISEKI_NO_MODIFY_PATH=1 leaves the profiles alone" 'cmp -s "$HOME/.profile" "$work/profile.2" && ! grep -q "on PATH" "$work/out"'
KISEKI_DIR="$work/p 3" KISEKI_VERSION=v1 run
check "PATH: a directory with a space: refused with a message, installed all the same" \
    'cmp -s "$HOME/.profile" "$work/profile.2" && grep -q "not adding $work/p 3/bin to PATH" "$work/out" && [ -x "$work/p 3/bin/ks-printer" ]'
# Another home: .bashrc (a symlink, no final newline) and .bash_profile
# exist, no .profile; the login shell is zsh with ZDOTDIR.
h2=$work/home2
mkdir -p "$h2/zdot" "$work/dotfiles"
printf 'alias x=y' >"$work/dotfiles/bashrc"
ln -s "$work/dotfiles/bashrc" "$h2/.bashrc"
echo 'export A=1' >"$h2/.bash_profile"
HOME=$h2 SHELL=/usr/bin/zsh ZDOTDIR=$h2/zdot KISEKI_DIR=$work/p4 KISEKI_VERSION=v1 run
check "PATH: the existing bash files (through a symlink) and zsh's .zshenv in ZDOTDIR, no .profile" \
    '[ -L "$h2/.bashrc" ] && [ "$(head -n 1 "$work/dotfiles/bashrc")" = "alias x=y" ] && grep -q "p4/bin" "$work/dotfiles/bashrc" && [ "$(head -n 1 "$h2/.bash_profile")" = "export A=1" ] && grep -q "p4/bin" "$h2/.bash_profile" && grep -q "p4/bin" "$h2/zdot/.zshenv" && [ ! -e "$h2/.profile" ] && [ ! -e "$h2/.zshenv" ] && grep -q "on PATH in: $h2/.bash_profile $h2/.bashrc $h2/zdot/.zshenv;" "$work/out"'
HOME=$h2 SHELL=/usr/bin/zsh ZDOTDIR=$h2/zdot KISEKI_DIR=$work/p4 KISEKI_VERSION=v1 KISEKI_FORCE=1 run
check "PATH: a rerun changes nothing" '[ "$(grep -c kiseki-install "$work/dotfiles/bashrc")" = 1 ] && [ "$(grep -c kiseki-install "$h2/zdot/.zshenv")" = 1 ] && ! grep -q "on PATH" "$work/out"'
# A profile that names the directory already (the user's own line).
h3=$work/home3
mkdir -p "$h3"
echo 'PATH=$PATH:'"$work/p5/bin" >"$h3/.profile"
HOME=$h3 KISEKI_DIR=$work/p5 KISEKI_VERSION=v1 run
check "PATH: a profile that names it already is left alone" '[ "$(wc -l <"$h3/.profile")" = 1 ] && ! grep -q "on PATH" "$work/out"'

[ "$fails" = 0 ] || { echo "test-install: $fails failed"; exit 1; }
echo "test-install: all passed"
