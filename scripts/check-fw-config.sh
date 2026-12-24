#!/usr/bin/env bash
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.

# The firmware configurations: every board, printer config device and build
# option resolved by the build tool (`cargo fw plan ...`), and the
# flash plans. It builds no image and touches no board (the flash plans are
# dry runs). Part of the everyday checks. Add a line when a board, config,
# device or build option is added.
#
# Usage: scripts/check-fw-config.sh
set -euo pipefail
source "$(dirname "$0")/checks-lib.sh"
cd "$ROOT"

build_ks_fw
bfw() { step "$KS_FW" plan "$@"; }
F1_USB=fw/test-configs/boards/stm32f103-usb-check.board.kdl

# Every board, board mode.
bfw --board configs/boards/btt-skr-mini-e3-v3.0.board.kdl
bfw --board btt-ebb36-v1.2
bfw --board btt-octopus-v1.1-h723
bfw --board btt-manta-m8p-v2.0
bfw --board btt-eddy-usb
# The SKR Pico (RP2040): its options resolve, with the LED chain off
# (board mode derives `neopixel "off"` without a `neopixel` node) and in
# use (the test configs, the sim config), and as the `motors-only` bench
# image.
bfw --board btt-skr-pico-v1.0
bfw --board btt-skr-pico-v1.0 --set motors-only=1
bfw --test-config fw/test-configs/skr-pico.kdl
bfw --test-config fw/test-configs/full/skr-pico-log-off.kdl
bfw --test-config fw/test-configs/full/skr-pico-mirror.kdl
bfw --test-config fw/test-configs/full/skr-pico-software-pwm.kdl
bfw --config configs/machines/skr-pico-bench.kdl --device main --set motors-only=1
# The SKR Pico bench image (`bench-stream` on the `motors-only` image, tick
# statistics) with the hand-set step limit, from the test config and from
# the bench board's config.
expect_out 'steps-per-tick-limit "25"' \
    "$KS_FW" plan --test-config fw/test-configs/skr-pico-bench.kdl
bfw --config configs/machines/skr-pico-bench.kdl --device main --set motors-only=1 \
    --features bench-stream --set steps-per-tick-limit=25
expect_out 'neopixel "board"' \
    "$KS_FW" plan --config configs/sim/cartesian-skr-pico.kdl --device main
expect_refusal 'built for the STM32 only' \
    "$KS_FW" plan --board btt-skr-pico-v1.0 --config-node 'firmware { step-output "precise-ring"; }'
# The PIO step output (RP2040 only, at most four motors): the printer
# image from its test config, from the board and from a printer config
# (the simulated SKR Pico with the option); its bench images (the halt's
# self-test, the PIO1 analyser mirrors) and the full set's variations;
# refused on a device without motors (the Eddy USB) and on an STM32.
expect_out 'step-output "precise-pio"' \
    "$KS_FW" plan --test-config fw/test-configs/skr-pico-precise-pio.kdl
bfw --board btt-skr-pico-v1.0 --config-node 'firmware { step-output "precise-pio"; }'
expect_out 'step-output "precise-pio"' \
    "$KS_FW" plan --config configs/sim/cartesian-skr-pico-precise-pio.kdl --device main
expect_out 'step-output "precise-pio"' \
    "$KS_FW" plan --test-config fw/test-configs/skr-pico-precise-pio-bench.kdl
bfw --board btt-skr-pico-v1.0 --set motors-only=1 --features bench-stream \
    --set steps-per-tick-limit=8 --config-node 'firmware { step-output "precise-pio"; }'
expect_out 'step-mirror "GPIO29,GPIO0/GPIO1"' \
    "$KS_FW" plan --test-config fw/test-configs/full/skr-pico-precise-pio-bench-mirror.kdl
expect_out 'step-mirror "GPIO29,GPIO0/GPIO1"' \
    "$KS_FW" plan --test-config fw/test-configs/full/skr-pico-precise-pio-mirror.kdl
expect_out 'log "off"' \
    "$KS_FW" plan --test-config fw/test-configs/full/skr-pico-precise-pio-log-off.kdl
expect_out 'hardware-pwm "off"' \
    "$KS_FW" plan --test-config fw/test-configs/full/skr-pico-precise-pio-software-pwm.kdl
expect_refusal 'drives no motor' \
    "$KS_FW" plan --board btt-eddy-usb --config-node 'firmware { step-output "precise-pio"; }'
expect_refusal 'built for the RP2040 only' \
    "$KS_FW" plan --board btt-skr-mini-e3-v3.0 --config-node 'firmware { step-output "precise-pio"; }'
