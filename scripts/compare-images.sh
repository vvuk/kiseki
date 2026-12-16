#!/usr/bin/env bash
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# Byte-identical check of firmware images between two revisions
# (docs/development.md "Comparing images"): builds test configs at BASE
# and at REV in one temporary jj workspace, at the same path (the path
# enters the crates' metadata hashes, so two directories never give the
# same bytes), and compares each image's loadable binary (`llvm-objcopy
# -O binary`) and the sizes of its allocated sections. Prints a table and
# exits 1 on any difference, a build that fails at one revision only, or
# a config missing at REV; 0 when every image is identical. A binary that
# differs only in defmt string ids of log calls with the same text (and
# the image id) is shown as `defmt ids only` (scripts/compare-images-defmt.py:
# defmt numbers strings by a hash of each call site's span, which moves
# when any source file before it, a dependency's too, changes size; the
# decoded log is the same); it counts as a difference unless
# --allow-defmt-ids. Not part of the landing gate (about 10 minutes for
# every plain test config on a warm cargo registry).
#
# Usage: scripts/compare-images.sh [--keep] [--allow-defmt-ids] [--out DIR] BASE [REV] [NAME...]
#   BASE      the base revision (`main`, a change id).
#   REV       the revision to compare (default `@`: this workspace's
#             working copy, snapshotted first).
#   NAME...   test config stems (`skr`, `full/octopus`); default: every
#             test config of the normal and the full set at BASE whose
#             planned options (`cargo fw plan`) have no `motor-groups`
#             (the plain images; the skipped ones are named).
#   --out DIR keep the ELFs, binaries and build logs in DIR/<base|rev>/
#             (default: a temporary directory, removed at the end).
#   --allow-defmt-ids  count `defmt ids only` as identical.
#   --keep    keep the temporary workspace (its fw/target makes a rerun
#             faster); remove it with `jj workspace forget` and `rm -rf`.
#
# Exit status: 0 identical, 1 a difference, 2 usage or setup failure.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

usage() { sed -n '/^# Usage/,/^# Exit status/p' "$0" >&2; exit 2; }
keep=0
allow_defmt=0
out=
args=()
while [ $# -gt 0 ]; do
    case "$1" in
        --keep) keep=1 ;;
        --allow-defmt-ids) allow_defmt=1 ;;
        --out) [ $# -ge 2 ] || usage; out="$2"; shift ;;
        --out=*) out="${1#--out=}" ;;
        -h|--help) usage ;;
        -*) usage ;;
        *) args+=("$1") ;;
    esac
    shift
