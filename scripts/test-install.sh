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
unset KISEKI_YES KISEKI_SERVICE KISEKI_FORCE KISEKI_DIR KISEKI_VERSION KISEKI_CONFIG KISEKI_DATA KISEKI_RUST KISEKI_FW_DEPS
unset NO_COLOR KISEKI_NO_MODIFY_PATH ZDOTDIR RUSTUP_TOOLCHAIN
export SHELL=/bin/bash
export CARGO_HOME=$HOME/.cargo RUSTUP_HOME=$HOME/.rustup
# Its question has checks of its own; everywhere else the answer is no.
export KISEKI_FW_DEPS=no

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
if [ "\$2" = is-enabled ]; then
    [ ! -e "$work/enabled" ] || { cat "$work/enabled"; exit 0; }
    echo disabled; exit 1
fi
if [ "\$2" = show ] && [ -e "$work/rtprio" ]; then cat "$work/rtprio"; fi
if [ "\$2" = stop ] && [ -e "$work/slowstop" ]; then sleep 1; fi
if [ "\$2" = stop ] && [ -e "$work/intstop" ]; then kill -INT \$PPID; fi
if [ "\$2" = enable ] && [ -e "$work/failenable" ]; then exit 1; fi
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
    echo 1.99.0 >"$work/rust/version"
    printf '%s\n' thumbv6m-none-eabi thumbv7em-none-eabihf thumbv7m-none-eabi x86_64-unknown-linux-gnu >"$work/rust/targets"
    echo llvm-tools-x86_64-unknown-linux-gnu >"$work/rust/components"
    rm -f "$work/rust/fail"
    : >"$work/rust.log"
}
rust_all
export PATH=$work/rustbin:$PATH

# sums TAG: the SHA256SUMS of a release, as release.yml writes it.
sums() { (cd "$work/rel/$1" && sha256sum kiseki-*.tar.gz >SHA256SUMS); }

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
    sums "$tag"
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
    'grep -qx "format-version 1" "$cfg" && grep -q "^// include \"printers/<name>.kdl\"" "$cfg" && grep -q "$HOME/kiseki/configs/printers" "$cfg" && grep -q "Created an empty printer config: $cfg" "$work/out"'
check "Rust all there: no question, no note" '! grep -q "Missing\|optional" "$work/out" && grep -q "show active-toolchain" "$work/rust.log" && ! grep -q " add \| install \|update stable" "$work/rust.log"'
check "Rust: the toolchain is the one cargo resolves in the package's fw/" 'grep -qx "rustup show active-toolchain in $HOME/kiseki/fw" "$work/rust.log" && grep -q "run $STABLE rustc" "$work/rust.log"'
check "no profile at all: ~/.profile created with the PATH line, said so" \
    '[ "$(grep -c "kiseki-install" "$HOME/.profile")" = 1 ] && grep -q "$HOME/kiseki/bin" "$HOME/.profile" && [ ! -e "$HOME/.bashrc" ] && [ ! -e "$HOME/.zshenv" ] && grep -q "Added $HOME/kiseki/bin in:" "$work/out" && grep -qx "      $HOME/.profile" "$work/out" && grep -q "Open a new shell" "$work/out"'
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
    'grep -qx "ExecStart=$HOME/kiseki/bin/ks-printer serve" "$unit" && grep -q "^Environment=KISEKI_CONFIG=$HOME/.config/kiseki/printer.kdl$" "$unit" && grep -q "^Environment=KISEKI_DATA=$HOME/.local/share/kiseki$" "$unit" && grep -q "enable kiseki" "$work/sd.log" && ! grep -q -- "--now" "$work/sd.log" && grep -q "has no printer in it yet" "$work/out" && grep -q "Service enabled, not started" "$work/out" && ! grep -q "Kept the existing unit" "$work/out"'
check "an upgrade in the same directory leaves the profile as it was, says nothing about it" \
    'cmp -s "$HOME/.profile" "$work/profile.1" && ! grep -q "^    Added" "$work/out"'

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
    'cmp -s "$unit" "$work/unit.old" && grep -q -- "enable --now" "$work/sd.log" && [ "$(grep -c "Kept the existing unit" "$work/out")" = 1 ]'
