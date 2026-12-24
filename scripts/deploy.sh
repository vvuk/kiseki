#!/bin/sh
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# Deploys this tree to a printer host that cannot build (an aarch64 Linux
# machine with glibc 2.31 or newer, e.g. the Raspberry Pi CM5 of a Voron
# Trident): cross-builds the host programs here with cargo-zigbuild, builds the firmware images of a
# printer config's devices, builds the web app, and copies all of it with the
# configs into a fresh directory HOST:~/kiseki-dev/<id>/, then points
# HOST:~/kiseki-dev/current at it. Nothing is built on the host; it needs ssh,
# rsync and coreutils only.
# docs/development.md "Developing for a printer host that cannot build".
#
# On the host, a deploy never writes into a directory that already has its
# final name: it is copied into ~/kiseki-dev/.stage-*, finished there (the
# host-written config files carried over, COMPLETE written last), renamed and
# only then made `current`. Only directories with COMPLETE count as deploys.
set -eu

usage() {
    cat <<'EOF'
usage: scripts/deploy.sh HOST [PRINTER.kdl] [options]

  HOST          ssh host of the printer's computer
  PRINTER.kdl   a printer config: the firmware image of each of its devices is
                built (cargo fw build --config PRINTER.kdl --device NAME) and deployed
                under fw/ (none without a config; a device with no firmware,
                simulated or a process of the host, is skipped); it must
                be under configs/

options:
  --no-build    deploy the host programs and web/dist already built (firmware
                images still go through cargo fw build, which rebuilds nothing
                that is up to date); DEPLOY then says the programs are prebuilt
  --no-fw       no firmware images
  --no-web      no web app
  --keep N      deploy directories kept on the host, current included (default 5)
  --overwrite-host-edits
                deploy although files under configs/ were edited on the host
                (each is kept beside itself as <file>.host-edit-<old id>)
  --dry-run     build nothing but the firmware images (as --no-build), show
                what rsync would copy; change nothing on the host

On the host: ~/kiseki-dev/<id>/{bin,fw,configs,web/dist,DEPLOY,CONFIGS.sha256,COMPLETE},
~/kiseki-dev/current -> <id>. <id> is the jj change and commit of the working
copy (its parent when the working copy is empty), with "-dirty" when the
working copy has changes, and ".2", ".3", ... when that name is taken.

Files under current/configs that the tree does not have (written on the host,
e.g. <printer>.saved-data.kdl with the calibrations) are carried into the new
deploy. A file the tree also has that was changed on the host since the last
deploy stops the deploy (see --overwrite-host-edits).

KISEKI_DEPLOY_DIR=NAME deploys to ~/NAME instead of ~/kiseki-dev (~/kiseki is
where scripts/install.sh puts a release).
EOF
}

# The deploy directory, under the home directory on the host.
dir=${KISEKI_DEPLOY_DIR:-kiseki-dev}
case $dir in
*[!A-Za-z0-9._-]* | .* | -*) echo "deploy: KISEKI_DEPLOY_DIR must be a plain directory name (letters, digits, . _ -)" >&2; exit 2 ;;
esac

host=
config=
build=1
fw=1
web=1
keep=5
dry=
overwrite=
while [ $# -gt 0 ]; do
    case $1 in
    -h | --help) usage; exit 0 ;;
    --no-build) build= ;;
    --no-fw) fw= ;;
    --no-web) web= ;;
    --dry-run) dry=1 ;;
    --overwrite-host-edits) overwrite=1 ;;
    --keep)
        [ $# -ge 2 ] || { echo "deploy: --keep needs a number" >&2; exit 2; }
        keep=$2
        shift
        ;;
    -*) echo "deploy: unknown option $1" >&2; usage >&2; exit 2 ;;
    *)
        if [ -z "$host" ]; then host=$1
        elif [ -z "$config" ]; then config=$1
        else echo "deploy: too many arguments" >&2; usage >&2; exit 2
        fi
        ;;
    esac
    shift