done
[ ${#args[@]} -ge 1 ] || usage
base_rev="${args[0]}"
rev="@"
names=()
if [ ${#args[@]} -ge 2 ]; then
    rev="${args[1]}"
    names=("${args[@]:2}")
fi

start=$(date +%s)
commit_of() {
    local ids
    ids=$(cd "$ROOT" && jj log --no-graph -r "$1" -T 'commit_id ++ "\n"' 2>/dev/null) \
        || { echo "compare-images: no revision '$1'" >&2; exit 2; }
    [ "$(printf '%s\n' "$ids" | grep -c .)" = 1 ] \
        || { echo "compare-images: '$1' is not one revision" >&2; exit 2; }
    printf '%s' "$ids"
}
base_c=$(commit_of "$base_rev")
rev_c=$(commit_of "$rev")
echo "base $base_rev = ${base_c:0:12}, rev $rev = ${rev_c:0:12}" >&2

# The LLVM tools of fw/'s toolchain (`llvm_tool` looks in the toolchain
# of its caller's directory).
tool() { (cd "$ROOT/fw" && bash -c 'source ./llvm-tools.sh && llvm_tool "$1"' _ "$1"); }
OBJCOPY=$(tool llvm-objcopy) || exit 2
READOBJ=$(tool llvm-readobj) || exit 2
# compare-images-defmt.py takes the directory of llvm-nm and llvm-readobj.
TOOLS=$(dirname "$READOBJ")
[ -x "$TOOLS/llvm-nm" ] || { echo "compare-images: no llvm-nm beside $READOBJ" >&2; exit 2; }

ws="cmpimg-$$"
dir="$(dirname "$ROOT")/kiseki-$ws"
if [ -z "$out" ]; then
    out=$(mktemp -d)
    rm_out=1
else
    mkdir -p "$out"
    out="$(cd "$out" && pwd)"
    rm_out=0
fi
cleanup() {
    if [ "$keep" = 0 ] && [ -d "$dir" ]; then
        (cd "$ROOT" && jj workspace forget "$ws" >/dev/null 2>&1) || true
        rm -rf "$dir"
    fi
    if [ "$rm_out" = 1 ]; then rm -rf "$out"; fi
}
trap cleanup EXIT
(cd "$ROOT" && jj workspace add --name "$ws" -r "$base_c" "$dir" >/dev/null 2>&1) \
    || { echo "compare-images: cannot add workspace $dir" >&2; exit 2; }
# The temporary working copies are empty children of BASE and REV;
# forgetting the workspace leaves them behind, so they are abandoned.
abandon_wc() { (cd "$dir" && jj abandon -r @ >/dev/null 2>&1) || true; }

# The plain test configs at BASE (paths relative to fw/test-configs):
# those whose planned options (`cargo fw plan`, the `options:` block)
# have no `motor-groups`, whatever the file's comments say.
has_groups() {
    (cd "$dir" && env -u CARGO_TARGET_DIR timeout 600 cargo fw plan --test-config "$1" 2>/dev/null) \
        | awk '/^options:/ { o = 1; next } /^[a-z]+:/ { o = 0 } o && /^ +motor-groups "/ { g = 1 } END { exit !g }'
}
if [ ${#names[@]} -eq 0 ]; then
    for f in "$dir"/fw/test-configs/*.kdl "$dir"/fw/test-configs/full/*.kdl; do
        if has_groups "$f"; then
            echo "skipped (motor-groups): ${f#"$dir"/fw/test-configs/}" >&2
            continue
        fi
        names+=("${f#"$dir"/fw/test-configs/}")
    done
else
    for i in "${!names[@]}"; do
        n="${names[$i]%.kdl}"
        names[$i]="$n.kdl"
    done
fi

# build TAG: every config at the workspace's revision into $out/TAG/.
build() {
    local tag="$1" f n elf t0
    mkdir -p "$out/$tag"
    for f in "${names[@]}"; do
        n=$(basename "$f" .kdl)
        if [ ! -f "$dir/fw/test-configs/$f" ]; then
            echo "missing" >"$out/$tag/$n.status"
            continue
        fi
        t0=$(date +%s)
        if (cd "$dir" && env -u CARGO_TARGET_DIR timeout 600 nice -n 10 \
                cargo fw build --test-config "fw/test-configs/$f" --out "$out/$tag/$n") \
                >"$out/$tag/$n.log" 2>&1; then
            elf=$(ls "$out/$tag/$n"/*.elf | head -1)
            "$OBJCOPY" -O binary "$elf" "$out/$tag/$n.bin"
            # Allocated sections: name, address and size (flags with A).
            "$READOBJ" --elf-output-style=GNU -S --wide "$elf" | awk '
                /^ *\[ *[0-9]+\]/ {
                    sub(/^ *\[ *[0-9]+\] */, "")
                    if ($7 ~ /A/ && $5 != "000000") print $1, $3, strtonum("0x" $5)
                }' >"$out/$tag/$n.sections"
            echo "ok" >"$out/$tag/$n.status"
        else
            echo "failed" >"$out/$tag/$n.status"
        fi
        echo "$tag $n: $(cat "$out/$tag/$n.status") ($(( $(date +%s) - t0 )) s)" >&2
    done
}

echo "building ${#names[@]} images at base" >&2
t_base=$(date +%s)
build base
t_base=$(( $(date +%s) - t_base ))
abandon_wc
(cd "$dir" && jj new "$rev_c" >/dev/null 2>&1) \
    || { echo "compare-images: cannot check out $rev in $dir" >&2; exit 2; }
echo "building ${#names[@]} images at rev" >&2
t_rev=$(date +%s)
build rev
t_rev=$(( $(date +%s) - t_rev ))
abandon_wc

diffs=0
defmt=0
printf '| image | base bytes | rev bytes | binary | allocated sections |\n'
printf '|---|---|---|---|---|\n'
for f in "${names[@]}"; do
    n=$(basename "$f" .kdl)
    sb=$(cat "$out/base/$n.status" 2>/dev/null || echo "?")
    sr=$(cat "$out/rev/$n.status" 2>/dev/null || echo "?")
    if [ "$sb" != ok ] || [ "$sr" != ok ]; then
        if [ "$sb" = "$sr" ] && [ "$sb" = failed ]; then
            printf '| %s | - | - | fails at both | - |\n' "$n"
        else
            printf '| %s | %s | %s | DIFFERENT | - |\n' "$n" "$sb" "$sr"
            diffs=$((diffs + 1))
        fi
        continue
    fi
    bb=$(stat -c %s "$out/base/$n.bin")
    br=$(stat -c %s "$out/rev/$n.bin")
    bin=identical
    sec=same
    cmp -s "$out/base/$n.sections" "$out/rev/$n.sections" || sec=DIFFERENT
    if ! cmp -s "$out/base/$n.bin" "$out/rev/$n.bin"; then
        bin=DIFFERENT
        if [ "$sec" = same ] \
            && python3 -I "$ROOT/scripts/compare-images-defmt.py" "$TOOLS" \
                "$out/base/$n"/*.elf "$out/base/$n.bin" "$out/rev/$n"/*.elf "$out/rev/$n.bin" \
                >"$out/$n.defmt"; then
            bin="defmt ids only"
            defmt=$((defmt + 1))
        fi
    fi
    if [ "$sec" != same ] || { [ "$bin" != identical ] \
            && ! { [ "$bin" = "defmt ids only" ] && [ "$allow_defmt" = 1 ]; }; }; then
        diffs=$((diffs + 1))
    fi
    printf '| %s | %s | %s | %s | %s |\n' "$n" "$bb" "$br" "$bin" "$sec"
done
total=$(( $(date +%s) - start ))
echo
echo "images: ${#names[@]}, different: $diffs, defmt ids only: $defmt; build at base ${t_base} s, at rev ${t_rev} s, total ${total} s"
[ "$diffs" = 0 ]