check "the user's config is left alone" '[ "$(cat "$cfg")" = "$(printf "format-version 1\ninclude \"printers/a.kdl\"")" ] && ! grep -q "empty printer config\|no printer in it" "$work/out"'
: >"$work/sd.log"
KISEKI_VERSION=v2 run
check "an upgrade keeps the existing unit, says so, asks nothing" \
    'cmp -s "$unit" "$work/unit.old" && grep -q "Kept the existing unit" "$work/out" && ! grep -q "user enable\|daemon-reload" "$work/sd.log"'
rm "$unit"
KISEKI_VERSION=v1 KISEKI_FORCE=1 KISEKI_SERVICE=yes KISEKI_DATA=$HOME/kd run
check "the unit names the data directory of the installing shell" 'grep -q "^Environment=KISEKI_DATA=$HOME/kd$" "$unit" && grep -q "An upgrade leaves this file" "$unit"'

touch "$work/active"
: >"$work/sd.log"
KISEKI_VERSION=v2 run || true
check "running service, no tty: refused" 'grep -q "is running" "$work/out" && [ "$("$HOME/kiseki/bin/ks-printer")" = v1 ]'
KISEKI_VERSION=v2 KISEKI_YES=1 run
check "running service, yes: stopped, started again, the unit kept" \
    '[ "$("$HOME/kiseki/bin/ks-printer")" = v2 ] && grep -q "stop kiseki" "$work/sd.log" && grep -q -- "--user start kiseki" "$work/sd.log" && ! grep -q "daemon-reload" "$work/sd.log" && grep -q "Service started again" "$work/out"'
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
sums v3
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
check "a hand-started ks-printer serve is warned about" 'grep -q "started by hand is still running" "$work/out"'
kill "$(cat "$work/hand.pid")" 2>/dev/null || true
rm -f "$work/hand.pid"

# No reachable user manager: no stop, no service steps, install goes on;
# the empty config is still written.
touch "$work/nobus"
mv "$cfg" "$work/cfg.saved"
KISEKI_VERSION=v3 KISEKI_SERVICE=yes run
check "no user bus: warned, install done, service steps skipped" \
    'grep -q "cannot reach the systemd user manager" "$work/out" && [ "$("$HOME/kiseki/bin/ks-printer")" = v3 ] && [ ! -e "$unit" ]'
check "no user bus: the empty config is created all the same" 'grep -qx "format-version 1" "$cfg" && grep -q "Created an empty printer config" "$work/out"'
rm -f "$work/nobus"
# A symlink there (dangling or not) is never touched.
rm -f "$cfg"
ln -s "$work/elsewhere.kdl" "$cfg"
KISEKI_VERSION=v3 KISEKI_FORCE=1 run
check "a symlinked config is left alone" '[ "$(readlink "$cfg")" = "$work/elsewhere.kdl" ] && [ ! -e "$work/elsewhere.kdl" ] && ! grep -q "empty printer config" "$work/out"'
rm -f "$cfg"
mv "$work/cfg.saved" "$cfg"

# The download's SHA-256. The service is running: a refusal comes before
# it is touched.
touch "$work/active"
refused() { # NAME TEXT: v3 stays, nothing stopped, TEXT said
    : >"$work/sd.log"
    KISEKI_VERSION=v2 KISEKI_YES=1 run && ok=1 || ok=
    check "$1" '[ -z "$ok" ] && [ "$("$HOME/kiseki/bin/ks-printer")" = v3 ] && [ ! -s "$work/sd.log" ] && grep -q "'"$2"'" "$work/out"'
}
cp "$work/rel/v2/SHA256SUMS" "$work/sums.v2"
sed -i 's/^......../00000000/' "$work/rel/v2/SHA256SUMS"
refused "SHA-256: another one: refused" "SHA-256 is wrong"
sed 's/ kiseki-/ other-/' "$work/sums.v2" >"$work/rel/v2/SHA256SUMS"
refused "SHA-256: the package is not listed: refused" "has no SHA-256 for"
sed 's/^......../short/' "$work/sums.v2" >"$work/rel/v2/SHA256SUMS"
refused "SHA-256: not a hash: refused" "has no SHA-256 for"
cp "$work/sums.v2" "$work/rel/v2/SHA256SUMS"
rm -f "$work/active"
mv "$work/rel/v1/SHA256SUMS" "$work/sums.v1"
KISEKI_DIR=$work/nosums KISEKI_VERSION=v1 run && ok=1 || ok=
check "SHA-256: no SHA256SUMS: a warning, installed" \
    '[ -n "$ok" ] && [ "$("$work/nosums/bin/ks-printer")" = v1 ] && grep -q "^warning: cannot get SHA256SUMS" "$work/out" && ! grep -q "SHA-256 verified" "$work/out"'