bfw --board sovol-zero-main
bfw --board sovol-zero-toolhead
# The STM32F4 family (chip/f4.rs): the Octopus V1.1 F4 variants on USB, the
# GD32F425 on its build-check board, the SV06 ACE main board (GD32F425) with
# its UART link and its four drivers' single-wire lines (socket_bus_f4.rs),
# from the board and from its printer config.
bfw --board btt-octopus-v1.1-f446
bfw --board btt-octopus-v1.1-f407
bfw --board btt-octopus-v1.1-f429
# The same boards on their CAN port (bxCAN).
bfw --test-config fw/test-configs/octopus-f446-can.kdl
bfw --test-config fw/test-configs/full/octopus-f407-can.kdl
bfw --test-config fw/test-configs/gd32f425-usb.kdl
bfw --board sovol-sv06-ace-main
bfw --test-config fw/test-configs/sv06-ace-main.kdl
bfw --test-config fw/test-configs/full/gd32f425-uart-1m.kdl
# An Octopus F4 with TMC2209 modules: lines on an STM32F4 part.
bfw --test-config fw/test-configs/full/octopus-f446-lines.kdl
# The SV06 ACE toolhead (STM32F103CB) on USB, its extruder
# driver on the USART3 single wire, from the board and from its printer
# config. (The refusal of a UART driver bus elsewhere than a USART's own TX
# pin is tested in kiseki-fw-support, `tables::tests`.)
bfw --board sovol-sv06-ace-toolhead
bfw --test-config fw/test-configs/sv06-ace-toolhead.kdl
# Its bench image with the driver bus probe.
bfw --test-config fw/test-configs/full/sv06-ace-toolhead-driver-bus-probe.kdl
# The high-density STM32F103RE (no board uses it; a fixture).
bfw --test-config fw/test-configs/full/f1-xe-usb-katapult.kdl
# The STM32F103VE (LQFP-100; fixture board, the SV08 main board's chip):
# its own chip feature, a motor and outputs on ports D and E.
bfw --test-config fw/test-configs/f1-ve-usb-katapult.kdl
# The STM32H743VI (no board uses it; a fixture), the H750's die: a motor on
# a driver line and the CAN bridge.
bfw --test-config fw/test-configs/h743.kdl
# The SV08 toolhead (STM32F103CB) on USB, its extruder driver on the
# USART3 single wire. The SV08 main board (STM32F103VE, high density): six
# driver lines on TIM6/TIM7 and DMA2, its six motors' STEP pins on four
# ports (burst over several ports).
bfw --board sovol-sv08-toolhead
bfw --test-config fw/test-configs/sv08-toolhead.kdl
bfw --board sovol-sv08-main
bfw --test-config fw/test-configs/sv08-main.kdl
bfw --test-config fw/test-configs/full/sv08-main-port-d.kdl
# The Mellow Fly SHT36 V3 (RP2040): its extruder's TMC2209 on a PIO line,
# from the board and with the LED chain; precise-pio; the extruder unused.
# Its SPI devices are refused when a config names them; so is an analyser
# mirror (the RP2040's candidate pins are on no header here: chips on the
# board drive two of them).
bfw --board mellow-fly-sht36-v3
expect_out 'neopixel "board"' \
    "$KS_FW" plan --test-config fw/test-configs/sht36-v3.kdl
bfw --test-config fw/test-configs/full/sht36-v3-precise-pio.kdl
bfw --test-config fw/test-configs/full/sht36-v3-unused-e.kdl
# On its CAN link (the controller by PIO), which is not flashed over CAN.
expect_out 'no bootloader, CAN, board mellow-fly-sht36-v3' \
    "$KS_FW" plan --test-config fw/test-configs/sht36-v3-can.kdl
expect_out 'can-bitrate "500000"' \
    "$KS_FW" plan --test-config fw/test-configs/full/sht36-v3-can-burst.kdl
expect_refusal 'an RP2040 is not flashed over CAN' \
    "$KS_FW" flash --board mellow-fly-sht36-v3 --config-node 'link "can" interface="can0" id="sht36"' --dry-run
expect_refusal 'the RP2040 image has no SPI bus' \
    "$KS_FW" plan --board mellow-fly-sht36-v3 --config-node 'spi-bus "s" from="main:SPI0-BUS"'
expect_refusal 'GPIO29 cannot be a mirror pin' \
    "$KS_FW" plan --board mellow-fly-sht36-v3 --config-node 'stepper-mirror { motion-tick "main:@GPIO29"; }'
