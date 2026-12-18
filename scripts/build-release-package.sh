#!/bin/sh
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# Builds a release tarball for one target: the host programs cross-built
# with cargo-zigbuild (as scripts/deploy.sh does), the configs, the web
# pages, and the firmware source with everything it needs to build on the
# printer's computer (ks-fw finds fw/ and configs/ beside its own binary).
# A Linux package also carries ks-gui, whose binary is GPL-3.0 because it
# links Slint (crates/kiseki-gui/Cargo.toml): the package says so in
# NOTICE and carries the GPL-3.0 text, the font's OFL and, for every
# program, its third-party crates and their licence texts
# (scripts/third-party-notices.py).
# docs/user/01-getting-started.md "Installing from a release package".
set -eu
# POSIX sh has no pipefail in older shells; use it where there is one.
# shellcheck disable=SC3040
(set -o pipefail) 2>/dev/null && set -o pipefail

usage() {
    cat <<'EOF'
usage: scripts/build-release-package.sh TARGET [--no-vendor] [--id ID]
                                         [--bin-dir DIR]

  TARGET        a Rust target triple, optionally with a glibc version for
                cargo-zigbuild: aarch64-unknown-linux-gnu.2.31 builds for
                aarch64 Linux with glibc 2.31 or newer
  --no-vendor   do not vendor the crates.io dependencies of fw/ (building
                the firmware then downloads them)
  --id ID       name the release ID (a tag such as v0.1.0) instead of by
                its change and commit
  --bin-dir DIR take the programs from DIR, built for TARGET elsewhere
                (the release workflow builds the macOS ones on macOS),
                instead of building them

Writes target/release-package/kiseki-<id>-<TARGET>.tar.gz (with -novendor
before .tar.gz under --no-vendor) and prints its path. <id> is the jj
change and commit, as scripts/deploy.sh names a deploy (in a git checkout
without jj, as CI has: the commit). It unpacks to kiseki/:

  bin/          ks-printer, ks, ks-tui, ks-device, ks-fw, ks-moonraker
                (release), and on Linux ks-gui
  configs/      the repository's configs/
  web/dist/     the built web pages
  fw/           the firmware workspace (Cargo.lock, .cargo/config.toml),
                as in the checkout; fw/vendor/ unless --no-vendor
  .cargo/       config.toml, always: the source replacement for fw/vendor/
                (comment only under --no-vendor, so unpacking over a
                vendored package replaces it); outside fw/, so fw/ is the
                same file for file in every package of one source
  crates/       the host crates fw/ uses by path, and Cargo.toml (the
                workspace they inherit their package fields from)
  CONFIGS.sha256  sha256 of every file under configs/ (paths from the
                package root), for an upgrade to tell edits from the
                shipped files
  LICENSE       the MPL-2.0, the licence of Kiseki's source and of every
                program but ks-gui
  NOTICE        which licence covers what, and where the source of ks-gui
                is (the repository at the commit RELEASE names)
  licences/     GPL-3.0.txt (ks-gui's licence) and Inter-OFL.txt (its
                font), Linux only; THIRD-PARTY-<program>.txt for every
                program in bin/: its crates.io crates, their licences and
                licence texts
  RELEASE

ks-fw saves every image it builds outside the package, in the data
directory ($KISEKI_DATA, else $XDG_DATA_HOME/kiseki, else
~/.local/share/kiseki), as
firmware-builds/<YYYYMMDD>-<id>/<board>-<device>-<build hash>.elf with
a .key file (its cargo target directory is fw-target/ there), which
`ks-fw flash` and `ks-fw debug-run` then use instead of building again
(fw/README.md). The directory comes from the `built` date and the `id`
line of RELEASE; the key holds the firmware source id
(`ks-fw source-id`: fw/, the crates and Cargo.toml, not fw/vendor/), so a
package and a checkout of one source key their images alike.

Files packaged: those of configs/, fw/ and the crates that are in the working
copy and not ignored (so uncommitted new files are included; ignored
calibration files and build output are not). In a git checkout without
jj: the files git tracks.

Needs jj (or git), cargo-zigbuild and zig and the Rust target (unless
--bin-dir), rsync, GNU tar, python3, and npm (or a built web/dist). On
macOS: Homebrew's gnu-tar, coreutils and rsync first on PATH, with
--bin-dir (the release workflow does this). ks-gui draws on a Linux
framebuffer and is packaged for Linux targets only; with --bin-dir it
must be in DIR too.
EOF
}