done
[ -n "$host" ] || { usage >&2; exit 2; }
case $keep in '' | *[!0-9]* | 0) echo "deploy: --keep needs a number >= 1" >&2; exit 2 ;; esac
prebuilt=
[ -n "$build" ] || prebuilt=1
[ -z "$dry" ] || build=

root=$(cd "$(dirname "$0")/.." && pwd)
# The config path as given, resolved before the cd to the root.
if [ -n "$config" ]; then
    [ -f "$config" ] || { echo "deploy: no config $config" >&2; exit 2; }
    config=$(cd "$(dirname "$config")" && pwd)/$(basename "$config")
    case $config in
    "$root"/configs/*) config=${config#"$root"/} ;;
    *)
        echo "deploy: $config is not under $root/configs: only configs/ is deployed" >&2
        exit 2
        ;;
    esac
fi
cd "$root"
target=aarch64-unknown-linux-gnu
bins="ks-printer ks ks-tui ks-gui ks-device ks-fw"
stage=target/kiseki-deploy
t0=$(date +%s)

# The deploy id: the jj change and commit it was built from.
if jj root >/dev/null 2>&1; then
    if [ "$(jj log -r @ --no-graph -T 'empty')" = true ]; then
        rev=@-; dirty=
    else
        rev=@; dirty=-dirty
    fi
    id=$(jj log -r "$rev" --no-graph -T 'change_id.short(8) ++ "-" ++ commit_id.short(8)')$dirty
else
    id=nojj-$(date +%Y%m%d-%H%M%S)
fi

# The config's devices with firmware, from cargo fw's plan of them all; it
# skips one without (a process of the host). A config error ends the deploy
# here, before the long builds.
devices=
if [ -n "$config" ] && [ -n "$fw" ]; then
    out=$(NO_COLOR=1 cargo fw plan --config "$config")
    devices=$(printf '%s\n' "$out" | sed -n 's/^device \(.*\) ([0-9]* of [0-9]*): board .*/\1/p')
    [ -n "$devices" ] || { printf 'deploy: cannot list the devices of %s:\n%s\n' "$config" "$out" >&2; exit 2; }
    printf '%s\n' "$out" | sed -n 's/^device \(.*\) ([0-9]* of [0-9]*): skipped: .*/== no firmware for device \1: skipped/p'
fi

if [ -n "$build" ]; then
    echo "== host programs ($target, glibc 2.31)"
    pkgs="-p kiseki-printer -p kiseki-cli -p kiseki-tui -p kiseki-gui -p kiseki-device -p kiseki-fwbuild"
    # shellcheck disable=SC2086 # word splitting of the package list is wanted
    cargo zigbuild --release --target "$target.2.31" $pkgs
fi

rm -rf "$stage"
mkdir -p "$stage/bin" "$stage/fw" "$stage/web"
for b in $bins; do
    f=target/$target/release/$b
    [ -f "$f" ] || { echo "deploy: $f is not built (run without --no-build or --dry-run)" >&2; exit 1; }
    cp -p "$f" "$stage/bin/"
done

for d in $devices; do
    # Also under --no-build: cargo fw build is the only way to the image of
    # a config's device, and it rebuilds nothing that is up to date. One
    # device at a time: ks-fw and the daemon find a deployed image by the
    # name --device gives it, <printer>-<device>.elf.
    echo "== firmware: $config --device $d"
    cargo fw build --config "$config" --device "$d" --out "$stage/fw"
done

if [ -n "$web" ]; then
    if [ -n "$build" ]; then
        if command -v npm >/dev/null 2>&1; then
            echo "== web app"
            [ -d web/node_modules ] || (cd web && npm ci)
            (cd web && npm run build)
        else
            echo "deploy: npm not found, deploying the web app already in web/dist (if any)" >&2
        fi
    fi
    if [ -f web/dist/index.html ]; then
        rsync -a --delete web/dist/ "$stage/web/dist/"
    else
        echo "deploy: no web/dist; the daemon will serve no web pages" >&2
    fi
fi

