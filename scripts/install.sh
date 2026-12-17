#!/usr/bin/env bash
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# Installs (or upgrades) a Kiseki release package into ~/kiseki:
#   curl -fsSL https://raw.githubusercontent.com/vvuk/kiseki/main/scripts/install.sh | bash
# docs/user/01-getting-started.md "Installing from a release package".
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
  KISEKI_SERVICE   yes|no: install the systemd user unit, without asking
  KISEKI_RUST      yes|no: install what a firmware build on this computer
                   needs (rustup, Rust, targets), without asking
  KISEKI_YES=1     answer every question yes
  KISEKI_FORCE=1   reinstall the version that is already installed
  KISEKI_NO_MODIFY_PATH=1
                   leave the shell profiles alone (by default the
                   package's bin/ is put on PATH in ~/.profile,
                   ~/.bash_profile, ~/.bashrc and, for zsh, ~/.zshenv)
  KISEKI_BASE      URL of the directory that holds <tag>/<package>
                   (default: https://github.com/vvuk/kiseki/releases/download)

Without a terminal every question is answered no. A printer config is
created (empty) at ~/.config/kiseki/printer.kdl when there is none. An
existing systemd unit (~/.config/systemd/user/kiseki.service) is never
rewritten: remove it to have the next install write a new one.
EOF
}

# State the EXIT trap needs (main's locals are gone when it runs on a
# normal return).
G_TMP= G_DIED= G_RESTART= G_SYSCTL= G_SWAP= G_DIR= G_PREV= G_RUST=

die() { echo "install: $*" >&2; G_DIED=1; exit 1; }
say() { echo "$*"; }

# Runs on every exit, also after INT, HUP and TERM: undoes a half-done
# swap, starts the service again if the installer stopped it and did not
# get as far as starting it, removes the temp dir.
finish() {
    local rc=$?
    trap - EXIT
    if [ -n "$G_SWAP" ] && [ ! -e "$G_DIR" ] && [ -e "$G_PREV" ]; then
        mv "$G_PREV" "$G_DIR" && echo "install: interrupted: the old tree is back in $G_DIR" >&2
    fi
    [ -z "$G_TMP" ] || rm -rf "$G_TMP"
    if [ "$rc" != 0 ] && [ -n "$G_RUST" ]; then
        echo "install: the Rust step was interrupted; Kiseki itself is installed" >&2
    elif [ "$rc" != 0 ] && [ -z "$G_DIED" ]; then
        echo "install: failed (exit status $rc); see the message above" >&2
    fi
    if [ -n "$G_RESTART" ] && [ "$rc" != 0 ]; then
        echo "install: starting the kiseki service again" >&2
        "$G_SYSCTL" --user start kiseki.service ||
            echo "install: cannot start it: run systemctl --user start kiseki" >&2
    fi
    exit "$rc"
}

# The SHA-256 of a file (sha256sum on Linux, shasum on macOS).
sha256_of() {
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" | cut -d' ' -f1
    else
        shasum -a 256 "$1" | cut -d' ' -f1
    fi
}

# listed_hash LIST PATH: the hash CONFIGS.sha256 lists for PATH.
listed_hash() {
    [ -f "$1" ] || return 0
    awk -v p="$2" '{ h = $1; sub(/^[^ ]+  /, ""); if ($0 == p) { print h; exit } }' "$1"
}

# Fetch URL to FILE (or stdout when FILE is -).
fetch() {
    if command -v curl >/dev/null 2>&1; then
        curl -fsSL -o "$2" "$1"
    else
        wget -q -O "$2" "$1"
    fi
}