# Burst on an STM32G0 with STEP on three ports (a build check board):
# three motors plan; all eight driven is a limit of 0, refused by the plan
# as by the build.
bfw --test-config fw/test-configs/full/g0-burst-ports.kdl
expect_refusal 'burst step output: a motion tick with 8 motors on 3 STEP ports at one step per tick does not fit (G0_BURST_COST' \
    "$KS_FW" plan --board fw/test-configs/boards/stm32g0b1-burst-ports-check.board.kdl

# Every device of the representative printer configs.
bfw --config configs/printers/ender3-skr-mini-test-fixture.kdl --device main
bfw --config configs/printers/trident-manta-ebb36.kdl --device main
bfw --config configs/printers/ender3-skr-mini-eddy.kdl --device main
bfw --config configs/printers/ender3-skr-mini-eddy.kdl --device eddy
bfw --config configs/printers/trident-manta-ebb36.kdl --device tool
bfw --config configs/printers/sovol-zero.kdl --device main
bfw --config configs/printers/sovol-zero.kdl --device toolhead
bfw --config configs/printers/sovol-sv06-ace.kdl --device main
bfw --config configs/printers/sovol-sv06-ace.kdl --device toolhead
bfw --config configs/printers/trident-manta-ebb36-precise-ring.kdl --device main
# Without --device, plan covers every device of the config (K-761).
expect_out 'device tool (2 of 2): board btt-ebb36-v1.2' \
    "$KS_FW" plan --config configs/printers/trident-manta-ebb36.kdl

# The owner's machines (configs/machines/): they resolve, nothing more.
bfw --config configs/machines/deadender.kdl --device main
bfw --config configs/machines/deadender.kdl --device eddy
bfw --config configs/machines/bigfoot.kdl --device main
bfw --config configs/machines/bigfoot.kdl --device tool
bfw --config configs/machines/crankyfrank.kdl --device main
bfw --config configs/machines/crankyfrank.kdl --device toolhead
bfw --config configs/machines/clawcar.kdl --device main
bfw --config configs/machines/clawcar.kdl --device toolhead
bfw --config configs/machines/skr-pico-bench.kdl --device main

# scripts/deploy.sh reads the devices to build from this plan's lines; a
# process of the host (clawcar's `host`) is skipped.
step sh -c 'out=$(NO_COLOR=1 '"$KS_FW"' plan --config configs/machines/clawcar.kdl);
    [ "$(printf "%s\n" "$out" | sed -n "s/^device \(.*\) ([0-9]* of [0-9]*): board .*/\1/p" | xargs)" = "main toolhead" ] &&
    printf "%s\n" "$out" | grep -q "^device host (3 of 3): skipped: "'

# The SPI bus option: only from an `spi-bus` declaration (none in the repo's
# real configs).
expect_no_out 'spi-bus' "$KS_FW" plan --board btt-manta-m8p-v2.0
expect_out 'spi-bus "MOT-SPI-BUS"' "$KS_FW" plan --board btt-manta-m8p-v2.0 \
    --config-node 'spi-bus "drivers" from="main:MOT-SPI-BUS"'

# The driver table's socket modules: from the steppers, or board mode's
# firmware node.
expect_out 'socket-modules "M1=tmc2209,M2=tmc2209,M3=tmc2209,M4=tmc2209,M5=tmc2209"' \
    "$KS_FW" plan --config configs/printers/trident-manta-ebb36.kdl --device main
expect_out 'socket-modules "M2=tmc5160,M5=tmc2209@1"' \
    "$KS_FW" plan --board btt-manta-m8p-v2.0 --config-node 'spi-bus "d" from="main:MOT-SPI-BUS"' \
    --config-node 'firmware { socket-modules "M5=tmc2209@1" "M2=tmc5160"; }'

# The comm pins of sockets no module uses: board order, the default dropped
# (the unit tests pin that `pull-up` alone leaves no option).
expect_out 'comm-pin-idle "M2=high,M6=float"' \
    "$KS_FW" plan --board btt-manta-m8p-v2.0 \
    --config-node 'firmware { comm-pin-idle "M6=float" "M2=high" "M3=pull-up"; }'
# `low` on a socket whose SPI bus the image opens (by name and by pins), and
# on the Manta's 470 ohm pull-up.
expect_refusal 'chip select asserted' \
    "$KS_FW" plan --board btt-octopus-v1.1-h723 --config-node 'spi-bus "s" from="main:SPI1-BUS"' \
    --config-node 'firmware { comm-pin-idle "MOTOR3=low"; }'