rsync -a --delete configs/ "$stage/configs/"
# What this deploy ships under configs/: the next deploy tells host edits
# from changes in the tree by it.
(cd "$stage/configs" && find . -type f -exec sha256sum {} + | sort -k2) >"$stage/CONFIGS.sha256"

{
    echo "id       $id"
    echo "built    $(date -u +%Y-%m-%dT%H:%M:%SZ) on $(uname -n)"
    echo "config   ${config:-none}"
    if jj root >/dev/null 2>&1; then
        echo "commit   $(jj log -r "$rev" --no-graph -T 'commit_id ++ " " ++ description.first_line()')"
    fi
    if [ -n "$prebuilt" ]; then
        echo "programs prebuilt (--no-build): bin/ and web/ are what target/ and web/dist held, not checked against this commit"
    fi
} >"$stage/DEPLOY"

# The host's side: the current deploy, the files under its configs/ with
# their checksums, and what that deploy shipped. A dry run creates nothing.
# shellcheck disable=SC2016 # expanded on the host
state=$(ssh -o BatchMode=yes "$host" sh -s -- "${dry:-0}" "$dir" <<'EOF'
set -eu
[ "$1" = 1 ] || mkdir -p "$2"
cd "$2" 2>/dev/null || exit 0
echo "dir"
[ -d current ] || exit 0
echo "current $(readlink current)"
if [ -f current/CONFIGS.sha256 ]; then
    echo "manifest yes"
    sed 's/^/M /' current/CONFIGS.sha256
fi
if [ -d current/configs ]; then
    (cd current/configs && find . -type f -exec sha256sum {} +) | sed 's/^/H /'
fi
EOF
)
prev=$(printf '%s\n' "$state" | sed -n 's/^current //p')
# carry: on the host only; edit: on both, changed on the host since the last
# deploy shipped it, and not what this deploy ships either.
printf '%s\n' "$state" | awk -v src="$stage/CONFIGS.sha256" -v carry="$stage/.deploy-carry" -v edit="$stage/.deploy-edits" '
BEGIN { while ((getline l < src) > 0) S[substr(l, 67)] = substr(l, 1, 64)
        printf "" > carry; printf "" > edit }
/^manifest yes$/ { man = 1; next }
/^M / { M[substr($0, 69)] = substr($0, 3, 64); next }
/^H / { p = substr($0, 69); H[p] = substr($0, 3, 64); o[++n] = p; next }
END {
    for (i = 1; i <= n; i++) {
        p = o[i]
        if (!(p in S)) print p > carry
        else if (H[p] != S[p] && man && !((p in M) && M[p] == H[p])) print p > edit
    }
    if (n && !man) print "deploy: the current deploy has no CONFIGS.sha256: host edits to files the tree also has cannot be told apart and are replaced" > "/dev/stderr"
}'
if [ -s "$stage/.deploy-carry" ]; then
    echo "== carried over from $prev (written on the host, not in the tree):"
    sed 's,^\./,  configs/,' "$stage/.deploy-carry"
fi
if [ -s "$stage/.deploy-edits" ]; then
    if [ -z "$overwrite" ]; then
        echo "deploy: edited on $host since $prev was deployed, and different in this tree:" >&2
        sed 's,^\./,  configs/,' "$stage/.deploy-edits" >&2
        echo "copy them back into the tree, or deploy with --overwrite-host-edits (each is kept as <file>.host-edit-$prev)" >&2
        exit 1
    fi
    echo "== edited on the host, replaced by the tree's version and kept as <file>.host-edit-$prev:"
    sed 's,^\./,  configs/,' "$stage/.deploy-edits"
fi

# A fresh staging directory beside the deploys (so --link-dest=../current/
# works); a leftover one of an interrupted deploy goes on a later deploy.
staging=.stage-$id-$$-$t0
link=
[ -n "$prev" ] && link=--link-dest=../current/
echo "== deploying $id to $host:~/$dir/"
t1=$(date +%s)
if [ -n "$dry" ]; then
    if ! printf '%s\n' "$state" | grep -qx dir; then
        echo "dry run: no ~/$dir on $host, everything would be copied; nothing changed on $host"
        exit 0
    fi