mv "$work/sums.v1" "$work/rel/v1/SHA256SUMS"

# A real terminal: the answer is read from it (a pty from python).
ptyrun() { # ANSWER VERSION
    printf '%s\n' "$1" | KISEKI_VERSION=$2 timeout 60 python3 -I -c '
import os, pty, sys
sys.exit(os.waitstatus_to_exitcode(pty.spawn(["bash", sys.argv[1]])))' "$root/scripts/install.sh" >"$work/out" 2>&1
}

# Unpacking: said without a terminal, with a percentage on one. The package
# is over 2 MiB and does not compress, so it goes to tar in 3 pieces.
mkpkg big
head -c 2500000 /dev/urandom >"$work/stage-big/kiseki/bin/blob"
tar -C "$work/stage-big" -czf "$work/rel/big/kiseki-big-$target.tar.gz" kiseki
sums big
KISEKI_DIR=$work/big1 KISEKI_VERSION=big run && ok=1 || ok=
check "unpacking, no tty: said, no percentage, every byte there" \
    '[ -n "$ok" ] && grep -q "==> Unpacking" "$work/out" && grep -qx "    Unpacked" "$work/out" && ! grep -q "[0-9]%" "$work/out" && cmp -s "$work/stage-big/kiseki/bin/blob" "$work/big1/bin/blob"'
KISEKI_DIR=$work/big2 ptyrun n big && ok=1 || ok=
check "unpacking, tty: the percentage, every byte there" \
    '[ -n "$ok" ] && grep -q "    0%.*    4[0-9]%.*    8[0-9]%" "$work/out" && cmp -s "$work/stage-big/kiseki/bin/blob" "$work/big2/bin/blob"'
printf '#!/bin/sh\ncase $1 in -x*) cat >/dev/null; echo "tar: No space left on device" >&2; exit 2 ;; esac\nexec %s "$@"\n' "$(command -v tar)" >"$work/rustbin/tar"
chmod +x "$work/rustbin/tar"
KISEKI_DIR=$work/big3 KISEKI_VERSION=big run && ok=1 || ok=
rm "$work/rustbin/tar"
check "unpacking fails: said, nothing installed, no temp dir left" \
    '[ -z "$ok" ] && [ ! -e "$work/big3" ] && grep -q "error: unpacking failed" "$work/out" && [ -z "$(ls -d "$work"/.kiseki-install.* 2>/dev/null)" ]'
printf '#!/bin/sh\ncase "$*" in *skip=1\ *) echo "dd: Input/output error" >&2; exit 1 ;; esac\nexec %s "$@"\n' "$(command -v dd)" >"$work/rustbin/dd"
chmod +x "$work/rustbin/dd"
KISEKI_DIR=$work/big4 KISEKI_VERSION=big run && ok=1 || ok=
rm "$work/rustbin/dd"
check "unpacking, the package cannot be read: the reason, nothing installed" \
    '[ -z "$ok" ] && [ ! -e "$work/big4" ] && grep -qx "dd: Input/output error" "$work/out" && grep -q "error: unpacking failed" "$work/out"'

touch "$work/active"
: >"$work/sd.log"
ptyrun n v2 && ok=1 || ok=
check "tty, answer n: refused" '[ -z "$ok" ] && [ "$("$HOME/kiseki/bin/ks-printer")" = v3 ] && ! grep -q "stop kiseki" "$work/sd.log"'
ptyrun y v2 && ok=1 || ok=
check "tty, answer y: stopped, upgraded, started again" \
    '[ -n "$ok" ] && grep -q "Removing the install before this one" "$work/out" && [ "$("$HOME/kiseki/bin/ks-printer")" = v2 ] && grep -q "stop kiseki" "$work/sd.log" && grep -q "start kiseki" "$work/sd.log"'
rm -f "$work/active"

# The two service questions, on a terminal: install, then enable.
rm -f "$unit" "$work/enabled"
export KISEKI_FORCE=1 KISEKI_RUST=no TERM=xterm
sdq() { # ANSWERS: a line each
    : >"$work/sd.log"
    ptyrun "$1" v2 && ok=1 || ok=
}
sdq n
check "service: not installed: no second question" \
    '[ -n "$ok" ] && [ ! -e "$unit" ] && grep -q "Install the service?" "$work/out" && ! grep -q "Enable the service" "$work/out" && ! grep -q "user enable" "$work/sd.log"'