# The tag the latest release redirects to.
latest_tag() {
    local url=https://github.com/vvuk/kiseki/releases/latest loc
    if command -v curl >/dev/null 2>&1; then
        loc=$(curl -fsSLI -o /dev/null -w '%{url_effective}' "$url") || return 1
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
    printf 'install: %s [y/N] ' "$1" >/dev/tty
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
# written through. KISEKI_NO_MODIFY_PATH=1 skips it. Never fails.
PATH_MARK="# kiseki-install: the Kiseki package's programs on PATH"
path_step() {
    local bin=$1/bin tmp=$2 f files= changed= line
    [ "${KISEKI_NO_MODIFY_PATH:-}" != 1 ] || return 0
    case $bin in
    *[!A-Za-z0-9._/+@,-]*)
        say "not adding $bin to PATH in your shell profile: its name has characters that are special to the shell; add it yourself"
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
                cat "$tmp/profile" >"$f" || { echo "install: warning: cannot update $f" >&2; continue; }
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
                { echo "install: warning: cannot write $f" >&2; continue; }
        fi
        changed="$changed $f"
    done <<EOF
$files
EOF
    if [ -n "$changed" ]; then
        f=${changed# }
        say "added $bin on PATH in:$changed"
        say "  open a new shell (or run: . ${f%% *}) to run ks-printer, ks-fw and ks by name"
    fi
    return 0
}

# What a firmware build on this computer needs
# (docs/user/01-getting-started.md, "Building firmware on the printer's
# computer").
RUST_MIN=1.95
RUST_TARGETS="thumbv6m-none-eabi thumbv7em-none-eabihf thumbv7m-none-eabi"

# version_ge A B: dotted version A is B or newer.
version_ge() { [ "$(printf '%s\n%s\n' "$1" "$2" | sort -V | head -n 1)" = "$2" ]; }

rust_note() {
    say "Firmware builds can take more than 10 minutes on small computers."
    say ""
    say "It's possible to say no here and then build the firmware on a Linux"
    say "or macOS machine using Kiseki's remote-build mechanism."
    say "See section 5 in the user manual (Flashing) for more information."
    echo ""
}

# rust_manual TC: the commands that finish the Rust step by hand for the
# toolchain TC.
rust_manual() {
    echo "install:   rustup toolchain install $1   (or: rustup update $1)" >&2
    echo "install:   rustup target add --toolchain $1 $RUST_TARGETS" >&2
    echo "install:   rustup component add --toolchain $1 llvm-tools" >&2
}

# rust_failed WHAT RUSTUP TC: a failed Rust step, and the commands that
# finish it by hand. The install itself is done: not an install failure.
rust_failed() {
    echo "install: $1 failed; Kiseki itself is installed. To finish the Rust step by hand:" >&2
    [ -n "$2" ] || echo "install:   curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh" >&2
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
    local tmp=$1 fw=$2 rustup= tc= v= have= t targets= comp= notc= old= pinned= what= declined=
    local home=${CARGO_HOME:-$HOME/.cargo}
    [ -d "$fw" ] || fw=$(dirname "$fw")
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
        say "Kiseki builds with the Rust toolchain $tc (rustup's active toolchain in $fw)"
        say "  which is Rust ${v:-of unknown version}, older than $RUST_MIN"
        say "Switch to stable (rustup default stable, or remove the override that selects $tc)"
        say "then run:"
        rust_manual stable
        declined=1
    else
        [ -n "$rustup" ] || what="rustup, "
        if [ -n "$notc" ] && [ -z "$tc" ]; then what="${what}Rust $RUST_MIN or newer (stable), "
        elif [ -n "$notc" ]; then what="${what}the Rust toolchain $tc (not installed), "
        fi
        [ -z "$old" ] || what="${what}Rust $RUST_MIN or newer (the toolchain $tc is ${v:-of unknown version}), "
        [ -z "$targets" ] || what="${what}the targets${targets}, "
        [ -z "$comp" ] || what="${what}the llvm-tools component, "
        what=${what%, }
    fi
    if [ -n "$what" ]; then
        local go= noted=
        case ${KISEKI_RUST:-} in
        yes) go=1 ;;
        no) ;;
        *)
            if [ "${KISEKI_YES:-}" = 1 ]; then
                go=1
            elif have_tty; then
                echo ""
                say "Kiseki requires a Rust toolchain to be available. One or more components are missing:"
                say "${what}"
                echo ""
                rust_note
                noted=1
                ask "install now via rustup (into your home directory, no sudo)?" && go=1
            fi
            ;;
        esac
        if [ -z "$go" ]; then
            [ -n "$noted" ] || { say "a firmware build on this computer needs: $what"; rust_note; }
            declined=1
        else
            rust_install || declined=1
        fi
    fi
    if ! command -v cargo >/dev/null 2>&1 && [ -x "$home/bin/cargo" ]; then
        say "cargo is in $home/bin, which is not on PATH here (ks-fw runs cargo from PATH): open a new shell, or run: . \"$home/env\" (and add that line to your shell profile if a new shell does not have it)"
    fi
    if [ -z "$declined" ] && ! command -v cc >/dev/null 2>&1; then
        if [ "$(uname -s)" = Darwin ]; then
            say "a firmware build also needs a C compiler (cc), not found here: install it (xcode-select --install)"
        else
            say "a firmware build also needs a C compiler (cc), not found here: install it (apt install build-essential, or your distribution's gcc)"
        fi
    fi
    return 0
}