expect_refusal 'chip select asserted' \
    "$KS_FW" plan --board btt-octopus-v1.1-h723 \
    --config-node 'spi-bus "s" sck="main:@PA5" miso="main:@PA6" mosi="main:@PA7"' \
    --config-node 'firmware { comm-pin-idle "MOTOR3=low"; }'
expect_refusal '470 ohm pull-up' \
    "$KS_FW" plan --board btt-manta-m8p-v2.0 --config-node 'firmware { comm-pin-idle "M3=low"; }'
bfw --test-config fw/test-configs/full/manta-comm-pin-idle.kdl

# The CAN bridge option (no repo config declares a bridge).
expect_out 'can-bridge "can"' \
    "$KS_FW" plan --board btt-manta-m8p-v2.0 --config-node 'bridge "can" interface="can0"'
expect_out 'can-bridge "can"' \
    "$KS_FW" plan --board sovol-zero-main --config-node 'bridge "can" interface="can0"'

# Analyser mirrors (K-631): `stepper-mirror` gives `step-mirror` in a normal
# image (no repo config has one); the Zero's STEP pins span three ports and
# its X STEP (PE1) has no free port-E header pin.
expect_out 'step-mirror "PC9,-/PD10,PD8/PD9,PA8/PA9"' \
    "$KS_FW" plan --test-config fw/test-configs/full/zero-main-mirror.kdl
expect_refusal 'is not on port E' \
    "$KS_FW" plan --board sovol-zero-main \
    --config-node 'stepper-mirror { stepper "X" step="main:EXP1.7"; }'
# A pin the board uses (here the X STEP port's board input TWINE_DET) is
# refused by the plan, as by the firmware build.
expect_refusal 'used on board sovol-zero-main by input `TWINE_DET`' \
    "$KS_FW" plan --board sovol-zero-main \
    --config-node 'stepper-mirror { stepper "X" step="main:TWINE_DET"; }'
expect_out 'step-mirror "PD6,PB8/PB9,PB5"' "$KS_FW" plan --test-config fw/test-configs/skr-mirror.kdl

# precise-dma (K-650): the STM32H7's precise step output (the Zero main
# board and the Octopus H723); refused on the G0 and the F1. The removed
# precise-interrupt is refused on every board, with a pointer to
# precise-ring.
expect_out 'step-output "precise-dma"' \
    "$KS_FW" plan --test-config fw/test-configs/zero-main-precise-dma.kdl
expect_out 'step-output "precise-dma"' \
    "$KS_FW" plan --test-config fw/test-configs/full/octopus-precise-dma.kdl
expect_out 'step-mirror "PC9,-/PD10,PD8/PD9,PA8/PA9"' \
    "$KS_FW" plan --test-config fw/test-configs/full/zero-main-precise-dma-mirror.kdl
# K-697: the bench-only steps-per-tick limit by hand on precise-dma (the
# overrun guard stays in force; build.rs refuses it without bench-stream).
expect_out 'steps-per-tick-limit' \
    "$KS_FW" plan --test-config fw/test-configs/full/zero-main-precise-dma-limit.kdl
expect_refusal 'built for the STM32H7 only' \
    "$KS_FW" plan --board configs/boards/btt-skr-mini-e3-v3.0.board.kdl \
    --config-node 'firmware { step-output "precise-dma"; }'
expect_refusal 'built for the STM32H7 only' \
    "$KS_FW" plan --board btt-ebb36-v1.2 --config-node 'firmware { step-output "precise-dma"; }'
expect_refusal 'step-output "precise-interrupt"` is removed' \
    "$KS_FW" plan --board sovol-zero-main \
    --config-node 'firmware { step-output "precise-interrupt"; }'
expect_refusal 'step-output "precise-interrupt"` is removed' \
    "$KS_FW" plan --board configs/boards/btt-skr-mini-e3-v3.0.board.kdl \
    --config-node 'firmware { step-output "precise-interrupt"; }'

# precise-ring (K-736, K-774, K-1235, K-1236): the ring step output on the
# STM32G0 (the SKR image in the normal set, the bench image, the EBB36 and
# a build check board with STEP on two ports in full/), the STM32H7 (the
# Zero main image in the normal set; its bench image with crankyfrank's
# mirrors and X STEP on PA10, another STEP port, its sweep image and the
# Octopus H723 in full/) and the STM32F4 family (the Octopus F446 in the
# normal set, the SV06 ACE's GD32F425 with its Z group in full/) and the
# STM32F103 (the SV08 main board with and without its Z group in the
# normal set, a CB build check board in full/; the Zero's toolhead plans
# it, and its link refuses it: scripts/check-fw.sh full). A STEP mirror
# on another STEP port only with it.
expect_out 'step-output "precise-ring"' \
    "$KS_FW" plan --test-config fw/test-configs/skr-precise-ring.kdl