sdq "$(printf 'y\nn')"
check "service: installed, not enabled, how to do it later" \
    '[ -n "$ok" ] && [ -f "$unit" ] && grep -q "daemon-reload" "$work/sd.log" && ! grep -q "user enable" "$work/sd.log" && grep -q "systemctl --user enable --now kiseki" "$work/out"'
sdq y
check "service: installed before, not enabled: only that is asked; enabled and started" \
    '[ -n "$ok" ] && ! grep -q "Install the service?" "$work/out" && grep -q "Enable the service, and start it now?" "$work/out" && grep -q -- "enable --now" "$work/sd.log"'
echo enabled >"$work/enabled"
sdq n
check "service: enabled already: no question" '[ -n "$ok" ] && ! grep -q "y/N" "$work/out" && ! grep -q "user enable" "$work/sd.log"'
echo masked >"$work/enabled"
sdq y
check "service: masked: left as it is" '[ -n "$ok" ] && ! grep -q "y/N" "$work/out" && grep -q "is masked: left" "$work/out" && ! grep -q "user enable" "$work/sd.log"'
rm -f "$work/enabled"
: >"$work/sd.log"
KISEKI_YES=1 KISEKI_VERSION=v2 run
check "service: disabled by the user, KISEKI_YES=1: stays disabled" '[ -f "$unit" ] && ! grep -q "user enable" "$work/sd.log" && grep -q "Not enabled" "$work/out"'
echo 0 >"$work/rtprio"
KISEKI_SERVICE=yes KISEKI_VERSION=v2 run && ok=1 || ok=
check "service: no real-time priority for the user: how to allow it" '[ -n "$ok" ] && grep -q "$(id -un) - rtprio 50" "$work/out"'
echo enabled >"$work/enabled"
KISEKI_VERSION=v2 run && ok=1 || ok=
check "service: enabled before, no real-time priority: how to allow it" '[ -n "$ok" ] && grep -q "The service is enabled" "$work/out" && grep -q "$(id -un) - rtprio 50" "$work/out"'
rm -f "$work/enabled"
touch "$work/active"
KISEKI_YES=1 KISEKI_VERSION=v2 run && ok=1 || ok=
check "service: in use, no real-time priority: how to allow it, started again" '[ -n "$ok" ] && grep -q "$(id -un) - rtprio 50" "$work/out" && grep -q "Service started again" "$work/out"'
rm -f "$work/active"
echo 50 >"$work/rtprio"
KISEKI_SERVICE=yes KISEKI_VERSION=v2 run && ok=1 || ok=
check "service: real-time priority allowed: not mentioned" '[ -n "$ok" ] && ! grep -q "rtprio" "$work/out"'
echo 0 >"$work/rtprio"
touch "$work/failenable"
KISEKI_SERVICE=yes KISEKI_VERSION=v2 run && ok=1 || ok=
check "service: enabling fails: a warning, the rest goes on" '[ -n "$ok" ] && grep -q "cannot enable or start" "$work/out" && ! grep -q "rtprio" "$work/out" && grep -q "==> Done" "$work/out"'
rm -f "$work/failenable" "$work/rtprio"

# The service was stopped and the installer dies: it is started again.
touch "$work/active"
restarted() {
    check "$1" 'grep -q "user stop" "$work/sd.log" && [ "$(tail -n 1 "$work/sd.log")" = "--user start kiseki.service" ]'
    : >"$work/sd.log"
}
: >"$work/sd.log"
touch "$work/intstop"
KISEKI_YES=1 KISEKI_VERSION=v2 run || true
restarted "Ctrl-C while the service stops: started again"
rm "$work/intstop"
touch "$work/slowstop"
KISEKI_YES=1 KISEKI_VERSION=v2 bash "$root/scripts/install.sh" </dev/null 2>&1 | sed '/service is running/q' >"$work/out" || true
restarted "the reader of the output is gone: started again"
KISEKI_YES=1 KISEKI_VERSION=v2 timeout 20 python3 -I -c '
import os, pty, sys
pid, fd = pty.fork()
if pid == 0:
    os.execvp("bash", ["bash", sys.argv[1]])
seen = b""
while b"service is running" not in seen:
    seen += os.read(fd, 4096)
os.close(fd)
os.waitpid(pid, 0)' "$root/scripts/install.sh" >"$work/out" 2>&1 || true
restarted "the terminal is closed: started again"
rm -f "$work/slowstop" "$work/active"

