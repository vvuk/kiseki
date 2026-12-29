#!/usr/bin/env bash
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# Installs (or upgrades) a Kiseki release package into ~/kiseki:
#   curl -fsSL https://raw.githubusercontent.com/vvuk/kiseki/main/scripts/install.sh | bash
# docs/user/14d-installer.md.
# Everything is inside main, called on the last line: a truncated
# download runs nothing.
set -euo pipefail

usage() {
    cat <<'EOF'
Installs the latest Kiseki release package into ~/kiseki, or upgrades it.
An upgrade carries over the configs you changed or added; saved firmware
images, the firmware build cache and print files live in the data
directory ($KISEKI_DATA, else $XDG_DATA_HOME/kiseki or ~/.local/share/kiseki),
which it leaves alone.

Environment:
  KISEKI_VERSION   release tag to install (default: the latest release)
  KISEKI_DIR       install directory (default: ~/kiseki)
  KISEKI_SERVICE   yes|no: install and enable the systemd user service, or
                   neither, without asking
  KISEKI_RUST      yes|no: install what a firmware build on this computer
                   needs (rustup, Rust, targets), without asking
  KISEKI_FW_DEPS   yes|no: download the sources a firmware build on this
                   computer needs to work offline (about 400 MB on disk),
                   without asking
  KISEKI_YES=1     answer every question yes (a service you disabled stays so)
  KISEKI_FORCE=1   reinstall the version that is already installed
  KISEKI_NO_MODIFY_PATH=1
                   leave the shell profiles alone (by default the
                   package's bin/ is put on PATH in ~/.profile,
                   ~/.bash_profile, ~/.bashrc and, for zsh, ~/.zshenv)
  KISEKI_BASE      URL of the directory that holds <tag>/<package>
                   and <tag>/SHA256SUMS
                   (default: https://github.com/vvuk/kiseki/releases/download)
  NO_COLOR=1       no colours

The SHA-256 of a download is checked before it is unpacked, when the
release has a SHA256SUMS file.

Without a terminal every question is answered no. A printer config is
created (empty) at ~/.config/kiseki/printer.kdl when there is none. An
existing systemd unit (~/.config/systemd/user/kiseki.service) is never
rewritten: remove it to have the next install write a new one.
EOF
}

# State the EXIT trap needs (main's locals are gone when it runs on a
# normal return).
G_TMP= G_DIED= G_RESTART= G_SYSCTL= G_SWAP= G_DIR= G_PREV= G_INSTALLED=
# What a failed download or a bad archive leaves behind, for its message.
G_KEPT="nothing was changed"

# Colours, for stdout, stderr and the questions apart: only on a terminal,
# never with NO_COLOR (docs/development.md, the CLI messages).
BOLD= GREEN= CYAN= OFF= E_RED= E_YELLOW= E_OFF= Q_BOLD= Q_OFF=
colours() {
    [ -z "${NO_COLOR:-}" ] && [ "${TERM:-dumb}" != dumb ] || return 0
    local e
    e=$(printf '\033')
    Q_BOLD="$e[1m" Q_OFF="$e[0m"
    if [ -t 1 ]; then BOLD="$e[1m" GREEN="$e[32m" CYAN="$e[36m" OFF="$e[0m"; fi
    if [ -t 2 ]; then E_RED="$e[1;31m" E_YELLOW="$e[1;33m" E_OFF="$e[0m"; fi
}

# step TITLE: a new phase. say: a line in it. good: one that went well.
# warn MESSAGE [HELP], fail MESSAGE [HELP]: on stderr.
# die MESSAGE [HELP]: fail, and exit.
step() { printf '\n%s==>%s %s%s%s\n' "$CYAN" "$OFF" "$BOLD" "$1" "$OFF"; }
say() { printf '    %s\n' "$*"; }
good() { printf '    %s%s%s\n' "$GREEN" "$*" "$OFF"; }
help_line() { [ -z "$1" ] || printf '  help: %s\n' "$1" >&2; }
warn() { printf '%swarning:%s %s\n' "$E_YELLOW" "$E_OFF" "$1" >&2; help_line "${2:-}"; }
fail() { printf '%serror:%s %s\n' "$E_RED" "$E_OFF" "$1" >&2; help_line "${2:-}"; }
die() { fail "$@"; G_DIED=1; exit 1; }

# Runs on every exit, also after INT, HUP, TERM and PIPE: undoes a half-done
# swap, starts the service again if the installer stopped it and did not
# get as far as starting it, removes the temp dir.
finish() {
    local rc=$?
    trap - EXIT
    # The terminal or the reader of the output may be gone: no failed
    # message and no second signal ends this before the service is started.
    set +e
    trap '' INT HUP TERM PIPE
    if [ -n "$G_SWAP" ] && [ ! -e "$G_DIR" ] && [ -e "$G_PREV" ]; then
        mv "$G_PREV" "$G_DIR" && warn "interrupted: the old install is back in $G_DIR"
    fi
    [ -z "$G_TMP" ] || rm -rf "$G_TMP"
    if [ "$rc" != 0 ] && [ -z "$G_DIED" ]; then
        if [ -n "$G_INSTALLED" ]; then
            fail "stopped before the end (exit status $rc); Kiseki itself is installed" "to run every step again, set KISEKI_FORCE=1"
        else
            fail "the install failed (exit status $rc)"
        fi
    fi
    if [ -n "$G_RESTART" ] && [ "$rc" != 0 ]; then
        echo "Starting the kiseki service again" >&2
        "$G_SYSCTL" --user start kiseki.service ||
            warn "cannot start the service" "systemctl --user start kiseki"
    fi
    exit "$rc"
}

# The SHA-256 of a file (sha256sum on Linux, shasum on macOS). From stdin:
# for a name with a backslash sha256sum puts one before the hash.
sha256_of() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum <"$1" | cut -d' ' -f1
    else
        shasum -a 256 <"$1" | cut -d' ' -f1
    fi
}