expect_out 'step-mirror "PB5,PB8,PB9"' \
    "$KS_FW" plan --test-config fw/test-configs/full/skr-bench-precise-ring-mirror.kdl
expect_out 'step-output "precise-ring"' \
    "$KS_FW" plan --test-config fw/test-configs/full/ebb36-precise-ring.kdl
expect_out 'step-output "precise-ring"' \
    "$KS_FW" plan --test-config fw/test-configs/full/g0-precise-ring-ports.kdl
expect_out 'step-output "precise-ring"' \
    "$KS_FW" plan --test-config fw/test-configs/zero-main-precise-ring.kdl
expect_out 'step-mirror "PC9,PA10/PD10,PD8/PD9,PA8/PA9"' \
    "$KS_FW" plan --test-config fw/test-configs/full/zero-main-precise-ring-mirror.kdl
expect_out 'steps-per-tick-limit' \
    "$KS_FW" plan --test-config fw/test-configs/full/zero-main-precise-ring-limit.kdl
expect_out 'step-output "precise-ring"' \
    "$KS_FW" plan --test-config fw/test-configs/full/octopus-precise-ring.kdl
expect_out 'step-output "precise-ring"' \
    "$KS_FW" plan --board sovol-zero-main \
    --config-node 'firmware { step-output "precise-ring"; }'
expect_out 'step-output "precise-ring"' \
    "$KS_FW" plan --test-config fw/test-configs/octopus-f446-precise-ring.kdl
expect_out 'motor-groups "Z+Z1"' \
    "$KS_FW" plan --test-config fw/test-configs/full/gd32f425-precise-ring-groups.kdl
# Planned with the note that the link decides: this image's link refuses
# it (check-fw.sh full).
expect_out 'does not fit the RAM of this image; build it with burst' \
    "$KS_FW" plan --board sovol-zero-toolhead \
    --config-node 'firmware { step-output "precise-ring"; }'
expect_out 'step-output "precise-ring"' \
    "$KS_FW" plan --test-config fw/test-configs/sv08-main-precise-ring.kdl
expect_out 'motor-groups "Z1+Z2+Z3+Z4"' \
    "$KS_FW" plan --test-config fw/test-configs/sv08-main-precise-ring-groups.kdl
expect_out 'step-output "precise-ring"' \
    "$KS_FW" plan --test-config fw/test-configs/full/f1-precise-ring.kdl
expect_refusal 'or of another STEP port of the device (precise-ring)' \
    "$KS_FW" plan --board sovol-zero-main \
    --config-node 'firmware { step-output "precise-ring"; }' \
    --config-node 'stepper-mirror { stepper "X" step="main:EXP1.2"; }'

# Motor groups: `motor-groups` for a device with a group, on every step
# output: precise-ring, precise-dma, precise-pio and burst (the
# Trident's and bigfoot's Manta, the SV06 ACE's GD32F425 main board);
# precise-dma and the RP2040's burst and precise-pio; board mode's
# firmware node in board order, refused with an unused member.
expect_out 'motor-groups "M3+M4+M5"' \
    "$KS_FW" plan --config configs/printers/trident-manta-ebb36-precise-ring.kdl --device main
expect_out 'motor-groups "M3+M4+M5"' \
    "$KS_FW" plan --config configs/machines/bigfoot.kdl --device main
expect_out 'motor-groups "M3+M4+M5"' \
    "$KS_FW" plan --config configs/printers/trident-manta-ebb36.kdl --device main
expect_out 'motor-groups "Z1+Z2+Z3+Z4"' \
    "$KS_FW" plan --config configs/sim/sovol-sv08-burst-groups.kdl --device main
expect_no_out 'motor-groups' \
    "$KS_FW" plan --config configs/printers/sovol-zero.kdl --device main
expect_out 'motor-groups "M1+M2,M3+M4+M5"' \
    "$KS_FW" plan --board btt-manta-m8p-v2.0 \
    --config-node 'firmware { step-output "precise-ring"; motor-groups "M3+M4+M5" "M1+M2"; }'
expect_out 'motor-groups "M3+M4"' \
    "$KS_FW" plan --board btt-manta-m8p-v2.0 --config-node 'firmware { motor-groups "M3+M4"; }'
