#!/usr/bin/env bash
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# Firmware checks (the `fw/` workspace): every test config's image (each
# link fails above its flash budget, and the F103 boot stack guard,
# fw/check-boot-stack.sh, the H7 RAM placement guard,
# fw/check-h7-ram.sh, and the RP2040 SRAM placement guard,
# fw/check-rp-ram.sh, check it), the tick-code guard and clippy
# where its header asks, fmt, the fw-support tests. Run when a change
# touches what `fw/` builds.
#
# Usage: scripts/check-fw.sh [lint|images|tests...] [full] [--out DIR] [NAME...]
#   (none)    normal: the test configs in fw/test-configs/*.kdl, one image
#             per chip family and feature set: the images of the repo's
#             printers, the tightest images for the size budgets, and each
#             optional feature (I2C, SPI, accelerometer, socket modules, CAN
#             bridge, timed steps, F1 USB) in at least one image.
#   full      also fw/test-configs/full/*.kdl, every variation of those
#             (other boards of a family, a feature on another bus or board,
#             features left out, the bench image), and the F1 USB/CAN
#             refusals at build.rs and compile_error. Rarely: on demand, or
#             daily in CI.
#   lint      the static checks only: fmt and the guards' self-tests
#             (seconds). The landing gate runs every part's static checks
#             first
#   images    the images only: each test config's build and its checks,
#             in parallel lanes, and with `full` the refusals
#   tests     the tests of the host-testable crates only (rp-pio-can,
#             fw-support), and rp-pio-can's example images
#             Any of these may be combined; without one, all three run, in
#             the order lint, images, tests.
#   --out DIR copy each image to DIR/<name>/ (<board>-<link>.elf, and .uf2),
#             with DIR/<name>/print.txt (the `plan` text: options, hash,
#             `same as:`). Without it nothing beyond fw/target is kept, and
#             each build overwrites the last one in its lane.
#   NAME...   only these test configs (a file stem, looked up in the normal
#             set, then the full set; `full/NAME` is accepted), without the
#             fixed steps.
#
# Each file is one image: `cargo fw plan
# <file>` names its checks (`test:` line) and ELF, then the build,
# then `fw/check-tick-code.sh <elf>` at once if the header has `tick-code`,
# `fw/check-boot-stack.sh <elf>`, `fw/check-h7-ram.sh <elf>` and
# `fw/check-rp-ram.sh <elf>` (before another build overwrites the ELF), then `cargo fw clippy` if it has `clippy`. The stack frame check of the
# images with the stack below the statics (every STM32F103 image, K-618)
# is part of `cargo fw build` itself, so the build step fails on it; the
# fixed steps run its self-test (fw/check-stack-frames-test.sh) and the one of
# check-rp-ram.sh (fw/check-rp-ram-test.sh). All five
# image guards find the LLVM tools on PATH or in the Rust toolchain
# (fw/llvm-tools.sh).
#
# Adding a board or a build option: its most complete image is a test config
# in fw/test-configs/; further variations go in fw/test-configs/full/.
set -euo pipefail
source "$(dirname "$0")/checks-lib.sh"

usage() { echo "usage: $0 [lint|images|tests...] [full] [--out DIR] [NAME...]" >&2; exit 2; }
full=0
stages=""
out=
names=()
while [ $# -gt 0 ]; do
    case "$1" in
        full) full=1 ;;
        lint | images | tests) stages="$stages $1" ;;
        --out) [ $# -ge 2 ] || usage; out="$2"; shift ;;
        --out=*) out="${1#--out=}" ;;
        -*) usage ;;
        *) names+=("$1") ;;
    esac
    shift
