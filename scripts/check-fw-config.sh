#!/usr/bin/env bash
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# The firmware configurations: every board, printer config device and build
# option resolved by the build tool (`cargo build-fw ... --print`), and the
# flash plans. It builds no image and touches no board (the flash plans are
# dry runs). Part of the everyday checks. Add a line when a board, config,
# device or build option is added.
#
# Usage: scripts/check-fw-config.sh
set -euo pipefail
source "$(dirname "$0")/checks-lib.sh"
cd "$ROOT"

bfw() { step cargo build-fw "$@" --print; }
F1_USB=fw/test-configs/boards/stm32f103-usb-check.board.kdl

# Every board, board mode.
bfw configs/boards/btt-skr-mini-e3-v3.0.board.kdl --board
bfw btt-ebb36-v1.2 --board
bfw btt-octopus-v1.1-h723 --board
bfw btt-manta-m8p-v2.0 --board
bfw btt-eddy-usb --board
bfw sovol-zero-main --board
bfw sovol-zero-toolhead --board

# Every device of the representative printer configs.
bfw configs/printers/ender3-skr-mini-test-fixture.kdl --device main
bfw configs/printers/trident-manta-ebb36.kdl --device main
bfw configs/printers/ender3-skr-mini-eddy.kdl --device main
bfw configs/printers/ender3-skr-mini-eddy.kdl --device eddy
bfw configs/printers/trident-manta-ebb36.kdl --device tool
bfw configs/printers/sovol-zero.kdl --device main
bfw configs/printers/sovol-zero.kdl --device toolhead

# The owner's machines (configs/machines/): they resolve, nothing more.
bfw configs/machines/deadender.kdl --device main
bfw configs/machines/deadender.kdl --device eddy
bfw configs/machines/bigfoot.kdl --device main
bfw configs/machines/bigfoot.kdl --device tool
bfw configs/machines/crankyfrank.kdl --device main
bfw configs/machines/crankyfrank.kdl --device toolhead