# rust_install: rust_step's installing part, on its locals. Fails (after
# saying what and how to finish by hand) when a step fails.
rust_install() {
    say "installing for firmware builds: $what"
    if [ -z "$rustup" ]; then
        say "downloading the rustup installer (https://sh.rustup.rs)"
        fetch https://sh.rustup.rs "$tmp/rustup-init.sh" || { rust_failed "downloading the rustup installer" ""; return 1; }
        sh "$tmp/rustup-init.sh" -y --default-toolchain stable || { rust_failed "the rustup installer" ""; return 1; }
        rustup=$home/bin/rustup
        [ -x "$rustup" ] || { rust_failed "the rustup installer (no $rustup after it)" ""; return 1; }
        tc=$(active_toolchain "$rustup" "$fw" "$tmp/toolchain.err") || tc=
        case $tc in '' | *" missing") tc=stable ;; esac
    elif [ -n "$notc" ] && [ -z "$tc" ]; then
        say "no Rust toolchain is active: running rustup default stable"
        "$rustup" default stable || { rust_failed "rustup default stable" "$rustup" stable; return 1; }
        tc=$(active_toolchain "$rustup" "$fw" "$tmp/toolchain.err") || tc=
        case $tc in '' | *" missing") tc=stable ;; esac
    elif [ -n "$notc" ]; then
        "$rustup" toolchain install "$tc" || { rust_failed "rustup toolchain install $tc" "$rustup" "$tc"; return 1; }
    elif [ -n "$old" ]; then
        say "the toolchain $tc is Rust ${v:-of unknown version}, older than $RUST_MIN: running rustup update $tc"
        "$rustup" update "$tc" || { rust_failed "rustup update $tc" "$rustup" "$tc"; return 1; }
    fi
    if [ -n "$targets" ]; then
        # shellcheck disable=SC2086 # the list splits into targets
        "$rustup" target add --toolchain "$tc" $targets || { rust_failed "rustup target add" "$rustup" "$tc"; return 1; }
    fi
    if [ -n "$comp" ]; then
        "$rustup" component add --toolchain "$tc" llvm-tools || { rust_failed "rustup component add llvm-tools" "$rustup" "$tc"; return 1; }
    fi
    say "Rust for firmware builds is installed (toolchain $tc)"
}

