#!/usr/bin/env bash
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# Firmware checks (the `fw/` workspace): images (each link fails above its
# flash budget), the tick-code guard, clippy, fmt, fw-support tests. Run when
# a change touches what `fw/` builds.
#
# Usage: scripts/check-fw.sh [full]
#   (none)  normal: one image per chip family and feature set, each built
#           and linted once: the images of the repo's printers, the
#           tightest images for the size budgets, and each optional feature
#           (I2C, SPI, accelerometer, socket modules, CAN bridge, timed
#           steps, F1 USB) in at least one image.
#   full    also every variation of those: other boards of a family, a
#           feature on another bus or board, features left out (the "off"
#           side of a cfg), the bench image, the F1 USB/CAN refusals at
#           build.rs and compile_error. Rarely: on demand, or daily in CI.
#
# Adding a board or a build option: its most complete image goes in the
# normal set; further variations go in the full set.
set -euo pipefail
source "$(dirname "$0")/checks-lib.sh"

full=0
for arg in "$@"; do
    case "$arg" in
        full) full=1 ;;
        *) echo "usage: $0 [full]" >&2; exit 2 ;;
    esac
done

F1_USB=fw/check-boards/stm32f103-usb-check.board.kdl
EBB='DEFMT_LOG=off KISEKI_BOARD=btt-ebb36-v1.2'
LIS2DW='DEFMT_LOG=off KISEKI_BOARD=fw/check-boards/stm32g0b1-lis2dw-check.board.kdl KISEKI_SPI_BUS=SPI2 KISEKI_ACCELEROMETER=LIS2DW'
ZERO_TOOL='KISEKI_BOARD=sovol-zero-toolhead KISEKI_STATUS_PIN=PC13 KISEKI_UNUSED_MOTORS=E'
MANTA_SOCKETS='KISEKI_BOARD=btt-manta-m8p-v2.0 KISEKI_SPI_BUS=MOT-SPI KISEKI_SOCKET_MODULES=M1=tmc2209,M2=tmc5160'
SMALL_ELF=target/thumbv6m-none-eabi/release-small/kiseki-fw-stm32
F1_ELF=target/thumbv7m-none-eabi/release/kiseki-fw-stm32

# fwstep 'VAR=x VAR2=y' CMD...: run CMD in fw/ with those variables set.
fwstep() {
    local vars="$1"
    shift
    # shellcheck disable=SC2086 # the variables are words on purpose
    step env $vars "$@"
}

# One real image through the build tool, from the top directory: the
# tightest (EBB36 CAN, the Trident toolhead).
cd "$ROOT"
step cargo build-fw configs/printers/trident-manta-ebb36.kdl --device tool

cd "$ROOT/fw"
step cargo fmt --check
step cargo test -p kiseki-fw-support --features build --target x86_64-unknown-linux-gnu

# --- STM32G0, 512 KiB (SKR Mini E3 V3.0, the default board) ---
step cargo build --release
step ./check-tick-code.sh
fwstep 'KISEKI_STEP_OUTPUT=timed' cargo build --release
step ./check-tick-code.sh
fwstep 'KISEKI_STEP_OUTPUT=timed' cargo clippy --release
fwstep 'KISEKI_I2C_BUS=EXP1.4,EXP1.5' cargo clippy --release
if [ "$full" = 1 ]; then
    fwstep 'KISEKI_I2C_BUS=EXP1.4,EXP1.5' cargo build --release
    fwstep 'KISEKI_I2C_BUS=EXP1.8,EXP1.6' cargo build --release
    fwstep 'KISEKI_STEP_OUTPUT=timed KISEKI_STEP_MIRROR=PB5,PB8,PB9' cargo build --release --features bench-stream
fi

# --- STM32G0, 128 KiB (EBB36, the size profile) ---
fwstep "$EBB KISEKI_I2C_BUS=I2C.3,I2C.4 KISEKI_SPI_BUS=SPI2 KISEKI_ACCELEROMETER=ADXL345" cargo build-small
step ./check-tick-code.sh "$SMALL_ELF"
fwstep "$EBB KISEKI_SPI_BUS=SPI2 KISEKI_ACCELEROMETER=ADXL345" cargo clippy-small
# The LIS2DW12 accelerometer (ksk-bthe), on its fixture board.
fwstep "$LIS2DW" cargo build-small
fwstep "$LIS2DW" cargo clippy-small
if [ "$full" = 1 ]; then
    fwstep "$EBB" cargo build-small
    fwstep "$EBB KISEKI_LINK=usb" cargo build-small
    fwstep "$EBB KISEKI_I2C_BUS=I2C.3,I2C.4" cargo build-small
    fwstep "$EBB KISEKI_SPI_BUS=SPI1" cargo build-small
    step ./check-tick-code.sh "$SMALL_ELF"
    fwstep "$EBB KISEKI_UNUSED_MOTORS=E" cargo build-small
    step ./check-tick-code.sh "$SMALL_ELF"
    fwstep "$EBB" cargo clippy-small
    fwstep "$EBB KISEKI_SPI_BUS=SPI1" cargo clippy-small