target=
vendor=1
id=
bindir=
bindir_given=
while [ $# -gt 0 ]; do
    case $1 in
    -h | --help) usage; exit 0 ;;
    --no-vendor) vendor= ;;
    --id | --bin-dir)
        [ $# -ge 2 ] && [ -n "$2" ] || { echo "release: $1 needs a value" >&2; exit 2; }
        if [ "$1" = --id ]; then id=$2; else bindir=$(cd "$2" && pwd); bindir_given=1; fi
        shift
        ;;
    -*) echo "release: unknown option $1" >&2; usage >&2; exit 2 ;;
    *)
        [ -z "$target" ] || { echo "release: too many arguments" >&2; usage >&2; exit 2; }
        target=$1
        ;;
    esac
    shift
done
[ -n "$target" ] || { usage >&2; exit 2; }
# The id becomes part of file names (and of ks-fw's firmware-builds/
# directory).
case $id in
*[!A-Za-z0-9._+-]*) echo "release: --id may only have letters, digits and ._+-: $id" >&2; exit 2 ;;
esac
# The Rust triple: the target without zigbuild's glibc suffix.
triple=${target%%.*}
# The programs and their packages. ks-gui (Linux framebuffer and input
# devices) only for Linux.
bins="ks-printer ks ks-tui ks-device ks-fw ks-moonraker"
pkgs="-p kiseki-printer -p kiseki-cli -p kiseki-tui -p kiseki-device -p kiseki-fwbuild -p kiseki-moonraker"
gui=
case $triple in
*-linux-*) gui=1; bins="$bins ks-gui"; pkgs="$pkgs -p kiseki-gui" ;;
esac

root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"
if jj root >/dev/null 2>&1; then
    vcs=jj
elif git rev-parse --git-dir >/dev/null 2>&1; then
    vcs=git
else
    echo "release: needs a jj working copy or a git checkout" >&2; exit 2
fi
t0=$(date +%s)

# The id, as scripts/deploy.sh makes it, and the commit line of RELEASE.
if [ $vcs = jj ]; then
    if [ "$(jj log -r @ --no-graph -T 'empty')" = true ]; then
        rev=@-; dirty=
    else
        rev=@; dirty=-dirty
    fi
    [ -n "$id" ] ||
        id=$(jj log -r "$rev" --no-graph -T 'change_id.short(8) ++ "-" ++ commit_id.short(8)')$dirty
    commit=$(jj log -r "$rev" --no-graph -T 'commit_id ++ " " ++ description.first_line()')
else
    [ -n "$id" ] || id=$(git rev-parse --short=8 HEAD)
    commit=$(git log -1 --format='%H %s')
fi
suffix=-novendor
[ -z "$vendor" ] || suffix=
name=kiseki-$id-$target$suffix
out=target/release-package
stage=$out/stage
pkg=$stage/kiseki
mkdir -p "$out"
# Leave nothing behind on failure.
trap 'rm -rf "$stage" "$out/vendor.toml" "$out/vendor.log" "$out/files"' EXIT