rm -f "$unit"
cp "$cfg" "$work/cfg.saved"
cp "$work/stub.kdl" "$cfg"
sdq "$(printf 'y\ny')"
check "service: no printer configured: enabled, not started" \
    '[ -n "$ok" ] && grep -q "enable kiseki" "$work/sd.log" && ! grep -q -- "--now" "$work/sd.log" && grep -q "Enable the service?" "$work/out"'
mv "$work/cfg.saved" "$cfg"
esc=$(printf '\033')
check "colours on a terminal" 'grep -q "$esc\[" "$work/out"'
NO_COLOR=1 sdq n
check "NO_COLOR: none" '[ -n "$ok" ] && ! grep -q "$esc" "$work/out"'
KISEKI_VERSION=v2 run
check "no colours in a file" '! grep -q "$esc" "$work/out"'
unset KISEKI_FORCE KISEKI_RUST

# KISEKI_DIR spellings.
KISEKI_DIR=$HOME/'b\s' KISEKI_VERSION=v1 run && ok=1 || ok=
check "a backslash in KISEKI_DIR: the SHA-256 still matches" '[ -n "$ok" ] && [ -x "$HOME/b\\s/bin/ks-printer" ]'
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
    sums bad
    KISEKI_DIR=$work/b-$1 KISEKI_VERSION=bad run && ok=1 || ok=
    check "bad package: $1" '[ -z "$ok" ] && [ ! -e "$work/b-$1" ] && grep -q "SHA-256 verified" "$work/out"'
}
mkdir -p "$work/rel/bad" "$work/e/other"
echo x >"$work/e/other/f"
tar -C "$work/e" -czf "$work/rel/bad/kiseki-bad-$target.tar.gz" other
bad outside
tar -C "$work/e" -czf "$work/rel/bad/kiseki-bad-$target.tar.gz" --transform 's,^other,kiseki/../x,' other
bad dotdot
tar -C "$work/e" -czf "$work/rel/bad/kiseki-bad-$target.tar.gz" -P --transform "s,^other,$work/abs," other
bad absolute
mkdir -p "$work/many/kiseki"
(cd "$work/many/kiseki" && seq -f "a-long-name-to-make-the-member-list-over-64-KiB-%g" 3000 | xargs touch)
echo x >"$work/many/zz"
tar -C "$work/many" -czf "$work/rel/bad/kiseki-bad-$target.tar.gz" kiseki zz
bad "outside, after a long list"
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
    'grep -q "Missing for the toolchain $STABLE:" "$work/out" && [ "$(grep -c "^      the target " "$work/out")" = 1 ] && grep -qx "      the target thumbv7m-none-eabi" "$work/out" && [ "$(grep -c "This is optional" "$work/out")" = 1 ] && grep -q "Building on another machine" "$work/out" && ! grep -q "add" "$work/rust.log" && [ -x "$work/r1/bin/ks-printer" ]'
KISEKI_RUST=no KISEKI_DIR=$work/r2 KISEKI_VERSION=v1 run
check "Rust: KISEKI_RUST=no: the note once, nothing installed" '[ "$(grep -c "This is optional" "$work/out")" = 1 ] && ! grep -q "add" "$work/rust.log"'
KISEKI_RUST=yes KISEKI_DIR=$work/r3 KISEKI_VERSION=v1 run
check "Rust: yes: only the missing target added" \
    'grep -qx "rustup target add --toolchain $STABLE thumbv7m-none-eabi" "$work/rust.log" && ! grep -q "component add\|update\|toolchain install" "$work/rust.log" && grep -q "Rust for firmware builds is installed (toolchain $STABLE)" "$work/out" && ! grep -q "not on PATH" "$work/out"'
rust_all
echo 1.98.0 >"$work/rust/version"
sed -i '/llvm-tools/d' "$work/rust/components"
KISEKI_YES=1 KISEKI_DIR=$work/r4 KISEKI_VERSION=v1 run
check "Rust: KISEKI_YES=1, stable too old: updated (said so), llvm-tools added, no target" \
    'grep -q "Rust 1.99 or newer ($STABLE is 1.98.0)" "$work/out" && grep -qx "rustup update $STABLE" "$work/rust.log" && grep -qx "rustup component add --toolchain $STABLE llvm-tools" "$work/rust.log" && ! grep -q "target add" "$work/rust.log"'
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
echo 1.101.0 >"$work/rust/version"
sed -i '/thumbv7em/d' "$work/rust/targets"
KISEKI_RUST=yes KISEKI_DIR=$work/r5n KISEKI_VERSION=v1 run
check "Rust: a recent nightly is the active toolchain: the target added to it, named" \
    'grep -qx "rustup target add --toolchain nightly-x86_64-unknown-linux-gnu thumbv7em-none-eabihf" "$work/rust.log" && grep -q "Missing for the toolchain nightly-x86_64-unknown-linux-gnu:" "$work/out"'