# listed_hash LIST PATH: the hash a sha256sum list has for PATH.
listed_hash() {
    [ -f "$1" ] || return 0
    awk -v p="$2" '{ h = $1; sub(/^[^ ]+  /, ""); if ($0 == p) { print h; exit } }' "$1"
}

# fetch URL FILE [progress|quiet]: curl never follows an https URL to
# another protocol. "progress" shows a bar on a terminal, "quiet" no error.
fetch() {
    local url=$1 file=$2 how=${3:-}
    if command -v curl >/dev/null 2>&1; then
        if [ "$how" = progress ] && [ -t 2 ]; then set -- -fL --progress-bar
        elif [ "$how" = quiet ]; then set -- -fsL
        else set -- -fsSL
        fi
        case $url in https://*) set -- "$@" --proto '=https' --tlsv1.2 ;; esac
        curl "$@" -o "$file" "$url"
    else
        wget -q -O "$file" "$url"
    fi
}

# download URL PACKAGE TMP: the package in TMP/pkg.tar.gz, its SHA-256
# checked against the SHA256SUMS beside it. Without that file it warns and
# goes on; fails, with the message, on another hash, or on a list without
# the package.
download() {
    local url=$1 asset=$2 tmp=$3 want= got
    if fetch "$url/SHA256SUMS" "$tmp/SHA256SUMS" quiet; then
        want=$(listed_hash "$tmp/SHA256SUMS" "$asset")
        case $want in *[!0-9a-f]*) want= ;; esac
        [ "${#want}" = 64 ] || { fail "SHA256SUMS has no SHA-256 for $asset; $G_KEPT"; return 1; }
    else
        warn "cannot get SHA256SUMS for this release: the package's SHA-256 is not checked"
    fi
    say "$asset"
    fetch "$url/$asset" "$tmp/pkg.tar.gz" progress || { fail "download failed; $G_KEPT" "check the network and the release name"; return 1; }
    [ -n "$want" ] || return 0
    got=$(sha256_of "$tmp/pkg.tar.gz")
    if [ "$got" != "$want" ]; then
        printf '  expected %s\n  received %s\n' "$want" "$got" >&2
        fail "the package's SHA-256 is wrong; $G_KEPT" "run the installer again; if it repeats, report it and do not use the file"
        return 1
    fi
    good "SHA-256 verified"
}

# feed FILE: FILE on stdout in 1 MiB pieces, on a terminal with the
# percentage on stderr. A failed read ends it, with dd's message: tar then
# finds the archive cut short. Always 0, so only tar's own status counts.
feed() {
    local mib=1048576 size i err
    size=$(wc -c <"$1")
    for ((i = 0; i * mib < size; i++)); do
        [ ! -t 2 ] || printf '\r    %d%%' $((i * mib * 100 / size)) >&2
        # dd's stderr is its statistics too: shown only when it fails.
        err=$(dd if="$1" bs=$mib skip=$i count=1 2>&1 >&3) || {
            [ -z "$err" ] || printf '\n%s\n' "$err" >&2
            break
        }
    done 3>&1
    return 0
}

# unpack FILE DIR: FILE into DIR, only when every member is kiseki/...,
# nothing absolute, no "..". Fails with the message.
unpack() {
    local rc=0 m
    # The first bad member. No here-document: it can need a temp file.
    m=$(tar -tzf "$1" | awk '(!/^kiseki(\/|$)/ || /(^|\/)\.\.(\/|$)/) && !n++') ||
        { fail "not a tar.gz archive; $G_KEPT"; return 1; }
    [ -z "$m" ] || { fail "bad package: member outside kiseki/: $m; $G_KEPT"; return 1; }
    # -o: as root too, the files belong to who runs this.
    # A full disk has tar complain about every file: the first lines do.
    feed "$1" | tar -xzof - -C "$2" 2>&1 | awk 'NR <= 5' >&2 || rc=$?
    [ ! -t 2 ] || printf '\r        \r' >&2
    [ "$rc" = 0 ] || fail "unpacking failed; $G_KEPT" "check the free space in $(dirname "$2")"
    return "$rc"
}