# How the programs in bin/ were built (NOTICE says it: the build is part
# of ks-gui's corresponding source).
# shellcheck disable=SC2086 # the package list on one line
build_line="cargo zigbuild --release --target $target $(echo $pkgs)"
if [ -z "$bindir" ]; then
    echo "== host programs ($target)"
    # shellcheck disable=SC2086 # word splitting of the package list is wanted
    cargo zigbuild --release --target "$target" $pkgs
    # Cargo's real target directory (CARGO_TARGET_DIR, build.target-dir).
    tdir=$(cargo metadata --no-deps --format-version 1 --locked | python3 -I -c '
import json, sys
print(json.load(sys.stdin)["target_directory"])')
    bindir=$tdir/$triple/release
fi
t1=$(date +%s)

echo "== web app"
if command -v npm >/dev/null 2>&1; then
    [ -d web/node_modules ] || (cd web && npm ci)
    (cd web && npm run build)
else
    echo "release: npm not found, packaging the web app already in web/dist" >&2
fi
[ -f web/dist/index.html ] || { echo "release: no web/dist/index.html" >&2; exit 1; }
t2=$(date +%s)

rm -rf "$stage"
mkdir -p "$pkg/bin" "$pkg/web"
for b in $bins; do
    [ -f "$bindir/$b" ] || { echo "release: no $bindir/$b" >&2; exit 1; }
    cp -p "$bindir/$b" "$pkg/bin/"
    chmod +x "$pkg/bin/$b"
done
cp -a web/dist "$pkg/web/dist"

# The host crates fw/ depends on by path, transitively: the packages of the
# firmware's resolve that have no source and live outside fw/.
crates=$(cd fw && cargo metadata --format-version 1 --locked --all-features | python3 -I -c '
import json, os, sys
m = json.load(sys.stdin)
root = os.path.realpath(sys.argv[1])
for p in m["packages"]:
    d = os.path.dirname(os.path.realpath(p["manifest_path"]))
    if p["source"] is None and os.path.dirname(d) == os.path.join(root, "crates"):
        print(os.path.relpath(d, root))
' "$root" | sort)
[ -n "$crates" ] || { echo "release: found no host crates under fw/'s dependencies" >&2; exit 1; }

# The files in the working copy that jj does not ignore (what .gitignore
# names, build output and per-machine calibration files, is left out); in
# a git checkout, the files git tracks.
# shellcheck disable=SC2086 # word splitting of the crate list is wanted
if [ $vcs = jj ]; then
    jj file list -r @ configs fw $crates Cargo.toml LICENSE >"$out/files"
else
    git -c core.quotePath=false ls-files -- configs fw $crates Cargo.toml LICENSE >"$out/files"
fi || { echo "release: listing the files failed" >&2; exit 1; }
rsync -a --files-from="$out/files" ./ "$pkg/"
for f in Cargo.toml fw/Cargo.toml fw/Cargo.lock configs/boards crates/kiseki-proto/Cargo.toml; do
    [ -e "$pkg/$f" ] || { echo "release: the package has no $f" >&2; exit 1; }
done

# What this package ships under configs/ (sha256sum format, paths from
# the package root, as deploy.sh's CONFIGS.sha256): scripts/install.sh tells
# the user's edits from the release's files by it on an upgrade.
(cd "$pkg" && find configs -type f -exec sha256sum {} + | sort -k2) >"$pkg/CONFIGS.sha256"

# Every package ships the root .cargo/config.toml, so unpacking a
# --no-vendor package over a vendored one replaces the source replacement.
mkdir -p "$pkg/.cargo"
{
    echo "# Written by scripts/build-release-package.sh."
    echo "# No vendored dependencies in this package: cargo fetches them."
} >"$pkg/.cargo/config.toml"

if [ -n "$vendor" ]; then
    echo "== vendoring the crates.io dependencies of fw/"
    # In the package's own fw/, so the package's paths are what cargo
    # resolves. The source replacement goes into the package root's
    # .cargo/config.toml, which cargo reads for fw/ as an ancestor's, with
    # the directory relative to the package root (cargo resolves a config
    # file's relative paths against the directory holding its .cargo/):
    # fw/ itself stays as in the checkout, so the firmware source id
    # (crates/kiseki-fwbuild/src/source.rs) is the same vendored or not.
    # Not --quiet: that also drops the configuration it prints. Its
    # progress lines go to a log, shown when it fails.
    if ! (cd "$pkg/fw" && cargo vendor --locked vendor) >"$out/vendor.toml" 2>"$out/vendor.log"; then
        cat "$out/vendor.log" >&2
        echo "release: cargo vendor failed" >&2
        exit 1
    fi
    grep -q '^directory = "vendor"$' "$out/vendor.toml" ||
        { echo "release: cargo vendor printed no source replacement" >&2; exit 1; }
    {
        echo "# Written by scripts/build-release-package.sh: the crates.io"
        echo "# dependencies of fw/ come from fw/vendor (no network needed)."
        sed 's,^directory = "vendor"$,directory = "fw/vendor",' "$out/vendor.toml"
    } >"$pkg/.cargo/config.toml"
    rm -f "$out/vendor.toml" "$out/vendor.log"
fi

# The licences beside LICENSE (the MPL-2.0, from the file list above).
# The third-party lists follow the same features as the one build of every
# package above (cargo tree with them all selected).
echo "== licence notices"
mkdir -p "$pkg/licences"
# shellcheck disable=SC2086 # word splitting of the program list is wanted
python3 -I scripts/third-party-notices.py "$triple" "$pkg/licences" $bins
if [ -n "$gui" ]; then
    cp crates/kiseki-gui/LICENSE-GPL-3.0 "$pkg/licences/GPL-3.0.txt"
    cp crates/kiseki-gui/fonts/OFL.txt "$pkg/licences/Inter-OFL.txt"
fi
chmod 644 "$pkg"/licences/*
{
    echo "Kiseki: which licence covers what"
    echo
    echo "Kiseki's own source (its crates, the firmware source, the configs and"
    echo "the web interface's source) is under the Mozilla Public License 2.0:"
    echo "LICENSE. The web interface in web/dist/ lists the packages it is built"
    echo "from in web/dist/THIRD-PARTY-NOTICES.txt."
    echo
    if [ -n "$gui" ]; then
        echo "bin/ks-gui is distributed under the GNU General Public License,"
        echo "version 3: licences/GPL-3.0.txt. It links the Slint toolkit, which"
        echo "is offered under GPL-3.0 among other licences, and ks-gui uses it"
        echo "under GPL-3.0. Kiseki's own source of ks-gui stays MPL-2.0, which"
        echo "allows the combination. The Inter font built into ks-gui is under"
        echo "the SIL Open Font License 1.1: licences/Inter-OFL.txt."
        echo
        echo "The corresponding source of bin/ks-gui is the Kiseki repository,"
        echo "https://github.com/vvuk/kiseki, at the commit on the commit line of"
        echo "RELEASE (crate crates/kiseki-gui, binary ks-gui). Its Cargo.lock"
        echo "names the version of every crate it is built from, each published"
        echo "on crates.io. The package is made by scripts/build-release-package.sh"
        echo "with the target on the target line of RELEASE, which builds every"
        echo "program in bin/ together (so their crates' features are unified) with:"
        echo "  $build_line"
        if [ -n "$bindir_given" ]; then
            echo "This package's programs were built beforehand and handed to the"
            echo "script with --bin-dir; without it, the script runs that line."
        fi
        echo
        echo "Every other program in bin/ links no Slint and is under the"
        echo "MPL-2.0 (LICENSE)."
    else
        echo "Every program in bin/ is under the MPL-2.0 (LICENSE)."
    fi
    echo
    echo "Each program is built from third-party crates under their own"
    echo "licences: licences/THIRD-PARTY-<program>.txt lists them with the"
    echo "text of their licence files."
} >"$pkg/NOTICE"

# ks-fw names its saved images' directory
# $KISEKI_DATA/firmware-builds/<YYYYMMDD>-<id>/ after
# the `id` and the date of `built` (UTC), and records the `id` in each
# key as an info line (crates/kiseki-fwbuild/src/saved.rs): keep both.
{
    echo "id       $id"
    echo "target   $target"
    echo "built    $(date -u +%Y-%m-%dT%H:%M:%SZ)"
    echo "commit   $commit"
    if [ -n "$vendor" ]; then echo "vendored yes"; else echo "vendored no"; fi
} >"$pkg/RELEASE"

tarball=$out/$name.tar.gz
tar -C "$stage" --sort=name --owner=0 --group=0 --numeric-owner -czf "$tarball" kiseki
rm -rf "$stage"
t3=$(date +%s)

echo "built in $((t3 - t0)) s (programs $((t1 - t0)) s, web $((t2 - t1)) s, package $((t3 - t2)) s)"
echo "crates:  $(echo $crates | sed 's,crates/,,g')"
echo "size:    $(du -h "$tarball" | cut -f1)"
echo "$root/$tarball"