expect_out 'motor-groups "MOTOR3+MOTOR4"' \
    "$KS_FW" plan --board btt-octopus-v1.1-h723 \
    --config-node 'firmware { step-output "precise-dma"; motor-groups "MOTOR3+MOTOR4"; }'
expect_out 'motor-groups "X+Y"' \
    "$KS_FW" plan --board btt-skr-pico-v1.0 --config-node 'firmware { motor-groups "X+Y"; }'
expect_out 'motor-groups "Y+Z"' \
    "$KS_FW" plan --board btt-skr-pico-v1.0 \
    --config-node 'firmware { step-output "precise-pio"; motor-groups "Y+Z"; }'
# The group images of the test configs: the Manta with bigfoot's Z group,
# the SKR with a pair and the SV08 main board's Z group of four on burst
# (normal set), the Octopus with three groups (full/).
expect_out 'motor-groups "Z1+Z2+Z3+Z4"' \
    "$KS_FW" plan --test-config fw/test-configs/sv08-main-groups.kdl
expect_out 'motor-groups "M3+M4+M5"' \
    "$KS_FW" plan --test-config fw/test-configs/manta-precise-ring-groups.kdl
expect_out 'motor-groups "X+Y"' \
    "$KS_FW" plan --test-config fw/test-configs/skr-precise-ring-groups.kdl
expect_out 'motor-groups "MOTOR0+MOTOR1,MOTOR2+MOTOR3,MOTOR4+MOTOR5+MOTOR6+MOTOR7"' \
    "$KS_FW" plan --test-config fw/test-configs/full/octopus-precise-ring-groups.kdl
expect_out 'motor-groups "MOTOR0+MOTOR1,MOTOR2+MOTOR3,MOTOR4+MOTOR5+MOTOR6+MOTOR7"' \
    "$KS_FW" plan --test-config fw/test-configs/full/octopus-precise-dma-groups.kdl
expect_out 'motor-groups "Z+E"' \
    "$KS_FW" plan --test-config fw/test-configs/skr-pico-precise-pio-groups.kdl
expect_out 'motor-groups "Z+E"' \
    "$KS_FW" plan --test-config fw/test-configs/full/skr-pico-groups.kdl
expect_refusal 'motor `M4` is left unused' \
    "$KS_FW" plan --board btt-manta-m8p-v2.0 \
    --config-node 'firmware { step-output "precise-ring"; unused-motors "M4"; motor-groups "M3+M4"; }'
# A bench limit by hand in a group image: refused (its limit follows the
# grouping in force; build.rs refuses it too).
expect_refusal '`steps-per-tick-limit` with `motor-groups`' \
    "$KS_FW" plan --board btt-manta-m8p-v2.0 --features bench-stream --set steps-per-tick-limit=4 \
    --config-node 'firmware { step-output "precise-ring"; motor-groups "M3+M4+M5"; }'

# The accelerometer option: only with the node, not from its declared bus
# (no real config declares one yet).
expect_out 'accelerometer "ADXL345"' \
    "$KS_FW" plan --board btt-ebb36-v1.2 --config-node 'spi-bus "accel" from="main:SPI2-BUS"' \
    --config-node 'accelerometer "a" from="main:ADXL345" bus="accel"'
expect_no_out 'accelerometer "' \
    "$KS_FW" plan --board btt-ebb36-v1.2 --config-node 'spi-bus "accel" from="main:SPI2-BUS"'

# The load-cell option: from the printer config's `load-cell` node only,
# never from the board's resource alone.
expect_out 'load-cell "HX711"' \
    "$KS_FW" plan --config configs/printers/sovol-sv06-ace.kdl --device toolhead
expect_no_out 'load-cell "' \
    "$KS_FW" plan --board sovol-sv06-ace-toolhead

# The LIS2DW12 accelerometer (ksk-bthe; build-check fixture board, no real
# board): the chip from the board resource's kind.
expect_out 'accelerometer "LIS2DW"' \
    "$KS_FW" plan --board fw/test-configs/boards/stm32g0b1-lis2dw-check.board.kdl \
    --config-node 'spi-bus "accel" from="main:SPI2-BUS"' \
    --config-node 'accelerometer "a" from="main:LIS2DW" bus="accel"'

# The F1's hardware SPI bus (ksk-nadl): the toolhead's SPI2, opened when
# declared.
expect_out 'spi-bus "SPI2-BUS"' \
    "$KS_FW" plan --board sovol-zero-toolhead \
    --config-node 'spi-bus "accel" from="main:SPI2-BUS"'