# The tag the latest release redirects to.
latest_tag() {
    local url=https://github.com/vvuk/kiseki/releases/latest loc
    if command -v curl >/dev/null 2>&1; then
        loc=$(curl -fsSLI --proto '=https' --tlsv1.2 -o /dev/null -w '%{url_effective}' "$url") || return 1
    else
        loc=$(wget -S --spider --max-redirect=0 "$url" 2>&1 | sed -n 's/^ *[Ll]ocation: *//p' | tr -d '\r') || true
    fi
    loc=${loc##*/tag/}
    case $loc in '' | */* | *[!A-Za-z0-9._+-]*) return 1 ;; esac
    echo "$loc"
}

# A terminal to ask on. Under curl | bash stdin is the script: questions
# read the terminal.
have_tty() { (: </dev/tty) 2>/dev/null; }

# ask QUESTION: yes only on KISEKI_YES=1 or a "y" typed at the terminal.
ask() {
    local a
    [ "${KISEKI_YES:-}" = 1 ] && return 0
    if ! have_tty; then return 1; fi
    printf '    %s%s%s [y/N] ' "$Q_BOLD" "$1" "$Q_OFF" >/dev/tty
    read -r a </dev/tty || return 1
    case $a in y | Y | yes | YES) return 0 ;; *) return 1 ;; esac
}

# carry_configs OLD NEW EDITED: the user's part of OLD/configs goes into
# NEW/configs. A file the new release does not ship is carried over. One it
# ships and the user changed (a symlink, a file whose hash is not the one
# OLD/CONFIGS.sha256 lists; with no list, any that differs from the new
# copy) stays the user's and the release's copy is written beside it as
# <name>.new, listed in EDITED. An unchanged one takes the release's copy.
# Empty directories are not carried.
carry_configs() {
    local old=$1 new=$2 edited=$3 list=$1/CONFIGS.sha256 f
    : >"$edited"
    while IFS= read -r f; do
        if [ ! -e "$new/$f" ] && [ ! -L "$new/$f" ]; then
            mkdir -p "$new/$(dirname "$f")"
            cp -a "$old/$f" "$new/$f"
            continue
        fi
        # A file where the release has a directory (or the reverse): the
        # old one stays in the old tree only.
        if [ -d "$new/$f" ] && [ ! -L "$new/$f" ] && [ ! -L "$old/$f" ]; then continue; fi
        local changed=1 lh nh
        if [ ! -L "$old/$f" ] && [ ! -L "$new/$f" ] && [ -f "$new/$f" ]; then
            if cmp -s "$old/$f" "$new/$f"; then changed=; fi
            if [ -n "$changed" ]; then
                lh=$(listed_hash "$list" "$f")
                nh=$(sha256_of "$new/$f")
                if [ -n "$lh" ] && [ "$(sha256_of "$old/$f")" = "$lh" ]; then
                    changed= # untouched by the user: the release's copy wins
                elif [ -n "$lh" ] && [ "$nh" = "$lh" ]; then
                    # The user changed it and the release did not: no .new.
                    cp -a "$old/$f" "$new/$f"
                    changed=
                fi
            fi
        fi
        if [ -n "$changed" ]; then
            rm -rf "${new:?}/$f.new"
            mv "$new/$f" "$new/$f.new"
            cp -a "$old/$f" "$new/$f"
            echo "$f.new" >>"$edited"
        fi
    done < <(cd "$old" && find configs \( -type f -o -type l \) | sort)
}

# The value of a RELEASE line's key.
release_field() { sed -n "s/^$2 *//p" "$1" | head -n 1; }

# write_stub CFG DIR: the empty printer config the programs find by
# default: `format-version 1` and an example include, commented out. No
# printer in it: ks-printer check says what to do.
write_stub() {
    mkdir -p "$(dirname "$1")" && cat >"$1" <<EOF
// The Kiseki printer config: ks-printer and the kiseki service read it.
// scripts/install.sh created it empty: no printer is configured yet.
// Include the shipped config of your printer (the files in
// $2/configs/printers/) by removing the // before the include
// line and naming it, and set what differs on your printer below it.
// Boards and included files are also looked for in $2/configs/.
// Then run: ks-printer check
format-version 1

// include "printers/<name>.kdl"
EOF
}

# cfg_is_empty FILE: FILE has no printer in it: comments (`//` lines)
# and blank lines aside, at most a `format-version` line. The stub of any
# installer version or KISEKI_DIR, edited comments included, counts. A
# config the loader also finds empty in other ways (block comments, an
# include that adds nothing) counts as configured: the service starts and
# shows the loader's "no printer is configured yet" error.
cfg_is_empty() {
    [ -f "$1" ] && [ -r "$1" ] || return 1
    awk '
        NR == 1 { sub(/^\357\273\277/, "") }
        /^[ \t\r]*$/ { next }
        /^[ \t]*\/\// { next }
        /^[ \t]*format-version[ \t]+[0-9]+[ \t\r;]*(\/\/.*)?$/ { next }
        { bad = 1; exit }
        END { exit bad }
    ' "$1"
}

# path_step DIR: DIR/bin on PATH in the shell profiles, as rustup does:
# one marked line in each of ~/.profile, ~/.bash_profile, ~/.bashrc that
# exists (~/.profile is created when none does) and in zsh's .zshenv when
# the login shell is zsh or the file exists. A marked line for another
# directory is replaced; a profile that names DIR/bin already is left as
# it is. Appends and in-place rewrites only: a symlinked profile is
# written through. KISEKI_NO_MODIFY_PATH=1 skips it. Sets path_changed
# (main's) when it wrote one. Never fails.
PATH_MARK="# kiseki-install: the Kiseki package's programs on PATH"
path_step() {
    local bin=$1/bin tmp=$2 f files= changed= line
    [ "${KISEKI_NO_MODIFY_PATH:-}" != 1 ] || return 0
    step "Setting up PATH"
    case $bin in
    *[!A-Za-z0-9._/+@,-]*)
        warn "not adding $bin to PATH: the name has characters special to the shell" "add it to your shell profile yourself"
        return 0
        ;;
    esac
    line="case \":\$PATH:\" in *\":$bin:\"*) ;; *) PATH=\"$bin:\$PATH\"; export PATH ;; esac $PATH_MARK"
    for f in "$HOME/.profile" "$HOME/.bash_profile" "$HOME/.bashrc"; do
        [ ! -e "$f" ] || files="$files$f
"
    done
    [ -n "$files" ] || files="$HOME/.profile
"
    f=${ZDOTDIR:-$HOME}/.zshenv
    case ${SHELL:-} in */zsh) files="$files$f
" ;; *) [ ! -e "$f" ] || files="$files$f
" ;; esac
    while IFS= read -r f; do
        [ -n "$f" ] || continue
        if [ -f "$f" ] && grep -qF -- "$PATH_MARK" "$f"; then
            # Ours: the same line once, or rewritten in place.
            if [ "$(grep -cF -- "$PATH_MARK" "$f")" = 1 ] && grep -qxF -- "$line" "$f"; then continue; fi
            awk -v m="$PATH_MARK" -v l="$line" 'index($0, m) { if (!d) print l; d = 1; next } { print }' "$f" >"$tmp/profile" &&
                cat "$tmp/profile" >"$f" || { warn "cannot update $f"; continue; }
        elif [ -f "$f" ] && awk -v b="$bin" '{
                s = $0
                while ((i = index(s, b)) > 0) {
                    if (substr(s, i + length(b), 1) !~ /[A-Za-z0-9._-]/) { f = 1; exit }
                    s = substr(s, i + 1)
                }
            } END { exit !f }' "$f"; then
            continue
        else
            { if [ -s "$f" ] && [ -n "$(tail -c 1 "$f")" ]; then echo; fi; printf '%s\n' "$line"; } >>"$f" ||
                { warn "cannot write $f"; continue; }
        fi
        [ -n "$changed" ] || say "Added $bin in:"
        changed=1
        say "  $f"
    done <<EOF