rust_all
echo 1.85.0-x86_64-unknown-linux-gnu >"$work/rust/active"
echo 1.85.0 >"$work/rust/version"
KISEKI_RUST=yes KISEKI_DIR=$work/r5p KISEKI_VERSION=v1 run && ok=1 || ok=
check "Rust: a pinned toolchain older than 1.99: said, with the commands, nothing installed, exit 0" \
    '[ -n "$ok" ] && grep -q "toolchain, 1.85.0-x86_64-unknown-linux-gnu, is older than 1.99" "$work/out" && grep -q "switch to stable (rustup default stable" "$work/out" && grep -q "rustup target add --toolchain stable thumbv6m" "$work/out" && ! grep -q "update\| add \|default" "$work/rust.log"'
rust_all
: >"$work/rust/active"
KISEKI_RUST=yes KISEKI_DIR=$work/r5d KISEKI_VERSION=v1 run
check "Rust: rustup with no active toolchain: rustup default stable, then the rest on it" \
    'grep -q "^      Rust 1.99 or newer (stable)$" "$work/out" && grep -qx "rustup toolchain install --profile minimal stable" "$work/rust.log" && grep -qx "rustup default stable" "$work/rust.log" && grep -qx "rustup target add --toolchain $STABLE thumbv6m-none-eabi thumbv7em-none-eabihf thumbv7m-none-eabi" "$work/rust.log"'
rust_all
echo beta-x86_64-unknown-linux-gnu >"$work/rust/active"
: >"$work/rust/version"
KISEKI_RUST=yes KISEKI_DIR=$work/r5m KISEKI_VERSION=v1 run
check "Rust: the active toolchain is named but not installed: installed" \
    'grep -q "^      the toolchain beta-x86_64-unknown-linux-gnu$" "$work/out" && grep -qx "rustup toolchain install --profile minimal beta-x86_64-unknown-linux-gnu" "$work/rust.log" && grep -q "target add --toolchain beta-x86_64-unknown-linux-gnu" "$work/rust.log"'

# The sources for offline firmware builds, a package of their own.
rust_all
mkpkg deps
mkdir -p "$work/stage-deps/kiseki/.cargo"
echo '# comment' >"$work/stage-deps/kiseki/.cargo/config.toml"
tar -C "$work/stage-deps" -czf "$work/rel/deps/kiseki-deps-$target.tar.gz" kiseki
mkdir -p "$work/deps/kiseki/fw/vendor/x" "$work/deps/kiseki/.cargo"
echo crate >"$work/deps/kiseki/fw/vendor/x/lib.rs"
echo 'directory = "fw/vendor"' >"$work/deps/kiseki/.cargo/config.toml"
tar -C "$work/deps" -czf "$work/rel/deps/kiseki-deps-fw-deps.tar.gz" kiseki
sums deps
without() { [ ! -e "$1/fw/vendor" ] && [ "$(cat "$1/.cargo/config.toml")" = "# comment" ] && [ -x "$1/bin/ks-printer" ]; }
KISEKI_DIR=$work/f1 KISEKI_VERSION=deps KISEKI_FW_DEPS= run
check "fw-deps: no tty: said with the size, not downloaded" \
    'without "$work/f1" && grep -q "about 400 MB on disk" "$work/out" && grep -q "slow drive" "$work/out" && grep -q "Not downloaded" "$work/out"'
KISEKI_DIR=$work/f2 KISEKI_VERSION=deps KISEKI_FW_DEPS=yes run
check "fw-deps: yes: checked, unpacked into the install, the source replacement in place" \
    '[ "$(cat "$work/f2/fw/vendor/x/lib.rs")" = crate ] && grep -q "^directory" "$work/f2/.cargo/config.toml" && [ -f "$work/f2/fw/Cargo.toml" ] && [ "$(grep -c "SHA-256 verified" "$work/out")" = 2 ]'