# The toolhead's LIS2DW12 on that SPI2 (ksk-iwoq).
expect_out 'accelerometer "LIS2DW"' \
    "$KS_FW" plan --board sovol-zero-toolhead \
    --config-node 'spi-bus "accel" from="main:SPI2-BUS"' \
    --config-node 'accelerometer "a" from="main:LIS2DW" bus="accel"'

# The SV06 ACE toolhead's LIS2DW12 on its bit-banged bus (K-919): from the
# printer config, and from its nodes on the board alone.
expect_out 'accelerometer "LIS2DW"' \
    "$KS_FW" plan --config configs/printers/sovol-sv06-ace.kdl --device toolhead
expect_out 'spi-bus "ACCEL-SPI-BUS"' \
    "$KS_FW" plan --board sovol-sv06-ace-toolhead \
    --config-node 'spi-bus "accel" from="main:ACCEL-SPI-BUS"' \
    --config-node 'accelerometer "a" from="main:LIS2DW" bus="accel"'

# The toolhead's LDC1612 bus on I2C2 (K-553), alone and beside the
# LIS2DW12 (both: DMA1 channels 4 and 5 shared, one sensor at a time).
expect_out 'i2c-bus "I2C2-BUS"' \
    "$KS_FW" plan --board sovol-zero-toolhead \
    --config-node 'i2c-bus "probe" from="main:I2C2-BUS"'
expect_out 'i2c-bus "I2C2-BUS"' \
    "$KS_FW" plan --board sovol-zero-toolhead \
    --config-node 'i2c-bus "probe" from="main:I2C2-BUS"' \
    --config-node 'spi-bus "accel" from="main:SPI2-BUS"' \
    --config-node 'accelerometer "a" from="main:LIS2DW" bus="accel"'

# The F1 USB link (ksk-pirk; build-check fixture board, no real board):
# Katapult over USB, and USB with a CAN bridge refused (they share the
# F103's packet SRAM).
expect_out 'method        katapult (bootloader katapult, USB link)' \
    "$KS_FW" flash --board "$F1_USB" --config-node 'link "usb" id="f1"' \
    --config-node 'firmware { status-pin "PC13"; }' --dry-run
expect_refusal 'share one 512-byte packet SRAM' \
    "$KS_FW" plan --board "$F1_USB" --config-node 'link "usb"' \
    --config-node 'bridge "can" interface="can0"' --config-node 'firmware { status-pin "PC13"; }'

# The I2C bus: only from an `i2c-bus` declaration (board mode declares the
# board probe's).
expect_no_out 'i2c-bus' "$KS_FW" plan --board configs/boards/btt-skr-mini-e3-v3.0.board.kdl
expect_out 'i2c-bus "LDC-I2C-BUS"' "$KS_FW" plan --board btt-eddy-usb

# Test config mode (fw/test-configs/): the header's checks and the
# equivalent command; a test config refuses the flags it names itself.
expect_out 'test:     clippy tick-code' "$KS_FW" plan --test-config fw/test-configs/skr-precise-ring.kdl
expect_out "same as:  cargo fw build --board btt-ebb36-v1.2 --config-node 'i2c-bus" \
    "$KS_FW" plan --test-config fw/test-configs/ebb36-i2c-spi-adxl.kdl
expect_out 'same as:  cargo fw build --config fw/test-configs/../../configs/printers/trident-manta-ebb36.kdl --device tool' \
    "$KS_FW" plan --test-config fw/test-configs/trident-tool.kdl
expect_refusal 'is a test config' "$KS_FW" plan --test-config fw/test-configs/skr.kdl --set step-mirror=PB5
# The F103 image with logging on, whose boot stack fw/check-boot-stack.sh
# checks (K-615).
expect_out 'log "on"' "$KS_FW" plan --test-config fw/test-configs/zero-toolhead-eddy-lis2dw-log.kdl

# KISEKI_FW_* is the tool's own and refused; other KISEKI_* variables are not
# (K-775). The printer config comes from --config, $KISEKI_CONFIG, then the
# XDG file; a positional input is refused with the new spelling.
expect_refusal 'KISEKI_FW_BUILD_OPTIONS is set' \
    env KISEKI_FW_BUILD_OPTIONS=x "$KS_FW" plan --test-config fw/test-configs/skr.kdl
expect_out 'test:     tick-code' \
    env KISEKI_VCAN=x KISEKI_LINK=usb "$KS_FW" plan --test-config fw/test-configs/skr.kdl
expect_out 'board:    btt-skr-mini-e3-v3.0' \
    env KISEKI_CONFIG=configs/printers/ender3-skr-mini-eddy.kdl "$KS_FW" plan --device main