done
# The stages asked for; none named: all three.
stage() { [ -z "$stages" ] || case "$stages " in *" $1 "*) return 0 ;; *) return 1 ;; esac; }
[ ${#names[@]} -eq 0 ] || [ -z "$stages" ] || [ "$stages" = " images" ] \
    || { echo "$0: NAME builds those images only: not with 'lint' or 'tests'" >&2; exit 2; }
if [ -n "$out" ]; then
    mkdir -p "$out"
    out="$(cd "$out" && pwd)"
fi

TC="$ROOT/fw/test-configs"

# The sets: names are [a-z0-9-]+ and unique across both.
check_names() {
    local f n seen=" "
    for f in "$TC"/*.kdl "$TC"/full/*.kdl; do
        n="$(basename "$f" .kdl)"
        [[ "$n" =~ ^[a-z0-9-]+$ ]] || fail "test config name '$f': expected [a-z0-9-]+.kdl"
        case "$seen" in *" $n "*) fail "test config '$n' is in both the normal and the full set" ;; esac
        seen="$seen$n "
    done
}
check_names

files=()
if [ ${#names[@]} -gt 0 ]; then
    for n in "${names[@]}"; do
        n="${n%.kdl}"
        [[ "$n" =~ ^(full/)?[a-z0-9-]+$ ]] \
            || fail "test config name '$n': a file stem [a-z0-9-]+ (or full/<stem>), not a path"
        if [ -f "$TC/$n.kdl" ]; then
            files+=("$TC/$n.kdl")
        elif [ -f "$TC/full/$n.kdl" ]; then
            files+=("$TC/full/$n.kdl")
        else
            fail "no test config '$n' in fw/test-configs or fw/test-configs/full"
        fi
    done
elif stage images; then
    files=("$TC"/*.kdl)
    [ "$full" = 0 ] || files+=("$TC"/full/*.kdl)
fi

# capture CMD...: run CMD (a timed step); its standard output in $CAPTURED.
CAPTURED=
capture() {
    local rc=0 t=$SECONDS
    say "$*"
    CAPTURED="$(timeout "$STEP_TIMEOUT" "$@")" || rc=$?
    record "$t" "$*"
    [ "$rc" -eq 0 ] || { printf '%s\n' "$CAPTURED" >&2; fail "$* (exit $rc)"; }
}

if [ ${#names[@]} -eq 0 ] && stage lint; then
    cd "$ROOT/fw"
    step cargo fmt --check
    step sh "$ROOT/fw/check-stack-frames-test.sh"
    step sh "$ROOT/fw/check-rp-ram-test.sh"
fi
cd "$ROOT"

# image FILE: one test config's image, its guards, and clippy if it asks.
# `set -e` does not work here (worker tests the lane's result): every command
# that matters is a step or has its own `|| fail`.
image() {
    local rel="${1#"$ROOT"/}" name checks elf
    name="$(basename "$1" .kdl)"
    capture "$KS_FW" plan --test-config "$rel"
    checks="$(sed -n 's/^test: *//p' <<<"$CAPTURED")"
    elf="$(sed -n 's/^elf: *//p' <<<"$CAPTURED")"
    [ -n "$checks" ] || fail "$rel: no 'test:' line in \`plan\` (not a test config?)"
    case "$elf" in
    "$CARGO_TARGET_DIR"/*) ;;
    *) fail "$rel: the image is not built in its lane, $CARGO_TARGET_DIR, but at '$elf'" ;;
    esac
    if [ -n "$out" ]; then
        mkdir -p "$out/$name" && printf '%s\n' "$CAPTURED" >"$out/$name/print.txt" \
            || fail "$rel: cannot write $out/$name/print.txt"
        step "$KS_FW" build --test-config "$rel" --out "$out/$name"
    else
        step "$KS_FW" build --test-config "$rel"
    fi
    case " $checks " in *" tick-code "*) step fw/check-tick-code.sh "$elf" ;; esac
    # Every image: it checks the F103 ones, passes the others with a note.
    step fw/check-boot-stack.sh "$elf"
    # Every image: it checks the H7 ones' RAM placement (K-665), passes the
    # others with a note.
    step fw/check-h7-ram.sh "$elf"
    # Every image: it checks the RP2040 ones' SRAM placement (K-1024),
    # passes the others with a note.
    step fw/check-rp-ram.sh "$elf"
    case " $checks " in *" clippy "*) step "$KS_FW" clippy --test-config "$rel" ;; esac
}

# The images are built in lanes, side by side: an image's link is one thread
# for seconds, and cargo runs one build at a time in a target directory.
# A lane has a target directory of its own; its images follow one another, so
# none replaces an ELF before its guards have read it. Every lane builds the
# dependencies again (CPU time, about 1 GB), so there are few: the images of
# one target and profile, in parts of at most LANE_IMAGES, chip by chip.
LANE_IMAGES=8
# $work/lanes/NAME lists a lane's files, $work/logs/NAME is its output.

# lane NAME: in a subshell of its own. Two runs in one workspace (a check by
# hand during another) must not share a lane at the same time: its lock.
lane() {
    local f t
    export CARGO_TARGET_DIR="$ROOT/fw/target/lanes/$1"
    STEP_TIMES=()
    { mkdir -p "$ROOT/fw/target/lanes" && exec 8>"$CARGO_TARGET_DIR.lock" && flock 8; } \
        || fail "cannot lock the lane $1"
    while read -r f; do
        [ ! -e "$work/failed" ] || return 0
        basename "$f" .kdl >"$work/at/$1"
        t=$SECONDS
        image "$f" </dev/null
        : >"$work/images/$(basename "$f" .kdl)" || fail "cannot write in $work"
        printf '    %s: passed (%s)\n' "$(basename "$f" .kdl)" "$(fmt_secs $((SECONDS - t)))" >&3
    done <"$work/lanes/$1"
}

# worker: takes lanes nobody has taken until none is left.
worker() {
    local l t
    for l in "${lanes[@]}"; do
        # O_EXCL: one worker gets it. Not mkdir: that of uutils (Ubuntu) can
        # succeed for two at once.
        (set -C && : >"$work/taken/$l") 2>/dev/null || continue
        t=$SECONDS
        if (lane "$l") >"$work/logs/$l" 2>&1; then
            printf '%s\n' $((SECONDS - t)) >"$work/passed/$l"
        else
            printf '%s\n' "$l" >>"$work/failed"
        fi
    done
}

# end_tree PID: ends a process and all below it. Stopped first, so that it
# starts no other meanwhile.
end_tree() {
    local p
    kill -STOP "$1" 2>/dev/null || return 0
    for p in $(pgrep -P "$1" || true); do end_tree "$p"; done
    kill "$1" 2>/dev/null || true
    kill -CONT "$1" 2>/dev/null || true
}

if [ ${#files[@]} -gt 0 ]; then
    build_ks_fw
    work="$(mktemp -d)"
    # The lanes do not get the terminal's signals: end them with the script.
    trap 'for p in $(jobs -p); do end_tree "$p"; done; wait; rm -rf "$work"' EXIT
    trap 'exit 130' INT TERM HUP
    mkdir "$work/lanes" "$work/logs" "$work/taken" "$work/passed" "$work/images" "$work/at"
    for f in "${files[@]}"; do
        plan="$(timeout "$STEP_TIMEOUT" "$KS_FW" plan --test-config "${f#"$ROOT"/}")" || fail "$KS_FW plan --test-config ${f#"$ROOT"/}"
        l="$(sed -nE 's/^command: .* --profile (\S+) .*--target (\S+) --features ([^ )]+).*/\2.\1 \3/p' <<<"$plan")"
        [[ "$l" =~ ^[a-z0-9._-]+\ [a-z0-9,_-]+$ ]] \
            || fail "$f: no profile, target and features in \`plan\`'s 'command:' line"
        printf '%s %s\n' "$l" "$f" >>"$work/plan"
    done
    n=0 last=
    while read -r l _ f; do
        [ "$l" = "$last" ] || n=0
        printf '%s\n' "$f" >>"$work/lanes/$l.$((n / LANE_IMAGES + 1))"
        n=$((n + 1)) last="$l"
    done < <(LC_ALL=C sort "$work/plan")
    # The longest first.
    mapfile -t lanes < <(cd "$work/lanes" && wc -l -- * | sort -rn | awk '$2 != "total" { print $2 }')
    cpus="$(getconf _NPROCESSORS_ONLN)"
    workers=$((cpus / 2 < ${#lanes[@]} ? cpus / 2 : ${#lanes[@]}))
    say "${#files[@]} images in ${#lanes[@]} lanes, ${workers/#0/1} at a time"
    exec 3>&2
    for _ in $(seq "${workers/#0/1}"); do worker & done
    wait
    exec 3>&-
    # A failed lane's output comes last.
    for l in "${lanes[@]}"; do
        [ -e "$work/passed/$l" ] || continue
        cat "$work/logs/$l" >&2
        STEP_TIMES+=("$(cat "$work/passed/$l")"$'\t'"$(wc -l <"$work/lanes/$l") images, $l")
    done
    if [ -e "$work/failed" ]; then
        while read -r l; do cat "$work/logs/$l" >&2; done <"$work/failed"
        fail "images: $(while read -r l; do cat "$work/at/$l"; done <"$work/failed" | tr '\n' ' ')"
    fi
    # An image that nobody built must not count as a pass.
    for f in "${files[@]}"; do
        [ -e "$work/images/$(basename "$f" .kdl)" ] || fail "images: $(basename "$f" .kdl) was not checked"
    done
fi

if [ "$full" = 1 ] && [ ${#names[@]} -eq 0 ] && stage images; then
    # USB and CAN share the F103's packet SRAM. cargo fw refuses the
    # pair at plan time (scripts/check-fw-config.sh), so these two steps feed
    # the firmware an options file directly to prove its own refusals: the
    # only raw cargo builds left (fw/test-configs/refusals/).
    cd "$ROOT/fw"
    expect_refusal 'share one 512-byte packet SRAM' \
        env "KISEKI_FW_BUILD_OPTIONS=$TC/refusals/f1-usb-can-bridge.options.kdl" DEFMT_LOG=off \
        cargo build --profile release-small -p kiseki-fw-stm32 --target thumbv7m-none-eabi \
        --features stm32f103cb
    expect_refusal 'share one 512-byte packet SRAM' \
        env "KISEKI_FW_BUILD_OPTIONS=$TC/refusals/f1-usb.options.kdl" DEFMT_LOG=off \
        cargo rustc -p kiseki-fw-stm32 --profile release-small --target thumbv7m-none-eabi \
        --features stm32f103cb -- --cfg link_can
    # precise-dma on the STM32G0 (K-650): refused by build.rs as by the plan.
    expect_refusal 'is built for the STM32H7 only' \
        env "KISEKI_FW_BUILD_OPTIONS=$TC/refusals/g0-precise-dma.options.kdl" DEFMT_LOG=info \
        cargo build --profile release -p kiseki-fw-stm32 --target thumbv6m-none-eabi \
        --features stm32g0b1re
    # The removed precise-interrupt (user decision 2026-12-20): refused by
    # build.rs with a pointer to precise-ring, as by the config.
    expect_refusal 'step-output "precise-interrupt" is removed; use step-output "precise-ring"' \
        env "KISEKI_FW_BUILD_OPTIONS=$TC/refusals/g0-precise-interrupt.options.kdl" DEFMT_LOG=info \
        cargo build --profile release -p kiseki-fw-stm32 --target thumbv6m-none-eabi \
        --features stm32g0b1re
    # Burst with eight motors on three STEP ports of an STM32G0: a limit
    # of 0, refused by build.rs as by the plan.
    expect_refusal 'burst step output: a motion tick with 8 motors on 3 STEP ports at one step per tick does not fit (G0_BURST_COST' \
        env "KISEKI_FW_BUILD_OPTIONS=$TC/refusals/g0-burst-ports-limit-0.options.kdl" DEFMT_LOG=info \
        cargo build --profile release -p kiseki-fw-stm32 --target thumbv6m-none-eabi \
        --features stm32g0b1re
    # The UART host link on the STM32G0 (built for the F4 only so far).
    expect_refusal 'the UART link is built for the STM32F4 family only so far' \
        env "KISEKI_FW_BUILD_OPTIONS=$TC/refusals/g0-uart-link.options.kdl" DEFMT_LOG=info \
        cargo build --profile release -p kiseki-fw-stm32 --target thumbv6m-none-eabi \
        --features stm32g0b1re
    # A UART baud rate on a USB link (only a hand-written options file can
    # carry one there).
    expect_refusal 'is not a UART link (only a UART link has a baud rate)' \
        env "KISEKI_FW_BUILD_OPTIONS=$TC/refusals/f4-usb-uart-baud.options.kdl" DEFMT_LOG=info \
        cargo build --profile release -p kiseki-fw-stm32 --target thumbv7em-none-eabihf \
        --features stm32f446ze
    # precise-ring on an STM32F103 whose statics leave the stack less
    # than its 5 KiB floor (the Sovol Zero's toolhead: CB, 20 KiB):
    # refused by the link with the reason.
    cd "$ROOT"
    expect_refusal 'step-output precise-ring (its event ring and merger) does not fit the RAM of this image' \
        cargo fw build --board sovol-zero-toolhead \
        --config-node 'firmware { step-output "precise-ring"; }'
    cd "$ROOT/fw"
    # The SKR Pico with a `status-pin`: an option the RP2040 image does
    # not build yet (its LED chain in use passes).
    expect_refusal '`status-pin`: not built in kiseki-fw-rp yet' \
        env "KISEKI_FW_BUILD_OPTIONS=$TC/refusals/skr-pico-status-pin.options.kdl" DEFMT_LOG=info \
        cargo build --profile release -p kiseki-fw-rp --target thumbv6m-none-eabi \
        --features rp2040
    # The PIO step output on a board without steppers (the Eddy USB): the
    # config refuses it already; build.rs refuses an options file too.
    expect_refusal 'has no stepper, so the step output has nothing to drive' \
        env "KISEKI_FW_BUILD_OPTIONS=$TC/refusals/eddy-usb-precise-pio.options.kdl" DEFMT_LOG=info \
        cargo build --profile release -p kiseki-fw-rp --target thumbv6m-none-eabi \
        --features rp2040
fi

# The fw-support tests last: the longest fixed step (minutes).
if [ ${#names[@]} -eq 0 ] && stage tests; then
    cd "$ROOT/fw"
    step cargo clippy -p rp-pio-can --target thumbv6m-none-eabi -- -D warnings
    step cargo clippy -p rp-pio-can-example --target thumbv6m-none-eabi -- -D warnings
    step cargo build --release -p rp-pio-can-example --target thumbv6m-none-eabi
    objdump="$(sh -c '. ./llvm-tools.sh; llvm_tool llvm-objdump' ./llvm-tools.sh)" || fail "no llvm-objdump"
    for i in echo bench; do
        step rp-pio-can-example/check-ram.sh "$objdump" "target/thumbv6m-none-eabi/release/$i"
    done
    step cargo test -p rp-pio-can --target x86_64-unknown-linux-gnu
    step cargo test -p kiseki-fw-support --features build --target x86_64-unknown-linux-gnu
    cd "$ROOT"
fi

if [ ${#names[@]} -gt 0 ]; then
    finish "${names[*]}"
elif [ -n "$stages" ]; then
    label="${stages# }"
    [ "$full" = 0 ] || label="$label, full"
    finish "$label"
elif [ "$full" = 1 ]; then
    finish full
else
    finish "normal; 'full' builds every variation"
fi