main() {
    case ${1:-} in
    -h | --help) usage; return 0 ;;
    '') ;;
    *) usage >&2; return 2 ;;
    esac

    [ -n "${HOME:-}" ] || die "HOME is not set"
    case ${KISEKI_RUST:-} in '' | yes | no) ;; *) die "KISEKI_RUST is yes or no" ;; esac
    command -v curl >/dev/null 2>&1 || command -v wget >/dev/null 2>&1 ||
        die "needs curl or wget"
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
            echo "install: warning: this is not glibc (musl?); the programs are built for glibc 2.31 or newer and may not run" >&2
        elif [ "$(printf '%s\n2.31\n' "$g" | sort -V | head -n 1)" != 2.31 ]; then
            echo "install: warning: glibc $g is older than 2.31; the programs may not run" >&2
        fi
    fi

    local tag=${KISEKI_VERSION:-}
    if [ -z "$tag" ]; then
        tag=$(latest_tag) || die "cannot find the latest release (set KISEKI_VERSION)"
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
            die "$dir exists and is not a Kiseki release package install (a deploy tree or checkout?); left untouched"
        fi
        old_id=$(release_field "$dir/RELEASE" id)
        if [ "$old_id" = "$tag" ] && [ "${KISEKI_FORCE:-}" != 1 ]; then
            say "$tag is already installed in $dir (KISEKI_FORCE=1 reinstalls)"
            return 0
        fi
        # An upgrade replaces $prev: only if it is one of ours.
        if [ -e "$prev" ] || [ -L "$prev" ]; then
            if [ -L "$prev" ] || [ ! -f "$prev/RELEASE" ] || [ ! -f "$prev/bin/ks-printer" ]; then
                die "$prev exists and is not a Kiseki release install; an upgrade would replace it. Move it away and run again; nothing was changed"
            fi
        fi
    fi

    mkdir -p "$parent"
    local tmp asset
    trap finish EXIT
    tmp=$(mktemp -d "$parent/.kiseki-install.XXXXXX")
    G_TMP=$tmp G_DIR=$dir G_PREV=$prev
    trap 'exit 130' INT
    trap 'exit 129' HUP
    trap 'exit 143' TERM
    asset=kiseki-$tag-$target.tar.gz
    say "downloading $asset"
    fetch "${KISEKI_BASE:-https://github.com/vvuk/kiseki/releases/download}/$tag/$asset" "$tmp/pkg.tar.gz" ||
        die "download failed"

    # Only kiseki/..., nothing absolute, no "..".
    local list m
    list=$(tar -tzf "$tmp/pkg.tar.gz") || die "not a tar.gz archive"
    while IFS= read -r m; do
        case $m in
        kiseki | kiseki/*) ;;
        *) die "bad package: member outside kiseki/: $m" ;;
        esac
        case /$m/ in */../*) die "bad package: member with '..': $m" ;; esac
    done <<<"$list"
    tar -xzf "$tmp/pkg.tar.gz" -C "$tmp" || die "unpacking failed"
    local new=$tmp/kiseki
    [ -f "$new/RELEASE" ] && [ -x "$new/bin/ks-printer" ] && [ ! -L "$new/RELEASE" ] ||
        die "bad package: no kiseki/RELEASE or bin/ks-printer"
    [ "$(release_field "$new/RELEASE" id)" = "$tag" ] &&
        [ "$(release_field "$new/RELEASE" target)" = "$target" ] ||
        die "bad package: RELEASE does not say $tag, $target"

    # A running service: stopping it cancels a print.
    local sysctl=${KISEKI_SYSTEMCTL:-systemctl} have_sd= rc=0
    G_SYSCTL=$sysctl
    if [ "$os" = Linux ] && command -v "$sysctl" >/dev/null 2>&1; then
        # is-active: 0 active, 3 inactive (4: no such unit); anything else
        # is no reachable user manager (no session bus: ssh without a
        # login session, sudo).
        "$sysctl" --user is-active --quiet kiseki.service 2>/dev/null || rc=$?
        case $rc in
        0)
            have_sd=1
            ask "the kiseki service is running; stop it (this cancels a print)?" ||
                die "the kiseki service is running; stop it, or answer yes (KISEKI_YES=1), and run again"
            "$sysctl" --user stop kiseki.service || die "cannot stop the kiseki service"
            G_RESTART=1
            ;;
        3 | 4) have_sd=1 ;;
        *) echo "install: warning: cannot talk to the systemd user manager (no session bus? try XDG_RUNTIME_DIR=/run/user/\$(id -u)); the service steps are skipped" >&2 ;;
        esac
    fi
    if command -v pgrep >/dev/null 2>&1 && pgrep -u "$(id -u)" -f '/bin/ks-printer serve' >/dev/null 2>&1; then
        echo "install: warning: a ks-printer serve is running that this script did not stop (started by hand?); it keeps running the old programs" >&2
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
        rm -rf "$prev"
        G_SWAP=1
        mv "$dir" "$prev" || die "cannot move $dir to $prev"
        mv "$new" "$dir" || { mv "$prev" "$dir"; die "cannot move the new tree in; old one restored"; }
        G_SWAP=
        say "upgraded ${old_id:-?} -> $tag; the old tree is $prev (it is replaced by the next upgrade)"
        if [ -s "$tmp/edited" ]; then
            say "configs you changed were kept; the release's copies are beside them:"
            sed 's/^/install:   /' "$tmp/edited"
        fi
    else
        mv "$new" "$dir"
        say "Installed Kiseki $tag in $dir"
    fi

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
            say "created an empty printer config, $cfg: configure your printer in it before the printer runs (the file says how; check it with $dir/bin/ks-printer check)"
        else
            echo "install: warning: cannot create $cfg; write your printer config there" >&2
        fi
    elif cfg_is_empty "$cfg"; then
        empty=1
        say "the printer config $cfg has no printer in it yet: configure your printer in it"
    fi

    echo ""
    path_step "$dir" "$tmp"

    # The Rust step comes last: a long download cannot leave the rest
    # undone.
    if [ -z "$have_sd" ]; then
        [ "$os" = Linux ] || say "no systemd here: start $dir/bin/ks-printer serve yourself"
        [ "$os" != Linux ] || [ "$rc" != 0 ] || say "systemctl not found: no service installed"
        G_RUST=1
        rust_step "$tmp" "$dir/fw"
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
    local want= have_unit=
    if [ -e "$unit" ] || [ -L "$unit" ]; then
        have_unit=1
        say "kept the existing systemd unit $unit as it is (remove it to have the next install write a new one)"
    fi
    case ${KISEKI_SERVICE:-} in
    yes) want=1 ;;
    no) ;;
    '') if [ -z "$G_RESTART" ] && [ -z "$have_unit" ]; then
            say "Kiseki can be installed to automatically start on boot."
            if [ -n "$empty" ]; then
                ask "install the systemd user unit (you start it once your printer is configured)?" && want=1
            else
                ask "install and start the systemd user unit?" && want=1
            fi
        fi ;;
    *) die "KISEKI_SERVICE is yes or no" ;;
    esac
    if [ -n "$want" ]; then
        if [ -z "$have_unit" ]; then
            case $dir$cfg$data in
            *[[:space:]%\$\\\"\']*) die "the unit cannot name $dir, $cfg or $data (white space, % \$ \\ \" ' are special to systemd)" ;;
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
        fi
        if [ -z "$empty" ] && [ -f "$cfg" ]; then
            "$sysctl" --user enable --now kiseki.service
            G_RESTART=
            say "service enabled and started"
        else
            "$sysctl" --user enable kiseki.service
            if [ -n "$empty" ]; then
                say "service enabled, not started: the printer config is empty. Configure your printer in $cfg, check it ($dir/bin/ks-printer check), then: systemctl --user start kiseki (until then it starts at the next boot or login and waits, showing that error)"
            else
                say "service enabled, not started: no printer config at $cfg. Put one there, then: systemctl --user start kiseki"
            fi
        fi
    fi
    if [ -n "$G_RESTART" ] && [ -n "$empty" ]; then
        G_RESTART=
        say "service not started again: the printer config is empty. Configure your printer in $cfg, then: systemctl --user start kiseki"
    elif [ -n "$G_RESTART" ]; then
        "$sysctl" --user start kiseki.service
        G_RESTART=
        say "service started again"
    fi
    G_RUST=1
    rust_step "$tmp" "$dir/fw"
    return 0
}

main "$@"