expect_refusal 'set $KISEKI_CONFIG' \
    env -u KISEKI_CONFIG XDG_CONFIG_HOME=/nonexistent "$KS_FW" plan --device main
expect_refusal 'no positional INPUT any more' "$KS_FW" plan fw/test-configs/skr.kdl

# The flash plan (dry run: touches no board, runs no probe-rs).
step "$KS_FW" flash --config configs/printers/ender3-skr-mini-eddy.kdl --device main --flash-method probe-rs --dry-run
expect_out 'method        katapult' \
    "$KS_FW" flash --config configs/printers/ender3-skr-mini-eddy.kdl --device main --dry-run
expect_out 'method        rp2040-rom' \
    "$KS_FW" flash --config configs/printers/ender3-skr-mini-eddy.kdl --device eddy --dry-run
expect_out 'method        rp2040-rom' \
    "$KS_FW" flash --board btt-eddy-usb --config-node 'link "usb" id="eddy"' --dry-run
expect_out 'method        rp2040-rom' \
    "$KS_FW" flash --board btt-skr-pico-v1.0 --config-node 'link "usb" id="pico"' --dry-run
expect_out 'method        katapult' \
    "$KS_FW" flash --config configs/printers/trident-manta-ebb36.kdl --device main --dry-run
expect_out 'method        katapult over CAN' \
    "$KS_FW" flash --config configs/printers/trident-manta-ebb36.kdl --device tool --dry-run
expect_out 'method        katapult (bootloader katapult, USB link)' \
    "$KS_FW" flash --config configs/printers/sovol-zero.kdl --device main --dry-run
expect_out 'method        katapult over CAN' \
    "$KS_FW" flash --config configs/printers/sovol-zero.kdl --device toolhead --dry-run
# Katapult over the SV06 ACE main board's UART (K-992): the config's port at
# the link's rate; a board-mode image at another rate, named by --port.
expect_out 'method        katapult over UART (bootloader katapult, UART link)' \
    "$KS_FW" flash --config configs/printers/sovol-sv06-ace.kdl --device main --dry-run
expect_out 'port          /dev/ttyAMA0 at 1000000 baud' \
    "$KS_FW" flash --board sovol-sv06-ace-main --config-node 'link "uart" path="/dev/ttyAMA0" baud=1000000 id="sv06-main"' \
    --port /dev/ttyAMA0 --dry-run
# The GD32F425 is named to probe-rs as the STM32F407VE; behind Katapult the
# run does not catch the reset (K-1080); a probe flash over UART is refused.
expect_out '--chip STM32F407VE --probe 1366:0101:12 --non-interactive --no-catch-reset' \
    "$KS_FW" debug-run --config configs/printers/sovol-sv06-ace.kdl --device main --dead-board \
    --probe 1366:0101:12 --dry-run
expect_refusal 'debug-run --dead-board' \
    "$KS_FW" flash --config configs/printers/sovol-sv06-ace.kdl --device main --flash-method probe-rs --dry-run
# The H750's image lies past the flash probe-rs knows for the part (K-646).
expect_refusal 'outside the flash map probe-rs has' \
    "$KS_FW" flash --config configs/printers/sovol-zero.kdl --device main --flash-method probe-rs --dry-run
# Without --device, flash covers every device, CAN first (K-735); --out is
# needed in a checkout and is not created by a dry run.
expect_out 'flash order: main, eddy' \
    "$KS_FW" flash --config configs/printers/ender3-skr-mini-eddy.kdl --out target/k735-dry-run --dry-run
expect_out 'flash order: tool, main (CAN devices first, the board providing their CAN interface last)' \
    "$KS_FW" flash --config configs/printers/trident-manta-ebb36.kdl --out target/k735-dry-run --dry-run
expect_out 'flash order: toolhead, main (CAN devices first, the board providing their CAN interface last)' \
    "$KS_FW" flash --config configs/printers/sovol-zero.kdl --out target/k735-dry-run --dry-run
expect_refusal 'give --out DIR' \
    "$KS_FW" flash --config configs/printers/trident-manta-ebb36.kdl --dry-run

# The build request of every representative config (K-786): plans only, no
# cargo; the zip goes under target/.
mkdir -p target/k786-requests
for c in ender3-skr-mini-test-fixture ender3-skr-mini-eddy trident-manta-ebb36 sovol-zero; do
    expect_out 'wrote ' \
        "$KS_FW" build-request --config "configs/printers/$c.kdl" --out "target/k786-requests/$c.zip"
done

finish