# scripts/deploy.sh reads a config's device list from this refusal (K-733:
# the line lost its `error: ` prefix and the parser stopped matching).
step sh -c 'out=$(cargo build-fw configs/machines/bigfoot.kdl --device / --print 2>&1 || true);
    [ "$(printf "%s\n" "$out" | sed -n "s/.*devices: //p" | tr -d ,)" = "main tool" ]'

# The SPI bus option: only from an `spi-bus` declaration (none in the repo's
# real configs).
expect_no_out 'spi-bus' cargo build-fw btt-manta-m8p-v2.0 --board --print
expect_out 'spi-bus "MOT-SPI"' cargo build-fw btt-manta-m8p-v2.0 --board \
    --config-node 'spi-bus "drivers" from="main:MOT-SPI"' --print

# The driver table's socket modules: from the steppers, or board mode's
# firmware node.
expect_out 'socket-modules "M1=tmc2209,M2=tmc2209,M3=tmc2209,M4=tmc2209,M5=tmc2209"' \
    cargo build-fw configs/printers/trident-manta-ebb36.kdl --device main --print
expect_out 'socket-modules "M2=tmc5160,M5=tmc2209@1"' \
    cargo build-fw btt-manta-m8p-v2.0 --board --config-node 'spi-bus "d" from="main:MOT-SPI"' \
    --config-node 'firmware { socket-modules "M5=tmc2209@1" "M2=tmc5160"; }' --print

# The comm pins of sockets no module uses: board order, the default dropped
# (the unit tests pin that `pull-up` alone leaves no option).
expect_out 'comm-pin-idle "M2=high,M6=float"' \
    cargo build-fw btt-manta-m8p-v2.0 --board \
    --config-node 'firmware { comm-pin-idle "M6=float" "M2=high" "M3=pull-up"; }' --print
# `low` on a socket whose SPI bus the image opens (by name and by pins), and
# on the Manta's 470 ohm pull-up.
expect_refusal 'chip select asserted' \
    cargo build-fw btt-octopus-v1.1-h723 --board --config-node 'spi-bus "s" from="main:SPI1"' \
    --config-node 'firmware { comm-pin-idle "MOTOR3=low"; }' --print
expect_refusal 'chip select asserted' \
    cargo build-fw btt-octopus-v1.1-h723 --board \
    --config-node 'spi-bus "s" sck="main:@PA5" miso="main:@PA6" mosi="main:@PA7"' \
    --config-node 'firmware { comm-pin-idle "MOTOR3=low"; }' --print
expect_refusal '470 ohm pull-up' \
    cargo build-fw btt-manta-m8p-v2.0 --board --config-node 'firmware { comm-pin-idle "M3=low"; }' --print
bfw fw/test-configs/full/manta-comm-pin-idle.kdl

# The CAN bridge option (no repo config declares a bridge).
expect_out 'can-bridge "can"' \
    cargo build-fw btt-manta-m8p-v2.0 --board --config-node 'bridge "can" interface="can0"' --print
expect_out 'can-bridge "can"' \
    cargo build-fw sovol-zero-main --board --config-node 'bridge "can" interface="can0"' --print

# Analyser mirrors (K-631): `stepper-mirror` gives `step-mirror` in a normal
# image (no repo config has one); the Zero's STEP pins span three ports and
# its X STEP (PE1) has no free port-E header pin.
expect_out 'step-mirror "PC9,-/PD10,PD8/PD9,PA8/PA9"' \
    cargo build-fw fw/test-configs/full/zero-main-mirror.kdl --print
expect_refusal 'is not on port E' \
    cargo build-fw sovol-zero-main --board \
    --config-node 'stepper-mirror { stepper "X" step="main:EXP1.7"; }' --print
# A pin the board uses (here the X STEP port's board input TWINE_DET) is
# refused by the plan, as by the firmware build.
expect_refusal 'used on board sovol-zero-main by input `TWINE_DET`' \
    cargo build-fw sovol-zero-main --board \
    --config-node 'stepper-mirror { stepper "X" step="main:TWINE_DET"; }' --print
expect_out 'step-mirror "PD6,PB8/PB9,PB5"' cargo build-fw fw/test-configs/skr-mirror.kdl --print

# precise-dma (K-650): the STM32H7's precise step output (the Zero main
# board and the Octopus H723); refused on the G0 and the F1, and
# precise-interrupt refused on the H7.
expect_out 'step-output "precise-dma"' \
    cargo build-fw fw/test-configs/zero-main-precise-dma.kdl --print
expect_out 'step-output "precise-dma"' \
    cargo build-fw fw/test-configs/full/octopus-precise-dma.kdl --print
expect_out 'step-mirror "PC9,-/PD10,PD8/PD9,PA8/PA9"' \
    cargo build-fw fw/test-configs/full/zero-main-precise-dma-mirror.kdl --print
# K-697: the bench-only steps-per-tick limit by hand on precise-dma (the
# overrun guard stays in force; build.rs refuses it without bench-stream).
expect_out 'steps-per-tick-limit' \
    cargo build-fw fw/test-configs/full/zero-main-precise-dma-limit.kdl --print
expect_refusal 'built for the STM32H7 only' \
    cargo build-fw configs/boards/btt-skr-mini-e3-v3.0.board.kdl --board \
    --config-node 'firmware { step-output "precise-dma"; }' --print
expect_refusal 'built for the STM32H7 only' \
    cargo build-fw btt-ebb36-v1.2 --board --config-node 'firmware { step-output "precise-dma"; }' --print
expect_refusal 'STM32G0 only' \
    cargo build-fw sovol-zero-main --board \
    --config-node 'firmware { step-output "precise-interrupt"; }' --print

# precise-ring (K-736): the STM32G0's ring step output (the SKR image in
# the normal set, the bench image and the EBB36 in full/); refused on the
# H7 with the precise-dma hint.
expect_out 'step-output "precise-ring"' \
    cargo build-fw fw/test-configs/skr-precise-ring.kdl --print
expect_out 'step-mirror "PB5,PB8,PB9"' \
    cargo build-fw fw/test-configs/full/skr-bench-precise-ring-mirror.kdl --print
expect_out 'step-output "precise-ring"' \
    cargo build-fw fw/test-configs/full/ebb36-precise-ring.kdl --print
expect_refusal 'STM32G0 only' \
    cargo build-fw sovol-zero-main --board \
    --config-node 'firmware { step-output "precise-ring"; }' --print

# The accelerometer option: only with the node, not from its declared bus
# (no real config declares one yet).
expect_out 'accelerometer "ADXL345"' \
    cargo build-fw btt-ebb36-v1.2 --board --config-node 'spi-bus "accel" from="main:SPI2"' \
    --config-node 'accelerometer "a" from="main:ADXL345" bus="accel"' --print
expect_no_out 'accelerometer "' \
    cargo build-fw btt-ebb36-v1.2 --board --config-node 'spi-bus "accel" from="main:SPI2"' --print

# The LIS2DW12 accelerometer (ksk-bthe; build-check fixture board, no real
# board): the chip from the board resource's kind.
expect_out 'accelerometer "LIS2DW"' \
    cargo build-fw fw/test-configs/boards/stm32g0b1-lis2dw-check.board.kdl --board \
    --config-node 'spi-bus "accel" from="main:SPI2"' \
    --config-node 'accelerometer "a" from="main:LIS2DW" bus="accel"' --print

# The F1's hardware SPI bus (ksk-nadl): the toolhead's SPI2, opened when
# declared.
expect_out 'spi-bus "SPI2"' \
    cargo build-fw sovol-zero-toolhead --board \
    --config-node 'spi-bus "accel" from="main:SPI2"' --print

# The toolhead's LIS2DW12 on that SPI2 (ksk-iwoq).
expect_out 'accelerometer "LIS2DW"' \
    cargo build-fw sovol-zero-toolhead --board \
    --config-node 'spi-bus "accel" from="main:SPI2"' \
    --config-node 'accelerometer "a" from="main:LIS2DW" bus="accel"' --print

# The toolhead's LDC1612 bus on I2C2 (K-553), alone and beside the
# LIS2DW12 (both: DMA1 channels 4 and 5 shared, one sensor at a time).
expect_out 'i2c-bus "I2C2"' \
    cargo build-fw sovol-zero-toolhead --board \
    --config-node 'i2c-bus "probe" from="main:I2C2"' --print
expect_out 'i2c-bus "I2C2"' \
    cargo build-fw sovol-zero-toolhead --board \
    --config-node 'i2c-bus "probe" from="main:I2C2"' \
    --config-node 'spi-bus "accel" from="main:SPI2"' \
    --config-node 'accelerometer "a" from="main:LIS2DW" bus="accel"' --print

# The F1 USB link (ksk-pirk; build-check fixture board, no real board):
# Katapult over USB, and USB with a CAN bridge refused (they share the
# F103's packet SRAM).
expect_out 'method        katapult (bootloader katapult, USB link)' \
    cargo build-fw "$F1_USB" --board --config-node 'link "usb" id="f1"' \
    --config-node 'firmware { status-pin "PC13"; }' --flash --print
expect_refusal 'share one 512-byte packet SRAM' \
    cargo build-fw "$F1_USB" --board --config-node 'link "usb"' \
    --config-node 'bridge "can" interface="can0"' --config-node 'firmware { status-pin "PC13"; }' --print

# The I2C bus: only from an `i2c-bus` declaration (board mode declares the
# board probe's).
expect_no_out 'i2c-bus' cargo build-fw configs/boards/btt-skr-mini-e3-v3.0.board.kdl --board --print
expect_out 'i2c-bus "LDC-I2C"' cargo build-fw btt-eddy-usb --board --print

# Test config mode (fw/test-configs/): the header's checks and the
# equivalent command; a test config refuses the flags it names itself.
expect_out 'test:     clippy tick-code' cargo build-fw fw/test-configs/skr-precise-interrupt.kdl --print
expect_out "same as:  cargo build-fw btt-ebb36-v1.2 --board --config-node 'i2c-bus" \
    cargo build-fw fw/test-configs/ebb36-i2c-spi-adxl.kdl --print
expect_out 'same as:  cargo build-fw fw/test-configs/../../configs/printers/trident-manta-ebb36.kdl --device tool' \
    cargo build-fw fw/test-configs/trident-tool.kdl --print
expect_refusal 'is a test config' cargo build-fw fw/test-configs/skr.kdl --set step-mirror=PB5 --print
# The F103 image with logging on, whose boot stack fw/check-boot-stack.sh
# checks (K-615).
expect_out 'log "on"' cargo build-fw fw/test-configs/zero-toolhead-eddy-lis2dw-log.kdl --print

# The former option variables are refused with their config spelling; other
# KISEKI_* variables are not build options (user decision 2026-12-08).
expect_refusal 'KISEKI_LINK is no longer read' \
    env KISEKI_LINK=usb cargo build-fw fw/test-configs/skr.kdl --print
expect_out 'test:     tick-code' \
    env KISEKI_VCAN=x cargo build-fw fw/test-configs/skr.kdl --print

# The flash plan (dry run: touches no board, runs no probe-rs).
bfw configs/printers/ender3-skr-mini-eddy.kdl --device main --flash --flash-method probe-rs
expect_out 'method        katapult' \
    cargo build-fw configs/printers/ender3-skr-mini-eddy.kdl --device main --flash --print
expect_out 'method        rp2040-rom' \
    cargo build-fw configs/printers/ender3-skr-mini-eddy.kdl --device eddy --flash --print
expect_out 'method        rp2040-rom' \
    cargo build-fw btt-eddy-usb --board --config-node 'link "usb" id="eddy"' --flash --print
expect_out 'method        katapult' \
    cargo build-fw configs/printers/trident-manta-ebb36.kdl --device main --flash --print
expect_out 'method        katapult over CAN' \
    cargo build-fw configs/printers/trident-manta-ebb36.kdl --device tool --flash --print
expect_out 'method        katapult (bootloader katapult, USB link)' \
    cargo build-fw configs/printers/sovol-zero.kdl --device main --flash --print
expect_out 'method        katapult over CAN' \
    cargo build-fw configs/printers/sovol-zero.kdl --device toolhead --flash --print

finish