$files
EOF
    path_changed=$changed
    [ -n "$changed" ] || say "Your shell profiles already have $bin"
    return 0
}

# What a firmware build on this computer needs
# (docs/user/14d-installer.md, "Rust for firmware builds").
# 1.99 is the first with LLVM 23: with LLVM 22 the Sovol Zero toolhead image
# fails its size budget or its stack frame check.
RUST_MIN=1.99
RUST_TARGETS="thumbv6m-none-eabi thumbv7em-none-eabihf thumbv7m-none-eabi"

# version_ge A B: dotted version A is B or newer.
version_ge() { [ "$(printf '%s\n%s\n' "$1" "$2" | sort -V | head -n 1)" = "$2" ]; }

rust_note() {
    say ""
    say "This is optional. A build can take over 10 minutes on a small computer;"
    say "firmware can also be built on another one (user guide, chapter 4a,"
    say "\"Building on another machine\")."
}

# rust_manual TC: the commands that finish the Rust step by hand for the
# toolchain TC.
rust_manual() {
    echo "    rustup toolchain install --profile minimal $1   (or: rustup update $1)" >&2
    echo "    rustup target add --toolchain $1 $RUST_TARGETS" >&2
    echo "    rustup component add --toolchain $1 llvm-tools" >&2
}

# rust_failed WHAT RUSTUP TC: a failed Rust step, and the commands that
# finish it by hand. The install itself is done: not an install failure.
rust_failed() {
    warn "$1 failed; Kiseki itself is installed"
    echo "  To finish the Rust step by hand:" >&2
    [ -n "$2" ] || echo "    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- --profile minimal" >&2
    rust_manual "${3:-stable}"
}

# active_toolchain RUSTUP DIR ERRFILE: the toolchain cargo uses in DIR
# (rustup's override, a rust-toolchain file, else its default): "NAME",
# "NAME missing" when it is named but not installed, nothing when there
# is none. Never installs.
active_toolchain() {
    local out
    if out=$(cd "$2" && RUSTUP_AUTO_INSTALL=0 "$1" show active-toolchain 2>"$3"); then
        printf '%s\n' "$out" | sed -n '1s/[[:space:]].*//p'
    else
        sed -n "s/.*toolchain '\([^']*\)' is not installed.*/\1 missing/p" "$3" 2>/dev/null | head -n 1
    fi
}

# rust_step TMP FWDIR: what a firmware build on this computer needs that
# is missing, for the toolchain ks-fw builds with (the one cargo resolves
# in the package's fw/), and the offer to install it (KISEKI_RUST, else
# KISEKI_YES or the question). Never sudo. Always returns 0.
rust_step() {
    local tmp=$1 fw=$2 nl=$'\n' rustup= tc= v= have= t targets= comp= notc= old= pinned= what= declined=
    local home=${CARGO_HOME:-$HOME/.cargo}
    [ -d "$fw" ] || fw=$(dirname "$fw")
    step "Checking Rust, for building firmware on this computer"
    # A fresh rustup is not on this shell's PATH yet.
    if command -v rustup >/dev/null 2>&1; then rustup=$(command -v rustup)
    elif [ -x "$home/bin/rustup" ]; then rustup=$home/bin/rustup
    fi
    if [ -n "$rustup" ]; then
        tc=$(active_toolchain "$rustup" "$fw" "$tmp/toolchain.err") || tc=
        case $tc in
        '' | *" missing") tc=${tc% missing} notc=1 comp=1 targets=" $RUST_TARGETS" ;;
        *)
            # Only an installed toolchain is run: rustup may install one
            # that is named but missing.
            v=$(RUSTUP_AUTO_INSTALL=0 "$rustup" run "$tc" rustc --version 2>/dev/null | sed -n 's/^rustc \([0-9][0-9.]*\).*/\1/p') || v=
            have=$(RUSTUP_AUTO_INSTALL=0 "$rustup" target list --installed --toolchain "$tc" 2>/dev/null) || have=
            RUSTUP_AUTO_INSTALL=0 "$rustup" component list --installed --toolchain "$tc" 2>/dev/null | grep -q '^llvm-tools' || comp=1
            for t in $RUST_TARGETS; do
                printf '%s\n' "$have" | grep -qx "$t" || targets="$targets $t"
            done
            if [ -z "$v" ] || ! version_ge "$v" "$RUST_MIN"; then
                case $tc in stable | stable-*) old=1 ;; *) pinned=1 ;; esac
            fi
            ;;
        esac
    else
        notc=1 comp=1 targets=" $RUST_TARGETS"
    fi
    if [ -n "$pinned" ]; then
        # Not a channel an update brings to $RUST_MIN: the user chooses.
        warn "the active Rust toolchain, $tc, is older than $RUST_MIN" "switch to stable (rustup default stable, or remove the override), then run:"
        rust_manual stable
        declined=1
    else
        # One line per missing part.
        [ -n "$rustup" ] || what="rustup$nl"
        if [ -n "$notc" ] && [ -z "$tc" ]; then what="${what}Rust $RUST_MIN or newer (stable)$nl"
        elif [ -n "$notc" ]; then what="${what}the toolchain $tc$nl"
        fi
        [ -z "$old" ] || what="${what}Rust $RUST_MIN or newer ($tc is ${v:-of unknown version})$nl"
        for t in $targets; do what="${what}the target $t$nl"; done
        [ -z "$comp" ] || what="${what}the llvm-tools component$nl"
        [ -n "$what" ] || good "Everything a firmware build needs from Rust is installed"
    fi
    if [ -n "$what" ]; then
        local go=
        say "Missing${tc:+ for the toolchain $tc}:"
        while IFS= read -r t; do say "  $t"; done <<<"${what%"$nl"}"
        case ${KISEKI_RUST:-} in
        yes) go=1 ;;
        no) rust_note ;;
        *)
            rust_note
            if ask "Install these now with rustup, into your home directory?"; then go=1; fi
            ;;
        esac
        if [ -z "$go" ]; then
            say "Not installed. To be asked again, run the installer with KISEKI_FORCE=1"
            declined=1
        else
            rust_install || declined=1
        fi
    fi
    if ! command -v cargo >/dev/null 2>&1 && [ -x "$home/bin/cargo" ]; then
        warn "cargo is in $home/bin, which is not on PATH here" "open a new shell, or run: . \"$home/env\""
    fi
    if [ -z "$declined" ] && ! command -v cc >/dev/null 2>&1; then
        if [ "$(uname -s)" = Darwin ]; then t="xcode-select --install"
        else t="apt install build-essential, or your distribution's gcc"
        fi
        warn "a firmware build also needs a C compiler (cc), not found here" "$t"
    fi
    return 0
}