fi
# --no-times with -c: a file with the content of the current deploy's is
# hard-linked whatever its time stamp (a rebuild gives the same binary a new
# one). rsync's own status decides: --stats is printed on a partial copy too.
stats=$stage.stats
if ! rsync -a --no-times -c --stats $link ${dry:+--dry-run} "$stage/" "$host:$dir/$staging/" >"$stats"; then
    echo "deploy: rsync failed; $host:~/$dir/current is unchanged" >&2
    # shellcheck disable=SC2029 # $staging expands here on purpose
    [ -n "$dry" ] || ssh -o BatchMode=yes "$host" "rm -rf -- '$dir/$staging'" || true
    exit 1
fi
grep -E '^(Number of (regular )?files transferred|Total transferred file size|Total bytes sent)' "$stats" || true
t2=$(date +%s)

if [ -n "$dry" ]; then
    echo "dry run: nothing changed on $host"
    exit 0
fi

# Finish the staged copy (ssh joins its arguments into one command line, so
# none may be empty or hold a space), give it its name, point current at it (atomically)
# and prune the oldest finished deploys.
# shellcheck disable=SC2016 # expanded on the host
final=$(ssh -o BatchMode=yes "$host" sh -s -- "$staging" "$id" "$keep" "${prev:-none}" "$dir" <<'EOF'
set -eu
s=$1 id=$2 keep=$3 prev=$4 dir=$5
cd "$dir"
[ -d "$s" ] && [ -f "$s/DEPLOY" ] || { echo "deploy: no staged copy $s" >&2; exit 1; }
# configs/ gets its own files (no hard links into older deploys, so an edit
# here changes this deploy only), then the host-written files and the
# backups of host edits.
cp -a "$s/configs" "$s/configs.copy" && rm -rf "$s/configs" && mv "$s/configs.copy" "$s/configs"
while IFS= read -r p; do
    mkdir -p "$s/configs/$(dirname "$p")"
    cp -p "current/configs/$p" "$s/configs/$p"
done <"$s/.deploy-carry"
while IFS= read -r p; do
    cp -p "current/configs/$p" "$s/configs/$p.host-edit-$prev"
done <"$s/.deploy-edits"
rm -f "$s/.deploy-carry" "$s/.deploy-edits"
date -u +%Y-%m-%dT%H:%M:%SZ >"$s/COMPLETE"
n=$id
i=2
while [ -e "$n" ]; do n=$id.$i; i=$((i + 1)); done
mv -T "$s" "$n"
ln -sfn "$n" current.new && mv -T current.new current
echo "$n"
c=0
for d in $(ls -1td -- */ | sed 's,/$,,'); do
    case $d in run | current) continue ;; esac
    if [ ! -f "$d/COMPLETE" ]; then
        [ -f "$d/DEPLOY" ] && echo "not finished, left alone: ~/$dir/$d" >&2
        continue
    fi
    c=$((c + 1))
    if [ "$c" -gt "$keep" ] && [ "$d" != "$n" ]; then rm -rf -- "$d"; echo "pruned   $d" >&2; fi
done
# Staging directories of interrupted deploys.
find . -maxdepth 1 -name '.stage-*' -mmin +60 -exec rm -rf {} +
echo "on host  $(du -sh --apparent-size "$n" | cut -f1) in ~/$dir/$n ($(du -sh . | cut -f1) in ~/$dir, hard links counted once)" >&2
EOF
)

echo "deployed $final (build $((t1 - t0)) s, copy $((t2 - t1)) s):"
(cd "$stage" && find bin fw -type f -printf '  %-40p %10s bytes\n' | sort)
[ -f "$stage/web/dist/index.html" ] && echo "  web/dist                                 $(find "$stage/web/dist" -type f | wc -l) files"
echo "  configs                                  $(find "$stage/configs" -type f | wc -l) files"
echo "current  -> $final"
echo "run:     ssh $host 'cd ~/$dir/current && ./bin/ks-printer ...'"
