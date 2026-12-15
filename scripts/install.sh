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
  KISEKI_YES=1     answer every question yes
  KISEKI_FORCE=1   reinstall the version that is already installed
  KISEKI_BASE      URL of the directory that holds <tag>/<package>
                   (default: https://github.com/vvuk/kiseki/releases/download)

Without a terminal every question is answered no.
EOF
}

# State the EXIT trap needs (main's locals are gone when it runs on a
# normal return).
G_TMP= G_DIED= G_RESTART= G_SYSCTL= G_SWAP= G_DIR= G_PREV=

die() { echo "install: $*" >&2; G_DIED=1; exit 1; }
say() { echo "install: $*"; }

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
    if [ "$rc" != 0 ] && [ -z "$G_DIED" ]; then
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

# ask QUESTION: yes only on KISEKI_YES=1 or a "y" typed at the terminal.
ask() {
    local a
    [ "${KISEKI_YES:-}" = 1 ] && return 0
    # Under curl | bash stdin is the script: read the terminal.
    if ! (: </dev/tty) 2>/dev/null; then return 1; fi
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

main() {
    case ${1:-} in
    -h | --help) usage; return 0 ;;
    '') ;;
    *) usage >&2; return 2 ;;
    esac

    [ -n "${HOME:-}" ] || die "HOME is not set"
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
        say "installed $tag in $dir"
    fi

    if [ -z "$have_sd" ]; then
        [ "$os" = Linux ] || say "no systemd here: start $dir/bin/ks-printer serve yourself"
        [ "$os" != Linux ] || [ "$rc" != 0 ] || say "systemctl not found: no service installed"
        return 0
    fi
    local cfgdir unit cfg data
    case ${XDG_CONFIG_HOME:-} in /*) cfgdir=$XDG_CONFIG_HOME ;; *) cfgdir=$HOME/.config ;; esac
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
    cfg=$cfgdir/kiseki/printer.kdl
    local want=
    case ${KISEKI_SERVICE:-} in
    yes) want=1 ;;
    no) ;;
    '') if [ -z "$G_RESTART" ] && [ ! -e "$unit" ]; then
            ask "install and start the systemd user unit?" && want=1
        elif [ -f "$unit" ] && grep -q '^# Written by scripts/install.sh' "$unit"; then
            want=1 # ours: keep it current
        fi ;;
    *) die "KISEKI_SERVICE is yes or no" ;;
    esac
    if [ -n "$want" ]; then
        if [ -e "$unit" ] && ! grep -q '^# Written by scripts/install.sh' "$unit"; then
            say "$unit exists and was not written by this script; left alone"
        else
            case $dir$cfg$data in
            *[[:space:]%\$\\\"\']*) die "the unit cannot name $dir, $cfg or $data (white space, % \$ \\ \" ' are special to systemd)" ;;
            esac
            mkdir -p "$(dirname "$unit")"
            cat >"$unit" <<EOF
# Written by scripts/install.sh; it rewrites this file on an upgrade.
# The config is the file named by KISEKI_CONFIG below, the one that was
# looked for when this was written (ks-printer's default lookup).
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
ExecStart=$dir/bin/ks-printer serve --board-dir $dir/configs/boards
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
            if [ -f "$cfg" ]; then
                "$sysctl" --user enable --now kiseki.service
                G_RESTART=
                say "service enabled and started"
            else
                "$sysctl" --user enable kiseki.service
                say "service enabled, not started: no printer config yet. Put one at $cfg, then: systemctl --user start kiseki"
            fi
        fi
    fi
    if [ -n "$G_RESTART" ]; then
        "$sysctl" --user start kiseki.service
        G_RESTART=
        say "service started again"
    fi
    return 0
}

main "$@"