KISEKI_DIR=$work/f3 KISEKI_SERVICE=no KISEKI_FW_DEPS= ptyrun y deps
check "fw-deps: tty, answer y: downloaded" 'grep -q "Download them now?" "$work/out" && [ -d "$work/f3/fw/vendor/x" ]'
KISEKI_DIR=$work/f2 KISEKI_VERSION=deps KISEKI_FORCE=1 run
check "fw-deps: no, over an install that has them: gone, cargo not pointed at them" 'without "$work/f2"'
KISEKI_DIR=$work/f4 KISEKI_VERSION=v1 KISEKI_FW_DEPS=yes run && ok=1 || ok=
check "fw-deps: the release has none: said, Kiseki installed, exit 0" \
    '[ -n "$ok" ] && [ -x "$work/f4/bin/ks-printer" ] && grep -q "no SHA-256 for kiseki-v1-fw-deps.tar.gz; Kiseki itself is installed" "$work/out" && grep -q "==> Done" "$work/out"'
echo x >>"$work/rel/deps/kiseki-deps-fw-deps.tar.gz"
KISEKI_DIR=$work/f5 KISEKI_VERSION=deps KISEKI_FW_DEPS=yes run && ok=1 || ok=
check "fw-deps: another SHA-256: not unpacked, Kiseki installed, exit 0" \
    '[ -n "$ok" ] && without "$work/f5" && grep -q "SHA-256 is wrong; Kiseki itself is installed" "$work/out"'
tar -C "$work/e" -czf "$work/rel/deps/kiseki-deps-fw-deps.tar.gz" other
sums deps
KISEKI_DIR=$work/f6 KISEKI_VERSION=deps KISEKI_FW_DEPS=yes run && ok=1 || ok=
check "fw-deps: a member outside kiseki/: not unpacked, exit 0" \
    '[ -n "$ok" ] && without "$work/f6" && grep -q "member outside kiseki/" "$work/out"'
tar -C "$work/deps" -czf "$work/full.tar.gz" kiseki
head -c 150 "$work/full.tar.gz" >"$work/rel/deps/kiseki-deps-fw-deps.tar.gz"
sums deps
KISEKI_DIR=$work/f9 KISEKI_VERSION=deps KISEKI_FW_DEPS=yes run && ok=1 || ok=
check "fw-deps: cut short: Kiseki installed without it, exit 0" \
    '[ -n "$ok" ] && without "$work/f9" && grep -q "not a tar.gz archive; Kiseki itself is installed" "$work/out"'
rm "$work/rel/deps/kiseki-deps-fw-deps.tar.gz"
KISEKI_DIR=$work/f10 KISEKI_VERSION=deps KISEKI_FW_DEPS=yes run && ok=1 || ok=
check "fw-deps: listed, but not there: Kiseki installed without it, exit 0" \
    '[ -n "$ok" ] && without "$work/f10" && grep -q "download failed; Kiseki itself is installed" "$work/out"'
mkpkg old
mkdir -p "$work/stage-old/kiseki/fw/vendor/x"
tar -C "$work/stage-old" -czf "$work/rel/old/kiseki-old-$target.tar.gz" kiseki
sums old
KISEKI_DIR=$work/f7 KISEKI_VERSION=old KISEKI_FW_DEPS=yes run
check "fw-deps: an older release, which has them in the package: not offered" '[ -d "$work/f7/fw/vendor/x" ] && ! grep -q "Sources for building" "$work/out"'
KISEKI_FW_DEPS=maybe KISEKI_DIR=$work/f8 KISEKI_VERSION=deps run && ok=1 || ok=
check "KISEKI_FW_DEPS other than yes or no: refused before anything" '[ -z "$ok" ] && [ ! -e "$work/f8" ]'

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
    '[ "$(grep -A6 "Missing:" "$work/out" | sed 1d | tr -s " " | tr -d "\n")" = " rustup Rust 1.99 or newer (stable) the target thumbv6m-none-eabi the target thumbv7em-none-eabihf the target thumbv7m-none-eabi the llvm-tools component" ] && [ "$(grep -c "This is optional" "$work/out")" = 1 ] && ! grep -q "sh.rustup.rs\|rustup-init" "$work/rust.log" && ! grep -q "C compiler" "$work/out"'