# rust_install: rust_step's installing part, on its locals. Fails (after
# saying what and how to finish by hand) when a step fails. Toolchains get
# rustup's minimal profile: no rust-docs, which is large, clippy or rustfmt.
rust_install() {
    if [ -z "$rustup" ]; then
        say "Downloading the rustup installer from https://sh.rustup.rs"
        fetch https://sh.rustup.rs "$tmp/rustup-init.sh" || { rust_failed "downloading the rustup installer" ""; return 1; }
        sh "$tmp/rustup-init.sh" -y --profile minimal --default-toolchain stable || { rust_failed "the rustup installer" ""; return 1; }
        rustup=$home/bin/rustup
        [ -x "$rustup" ] || { rust_failed "the rustup installer (no $rustup after it)" ""; return 1; }
        tc=$(active_toolchain "$rustup" "$fw" "$tmp/toolchain.err") || tc=
        case $tc in '' | *" missing") tc=stable ;; esac
    elif [ -n "$notc" ] && [ -z "$tc" ]; then
        say "Installing the stable toolchain and making it the default"
        "$rustup" toolchain install --profile minimal stable || { rust_failed "rustup toolchain install stable" "$rustup" stable; return 1; }
        "$rustup" default stable || { rust_failed "rustup default stable" "$rustup" stable; return 1; }
        tc=$(active_toolchain "$rustup" "$fw" "$tmp/toolchain.err") || tc=
        case $tc in '' | *" missing") tc=stable ;; esac
    elif [ -n "$notc" ]; then
        "$rustup" toolchain install --profile minimal "$tc" || { rust_failed "rustup toolchain install $tc" "$rustup" "$tc"; return 1; }
    elif [ -n "$old" ]; then
        say "Running rustup update $tc"
        "$rustup" update "$tc" || { rust_failed "rustup update $tc" "$rustup" "$tc"; return 1; }
    fi
    if [ -n "$targets" ]; then
        # shellcheck disable=SC2086 # the list splits into targets
        "$rustup" target add --toolchain "$tc" $targets || { rust_failed "rustup target add" "$rustup" "$tc"; return 1; }
    fi
    if [ -n "$comp" ]; then
        "$rustup" component add --toolchain "$tc" llvm-tools || { rust_failed "rustup component add llvm-tools" "$rustup" "$tc"; return 1; }
    fi
    good "Rust for firmware builds is installed (toolchain $tc)"
}

# fw_deps_step: offers the release's fw-deps package, the crates.io sources
# of fw/, and unpacks it into the installed tree (KISEKI_FW_DEPS, else
# KISEKI_YES or the question). On main's locals. Always returns 0: the
# install is done without it.
fw_deps_step() {
    local go= deps=kiseki-$tag-fw-deps.tar.gz new=$tmp/kiseki
    # Releases up to v0.2.0 have them in the package.
    [ ! -d "$dir/fw/vendor" ] || return 0
    step "Sources for building firmware offline"
    say "Optional: without them, a firmware build on this computer downloads what"
    say "it needs. Firmware built on another machine does not need them here."
    say "The download is about 40 MB. Unpacked they take about 400 MB on disk, and"
    say "unpacking may take a while on a slow drive."
    case ${KISEKI_FW_DEPS:-} in
    yes) go=1 ;;
    no) ;;
    *) if ask "Download them now?"; then go=1; fi ;;
    esac
    if [ -z "$go" ]; then
        say "Not downloaded. To be asked again, run the installer with KISEKI_FORCE=1"
        return 0
    fi
    rm -rf "$tmp/pkg.tar.gz" "$new"
    download "$base/$tag" "$deps" "$tmp" || return 0
    say "Unpacking"
    unpack "$tmp/pkg.tar.gz" "$tmp" || return 0
    if [ ! -d "$new/fw/vendor" ] || [ ! -f "$new/.cargo/config.toml" ]; then
        fail "bad package: no fw/vendor or .cargo/config.toml; $G_KEPT"
        return 0
    fi
    # The config last: it is what has cargo use fw/vendor.
    if mkdir -p "$dir/.cargo" && mv "$new/fw/vendor" "$dir/fw/vendor" &&
        mv -f "$new/.cargo/config.toml" "$dir/.cargo/config.toml"; then
        good "Firmware builds on this computer need no network now"
    else
        fail "cannot move the sources into $dir; $G_KEPT"
    fi
    return 0
}