fi

# --- STM32H723 (Manta M8P V2.0: the Trident; Octopus H723) ---
fwstep "$MANTA_SOCKETS" cargo build-h7
fwstep "$MANTA_SOCKETS" cargo clippy-h7
fwstep 'KISEKI_BOARD=btt-manta-m8p-v2.0 KISEKI_CAN_BRIDGE=can' cargo build-h7
fwstep 'KISEKI_BOARD=btt-manta-m8p-v2.0 KISEKI_CAN_BRIDGE=can' cargo clippy-h7
if [ "$full" = 1 ]; then
    fwstep 'KISEKI_BOARD=btt-octopus-v1.1-h723' cargo build-h7
    fwstep 'KISEKI_BOARD=btt-manta-m8p-v2.0' cargo build-h7
    fwstep 'KISEKI_BOARD=btt-octopus-v1.1-h723 KISEKI_SPI_BUS=SPI1' cargo build-h7
    fwstep 'KISEKI_BOARD=btt-manta-m8p-v2.0 KISEKI_SPI_BUS=SPI3' cargo build-h7
    fwstep 'KISEKI_BOARD=btt-octopus-v1.1-h723' cargo clippy-h7
    fwstep 'KISEKI_BOARD=btt-manta-m8p-v2.0' cargo clippy-h7
    fwstep 'KISEKI_BOARD=btt-octopus-v1.1-h723 KISEKI_SPI_BUS=SPI1' cargo clippy-h7
    fwstep 'KISEKI_BOARD=btt-manta-m8p-v2.0 KISEKI_SPI_BUS=SPI3' cargo clippy-h7
fi

# --- STM32H750 (Sovol Zero main board) ---
fwstep 'KISEKI_BOARD=sovol-zero-main KISEKI_SPI_BUS=DRV-SPI' cargo build-h750
fwstep 'KISEKI_BOARD=sovol-zero-main KISEKI_SPI_BUS=DRV-SPI' cargo clippy-h750
if [ "$full" = 1 ]; then
    fwstep 'KISEKI_BOARD=sovol-zero-main' cargo build-h750
    fwstep 'KISEKI_BOARD=sovol-zero-main' cargo clippy-h750
    fwstep 'KISEKI_BOARD=sovol-zero-main KISEKI_CAN_BRIDGE=can' cargo build-h750
    fwstep 'KISEKI_BOARD=sovol-zero-main KISEKI_CAN_BRIDGE=can' cargo clippy-h750
fi

# --- STM32F103 (Sovol Zero toolhead; the USB fixture board) ---
fwstep "KISEKI_BOARD=$F1_USB KISEKI_STATUS_PIN=PC13" cargo build-f1
fwstep "KISEKI_BOARD=$F1_USB KISEKI_STATUS_PIN=PC13" cargo clippy-f1
fwstep "$ZERO_TOOL KISEKI_SPI_BUS=SPI2 KISEKI_ACCELEROMETER=LIS2DW" cargo build-f1
step ./check-tick-code.sh "$F1_ELF"
fwstep "$ZERO_TOOL KISEKI_SPI_BUS=SPI2 KISEKI_ACCELEROMETER=LIS2DW" cargo clippy-f1
if [ "$full" = 1 ]; then
    fwstep "$ZERO_TOOL KISEKI_SPI_BUS=SPI2" cargo build-f1
    fwstep "$ZERO_TOOL KISEKI_SPI_BUS=SPI2" cargo clippy-f1
    fwstep "$ZERO_TOOL" cargo build-f1
    fwstep "$ZERO_TOOL" cargo clippy-f1
    # USB and CAN share the F103's packet SRAM: refused by build.rs ...
    expect_refusal 'share one 512-byte packet SRAM' \
        env "KISEKI_BOARD=$F1_USB" KISEKI_STATUS_PIN=PC13 KISEKI_CAN_BRIDGE=can cargo build-f1
    # ... and by the firmware's compile_error.
    expect_refusal 'share one 512-byte packet SRAM' \
        env "KISEKI_BOARD=$F1_USB" KISEKI_STATUS_PIN=PC13 cargo rustc -p kiseki-fw-stm32 \
        --release --target thumbv7m-none-eabi --no-default-features --features stm32f103re -- --cfg link_can
fi

# --- RP2040 (BTT Eddy USB with its probe) ---
fwstep 'KISEKI_I2C_BUS=LDC-I2C' cargo build-rp
(cd "$ROOT" && step cargo run -q -p kiseki-uf2 -- \
    fw/target/thumbv6m-none-eabi/release/kiseki-fw-rp fw/target/kiseki-eddy-usb.uf2)
fwstep 'KISEKI_I2C_BUS=LDC-I2C' cargo clippy-rp
if [ "$full" = 1 ]; then
    step cargo clippy-rp
fi

if [ "$full" = 1 ]; then
    finish full
else
    finish "normal; 'full' builds every variation"
fi