KISEKI_DIR=$work/r7 KISEKI_VERSION=v1 norust run
check "no rustup, no tty: the note once, no question, exit 0" \
    '[ "$(grep -c "This is optional" "$work/out")" = 1 ] && ! grep -q "\[y/N\]" "$work/out" && ! grep -q "rustup-init" "$work/rust.log"'
KISEKI_RUST=yes KISEKI_DIR=$work/r8 KISEKI_VERSION=v1 norust run
check "no rustup, yes: the installer downloaded and run with -y, then the targets and llvm-tools" \
    'grep -q "curl .*https://sh.rustup.rs" "$work/rust.log" && grep -qx "rustup-init -y --profile minimal --default-toolchain stable" "$work/rust.log" && grep -qx "rustup target add --toolchain $STABLE thumbv6m-none-eabi thumbv7em-none-eabihf thumbv7m-none-eabi" "$work/rust.log" && grep -q "component add" "$work/rust.log" && grep -q "cargo is in $HOME/.cargo/bin, which is not on PATH here" "$work/out" && grep -q "C compiler (cc), not found" "$work/out"'
# rustup and cargo in ~/.cargo/bin, not on PATH: found there, and said
# that cargo is not on PATH though nothing is missing.
rust_all
KISEKI_DIR=$work/r9 KISEKI_VERSION=v1 norust run
check "rustup in ~/.cargo/bin only: found, nothing missing, cargo off PATH said" \
    'grep -q "Everything a firmware build needs" "$work/out" && grep -q "show active-toolchain" "$work/rust.log" && grep -q "cargo is in $HOME/.cargo/bin, which is not on PATH here" "$work/out" && grep -q "open a new shell, or run: . \"$HOME/.cargo/env\"" "$work/out"'
rm -rf "$HOME/.cargo"

# The package's bin/ on PATH in the shell profiles.
cp "$work/profile.1" "$HOME/.profile"
KISEKI_DIR=$work/p1 KISEKI_VERSION=v1 run
check "PATH: another KISEKI_DIR replaces the marked line, adds none" \
    '[ "$(grep -c "kiseki-install" "$HOME/.profile")" = 1 ] && grep -q "\"$work/p1/bin:" "$HOME/.profile" && ! grep -q "$HOME/kiseki/bin" "$HOME/.profile" && grep -qx "      $HOME/.profile" "$work/out"'
cp "$HOME/.profile" "$work/profile.2"
KISEKI_NO_MODIFY_PATH=1 KISEKI_DIR=$work/p2 KISEKI_VERSION=v1 run
check "PATH: KISEKI_NO_MODIFY_PATH=1 leaves the profiles alone" 'cmp -s "$HOME/.profile" "$work/profile.2" && ! grep -q "^    Added" "$work/out"'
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
    '[ -L "$h2/.bashrc" ] && [ "$(head -n 1 "$work/dotfiles/bashrc")" = "alias x=y" ] && grep -q "p4/bin" "$work/dotfiles/bashrc" && [ "$(head -n 1 "$h2/.bash_profile")" = "export A=1" ] && grep -q "p4/bin" "$h2/.bash_profile" && grep -q "p4/bin" "$h2/zdot/.zshenv" && [ ! -e "$h2/.profile" ] && [ ! -e "$h2/.zshenv" ] && grep -qx "      $h2/.bash_profile" "$work/out" && grep -qx "      $h2/.bashrc" "$work/out" && grep -qx "      $h2/zdot/.zshenv" "$work/out"'
HOME=$h2 SHELL=/usr/bin/zsh ZDOTDIR=$h2/zdot KISEKI_DIR=$work/p4 KISEKI_VERSION=v1 KISEKI_FORCE=1 run
check "PATH: a rerun changes nothing" '[ "$(grep -c kiseki-install "$work/dotfiles/bashrc")" = 1 ] && [ "$(grep -c kiseki-install "$h2/zdot/.zshenv")" = 1 ] && ! grep -q "^    Added" "$work/out"'
# A profile that names the directory already (the user's own line).
h3=$work/home3
mkdir -p "$h3"
echo 'PATH=$PATH:'"$work/p5/bin" >"$h3/.profile"
HOME=$h3 KISEKI_DIR=$work/p5 KISEKI_VERSION=v1 run
check "PATH: a profile that names it already is left alone" '[ "$(wc -l <"$h3/.profile")" = 1 ] && ! grep -q "^    Added" "$work/out"'

[ "$fails" = 0 ] || { echo "test-install: $fails failed"; exit 1; }
echo "test-install: all passed"