main() {
    case ${1:-} in
    -h | --help) usage; return 0 ;;
    '') ;;
    *) usage >&2; return 2 ;;
    esac

    colours
    printf '%sKiseki installer%s\n' "$BOLD" "$OFF"
    [ -n "${HOME:-}" ] || die "HOME is not set"
    case ${KISEKI_RUST:-} in '' | yes | no) ;; *) die "KISEKI_RUST is yes or no" ;; esac
    case ${KISEKI_FW_DEPS:-} in '' | yes | no) ;; *) die "KISEKI_FW_DEPS is yes or no" ;; esac
    case ${KISEKI_SERVICE:-} in '' | yes | no) ;; *) die "KISEKI_SERVICE is yes or no" ;; esac
    command -v curl >/dev/null 2>&1 || command -v wget >/dev/null 2>&1 ||
        die "curl or wget is needed"
    command -v sha256sum >/dev/null 2>&1 || command -v shasum >/dev/null 2>&1 ||
        die "sha256sum or shasum is needed, to check the download"
    local os arch target
    os=$(uname -s) arch=$(uname -m)
    case $os-$arch in
    Linux-x86_64) target=x86_64-unknown-linux-gnu.2.31 ;;
    Linux-aarch64 | Linux-arm64) target=aarch64-unknown-linux-gnu.2.31 ;;
    Darwin-arm64) target=aarch64-apple-darwin ;;
    *) die "no release package for $os $arch" ;;
    esac
    if [ "$os" = Linux ]; then
        local g
        g=$(getconf GNU_LIBC_VERSION 2>/dev/null | sed -n 's/^glibc //p') || g=
        if [ -z "$g" ]; then
            warn "this is not glibc: the programs need glibc 2.31 or newer and may not run"
        elif [ "$(printf '%s\n2.31\n' "$g" | sort -V | head -n 1)" != 2.31 ]; then
            warn "glibc $g is older than 2.31: the programs may not run"
        fi
    fi

    if [ "$(id -u)" = 0 ]; then
        warn "running as root, which Kiseki does not need" "run the installer as the user who will run the printer"
    fi

    local tag=${KISEKI_VERSION:-}
    if [ -z "$tag" ]; then
        tag=$(latest_tag) || die "cannot find the latest release" "check the network, or set KISEKI_VERSION"
    fi
    case $tag in '' | *[!A-Za-z0-9._+-]*) die "bad version: $tag" ;; esac
    local dir=${KISEKI_DIR:-$HOME/kiseki}
    case $dir in /*) ;; *) die "KISEKI_DIR must be an absolute path" ;; esac
    while [ "${dir%/}" != "$dir" ]; do dir=${dir%/}; done
    [ -n "$dir" ] || die "KISEKI_DIR is /"
    case /$dir/ in */./* | */../*) die "KISEKI_DIR must not have . or .. components" ;; esac
    local prev=$dir.prev parent
    parent=$(dirname "$dir")

    # Refuse before downloading what cannot be installed over.
    local old_id=
    if [ -e "$dir" ] || [ -L "$dir" ]; then
        if [ -L "$dir" ] || [ ! -f "$dir/RELEASE" ] || [ ! -f "$dir/bin/ks-printer" ]; then
            die "$dir exists and is not a Kiseki release install; nothing was changed" "install somewhere else with KISEKI_DIR"
        fi
        old_id=$(release_field "$dir/RELEASE" id)
        if [ "$old_id" = "$tag" ] && [ "${KISEKI_FORCE:-}" != 1 ]; then
            good "$tag is already installed in $dir"
            say "To install it again, run the installer with KISEKI_FORCE=1"
            return 0
        fi
        # An upgrade replaces $prev: only if it is one of ours.
        if [ -e "$prev" ] || [ -L "$prev" ]; then
            if [ -L "$prev" ] || [ ! -f "$prev/RELEASE" ] || [ ! -f "$prev/bin/ks-printer" ]; then
                die "$prev exists and is not a Kiseki release install; nothing was changed" "an upgrade would replace it: move it away and run again"
            fi
        fi
    fi

    say "release    $BOLD$tag$OFF"
    say "directory  $BOLD$dir$OFF"
    if [ -n "$old_id" ]; then say "replaces   $old_id"; fi

    mkdir -p "$parent"
    local tmp asset base=${KISEKI_BASE:-https://github.com/vvuk/kiseki/releases/download}
    trap finish EXIT
    tmp=$(mktemp -d "$parent/.kiseki-install.XXXXXX")
    G_TMP=$tmp G_DIR=$dir G_PREV=$prev
    trap 'exit 130' INT
    trap 'exit 129' HUP
    trap 'exit 143' TERM
    trap 'exit 141' PIPE
    asset=kiseki-$tag-$target.tar.gz
    step "Downloading"
    download "$base/$tag" "$asset" "$tmp" || { G_DIED=1; exit 1; }

    step "Unpacking"
    say "This can take a few minutes on a slow SD or eMMC card"
    unpack "$tmp/pkg.tar.gz" "$tmp" || { G_DIED=1; exit 1; }
    local new=$tmp/kiseki
    [ -f "$new/RELEASE" ] && [ -x "$new/bin/ks-printer" ] && [ ! -L "$new/RELEASE" ] ||
        die "bad package: no kiseki/RELEASE or bin/ks-printer"
    [ "$(release_field "$new/RELEASE" id)" = "$tag" ] &&
        [ "$(release_field "$new/RELEASE" target)" = "$target" ] ||
        die "bad package: RELEASE does not say $tag, $target"
    good "Unpacked"

    # A running service: stopping it cancels a print.
    step "Installing"
    local sysctl=${KISEKI_SYSTEMCTL:-systemctl} have_sd= sd_rc=0
    G_SYSCTL=$sysctl
    if [ "$os" = Linux ] && command -v "$sysctl" >/dev/null 2>&1; then
        # is-active: 0 active, 3 inactive (4: no such unit); anything else
        # is no reachable user manager (no session bus: ssh without a
        # login session, sudo).
        "$sysctl" --user is-active --quiet kiseki.service 2>/dev/null || sd_rc=$?
        case $sd_rc in
        0)
            have_sd=1
            say "The kiseki service is running. Stopping it cancels a print."
            ask "Stop it for the upgrade?" ||
                die "the kiseki service is running; nothing was changed" "stop it, or answer yes (KISEKI_YES=1), and run again"
            # Set first: an interrupted or failed stop may still stop it.
            G_RESTART=1
            "$sysctl" --user stop kiseki.service || die "cannot stop the kiseki service"
            ;;
        3 | 4) have_sd=1 ;;
        *) warn "cannot reach the systemd user manager: the service is skipped" "log in as this user, or try XDG_RUNTIME_DIR=/run/user/\$(id -u)" ;;
        esac
    fi
    if command -v pgrep >/dev/null 2>&1 && pgrep -u "$(id -u)" -f '/bin/ks-printer serve' >/dev/null 2>&1; then
        warn "a ks-printer serve started by hand is still running the old programs" "stop it and start it again"
    fi

    if [ -n "$old_id" ]; then
        # The user's configs go into the new tree first; the old one is
        # untouched until the two renames. Saved images and the firmware
        # build cache live in the data directory ($KISEKI_DATA, else
        # ~/.local/share/kiseki), outside the tree: nothing else to carry.
        if [ -d "$dir/configs" ]; then
            carry_configs "$dir" "$new" "$tmp/edited"
        fi
        # $prev was checked above to be one of ours (or absent).
        if [ -e "$prev" ]; then
            say "Removing the install before this one, $prev"
            rm -rf "$prev"
        fi
        G_SWAP=1
        mv "$dir" "$prev" || die "cannot move $dir to $prev"
        mv "$new" "$dir" || { mv "$prev" "$dir"; die "cannot move the new tree in; old one restored"; }
        G_SWAP=
        good "Upgraded $old_id to $tag"
        say "The old install is in $prev until the next upgrade"
        if [ -s "$tmp/edited" ]; then
            say "Configs you changed were kept. The release's copies are beside them:"
            sed 's/^/      /' "$tmp/edited"
        fi
    else
        mv "$new" "$dir"
        good "Installed Kiseki $tag"
    fi
    G_INSTALLED=1 G_KEPT="Kiseki itself is installed"

    # The printer config the programs find by default (ks-printer's
    # lookup, kiseki_config::lookup): an empty one when there is none, on
    # every platform; an existing file or symlink is never touched.
    # `empty`: no printer in it (cfg_is_empty: the stub of any run, or a
    # file with nothing but `format-version`); the service is not started
    # on it.
    local cfgdir cfg empty=
    case ${XDG_CONFIG_HOME:-} in /*) cfgdir=$XDG_CONFIG_HOME ;; *) cfgdir=$HOME/.config ;; esac
    cfg=$cfgdir/kiseki/printer.kdl
    if [ ! -e "$cfg" ] && [ ! -L "$cfg" ]; then
        if write_stub "$cfg" "$dir"; then
            empty=1
            say "Created an empty printer config: $cfg"
        else
            warn "cannot create $cfg" "write your printer config there"
        fi
    elif cfg_is_empty "$cfg"; then
        empty=1
        say "The printer config has no printer in it yet: $cfg"
    fi

    local path_changed=
    path_step "$dir" "$tmp"
    service_step

    # The steps for firmware builds come last: a long download cannot
    # leave the rest undone.
    rust_step "$tmp" "$dir/fw"
    fw_deps_step

    step "Done"
    good "Kiseki $tag is installed in $dir"
    if [ -n "$path_changed" ]; then say "Open a new shell to get the updated PATH"; fi
    if [ -n "$empty" ]; then
        say "Add your printer to $cfg"
        say "Then check it: $dir/bin/ks-printer check"
    fi
    return 0
}

# service_step: installs the systemd user unit, then enables it, each after
# its own question (KISEKI_SERVICE answers both), and starts a service that
# was stopped for the upgrade. On main's locals.
service_step() {
    step "Setting up the service"
    if [ -z "$have_sd" ]; then
        if [ "$sd_rc" != 0 ]; then say "Skipped"
        else say "Skipped: there is no systemd here"
        fi
        say "To run the printer: $dir/bin/ks-printer serve"
        return 0
    fi
    local unit data
    # The data directory as the programs resolve it (kiseki_config
    # data_dir), written into the unit: the systemd user manager reads no
    # shell profile, and the daemon must keep its latch where a one-shot
    # from this shell looks.
    if [ -n "${KISEKI_DATA:-}" ]; then data=$KISEKI_DATA
    elif [ -n "${XDG_DATA_HOME:-}" ]; then data=$XDG_DATA_HOME/kiseki
    else data=$HOME/.local/share/kiseki
    fi
    case $data in /*) ;; *) data=$PWD/$data ;; esac
    unit=$cfgdir/systemd/user/kiseki.service
    # An existing unit (file or symlink, this script's or not) is never
    # rewritten, like printer.kdl: an upgrade keeps it as it is.
    local have_unit= new_unit= state= ready= enabled=
    if [ -z "$empty" ] && [ -f "$cfg" ]; then ready=1; fi
    if [ -e "$unit" ] || [ -L "$unit" ]; then
        have_unit=1
        say "Kept the existing unit: $unit"
    elif [ -z "${KISEKI_SERVICE:-}" ] && [ -z "$G_RESTART" ]; then
        say "A systemd user service can run the printer in the background."
    fi
    if [ -z "$have_unit" ]; then
        if [ "${KISEKI_SERVICE:-}" = yes ] ||
            { [ -z "${KISEKI_SERVICE:-}" ] && [ -z "$G_RESTART" ] && ask "Install the service?"; }; then
            case $dir$cfg$data in
            *[[:space:]%\$\\\"\']*) die "Kiseki is installed, but the service cannot be: a path has white space or one of % \$ \\ \" '" "the paths are $dir, $cfg and $data" ;;
            esac
            mkdir -p "$(dirname "$unit")"
            cat >"$unit" <<EOF
# Written by scripts/install.sh. An upgrade leaves this file as it is;
# remove it to have the next install write a new one.
# The config is the file named by KISEKI_CONFIG below, the one that was
# looked for when this was written (ks-printer's default lookup); boards
# and included files are also looked for in $dir/configs.
# The daemon needs access to the serial devices (group dialout or uucp);
# \`loginctl enable-linger \$USER\` starts it without a login.
[Unit]
Description=Kiseki printer daemon
After=network.target

[Service]
Type=simple
WorkingDirectory=$dir
Environment=KISEKI_CONFIG=$cfg
# The data directory (print files, latch, tokens, firmware builds) this
# script resolved; a shell that runs ks-printer or ks-fw must see the same.
Environment=KISEKI_DATA=$data
ExecStart=$dir/bin/ks-printer serve
# SIGTERM cancels a job and shuts the machine down (heaters off).
KillSignal=SIGTERM
TimeoutStopSec=15
# Never resumes a job; comes up with heaters off and motors released.
Restart=on-failure
RestartSec=5
LimitRTPRIO=50

[Install]
WantedBy=default.target
EOF
            "$sysctl" --user daemon-reload
            have_unit=1 new_unit=1
            good "Installed $unit"
        elif [ -z "$G_RESTART" ]; then
            say "Not installed. To be asked again, run the installer with KISEKI_FORCE=1"
        fi
    fi

    if [ -n "$have_unit" ] && [ "${KISEKI_SERVICE:-}" != no ]; then
        if [ "${KISEKI_SERVICE:-}" = yes ]; then
            enabled=1
        elif [ -n "$G_RESTART" ]; then
            : # in use as it is: started again below
        else
            state=$("$sysctl" --user is-enabled kiseki.service 2>/dev/null) || true
            [ -z "$new_unit" ] || state=disabled
        fi
        case $state in
        '') ;;
        enabled)
            if [ -n "$ready" ]; then say "The service is enabled, and not running. To start it:"
            else say "The service is enabled. Once your printer is configured, start it:"
            fi
            say "  systemctl --user start kiseki"
            ;;
        disabled)
            if [ -z "$new_unit" ] && [ "${KISEKI_YES:-}" = 1 ]; then
                : # disabled by the user: only an answer typed now enables it
            elif [ -n "$ready" ]; then
                say "Enabled, the service starts by itself when you log in."
                if ask "Enable the service, and start it now?"; then enabled=1; fi
            else
                say "Enabled, the service starts by itself when you log in. It is not"
                say "started now, because no printer is configured yet."
                if ask "Enable the service?"; then enabled=1; fi
            fi
            if [ -z "$enabled" ]; then
                say "Not enabled. To enable and start it later:"
                say "  systemctl --user enable --now kiseki"
            fi
            ;;
        *) say "The service is $state: left as it is" ;; # masked, static, linked
        esac
    fi
    if [ -n "$enabled" ]; then
        if [ -n "$ready" ]; then
            if "$sysctl" --user enable --now kiseki.service; then
                G_RESTART=
                good "Service enabled and started"
            else
                enabled=
            fi
        elif ! "$sysctl" --user enable kiseki.service; then
            enabled=
        elif [ -n "$G_RESTART" ] && [ -z "$empty" ]; then
            good "Service enabled"
        else
            good "Service enabled, not started"
            say "Once your printer is configured in $cfg:"
            say "  systemctl --user start kiseki"
        fi
        if [ -z "$enabled" ]; then
            warn "cannot enable or start the service; Kiseki itself is installed" "systemctl --user status kiseki"
        elif [ ! -e "/var/lib/systemd/linger/$(id -un)" ]; then
            say "To have it start at boot, without a login:"
            say "  loginctl enable-linger"
        fi
    fi
    # LimitRTPRIO in a user unit cannot go above the user manager's own
    # limit, which pam_limits sets when the manager starts. Said for a
    # service just enabled, enabled before, or in use.
    if { [ -n "$enabled$G_RESTART" ] || [ "$state" = enabled ]; } &&
        [ "$("$sysctl" --user show --property=DefaultLimitRTPRIO --value 2>/dev/null)" = 0 ]; then
        say "To let its motion and link threads run at real-time priority, run this,"
        say "then restart the computer:"
        say "  echo '$(id -un) - rtprio 50' | sudo tee /etc/security/limits.d/kiseki.conf"
    fi
    if [ -n "$G_RESTART" ] && [ -n "$empty" ]; then
        G_RESTART=
        if [ -z "$enabled" ]; then
            warn "service not started again: no printer is configured" "configure it in $cfg, then: systemctl --user start kiseki"
        fi
    elif [ -n "$G_RESTART" ]; then
        "$sysctl" --user start kiseki.service
        G_RESTART=
        good "Service started again"
    fi
    return 0
}

main "$@"
