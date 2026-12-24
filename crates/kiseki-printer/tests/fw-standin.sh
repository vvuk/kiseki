#!/bin/sh
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.
#
# A stand-in for `ks-fw flash`, given to `ks-printer serve --fw-tool` in
# tests (with `--sim --sim-flash`). It touches no board. Its dry run says
# so in a line of its own (the daemon runs nothing else under `--sim`).
# Each mode plays one outcome class of the real tool, with its exit status
# and its closing line (docs/user/14c-other-command-line-tools.md, "ks-fw"; the lines
# are kiseki-flash's, a test ties them), as `$KISEKI_DATA/fw-standin.mode`
# says (default `ok`):
#
#   ok            written, verified, back with the new build (exit 0)
#   refuse        refused before anything was sent (exit 2,
#                 "Nothing was touched.")
#   refuse-enter  refused after the board was asked to enter Katapult:
#                 its running image refused the request (exit 2,
#                 "Nothing was written."). A board that does not answer
#                 after its reboot is not this case: ks-fw exits 1 then
#   fail          failed after a complete write: the board did not come
#                 back (exit 1, no closing line; ks-fw's exit 1 is also a
#                 build error or a failure before the write)
#   midwrite      failed in the middle of the write: a partial image, the
#                 board waits in Katapult (exit 3, no closing line)
#   hang          never ends (exec sleep)
#   wait          waits until `$KISEKI_DATA/fw-standin.go` exists, then as ok
#   flood         prints 5000 lines, then as ok
#   dry-fail      the dry run fails (exit 2, "Nothing was touched.")
#   dry-probe     the dry run plans a debug probe (a method the daemon
#                 does not drive)
#
# The dry run plans the RP2040 ROM bootloader for a device named `eddy...`
# and Katapult over USB for any other (the methods the test configs'
# boards get).
#
# Every call appends its arguments, one per line after a `--` line, to
# `$KISEKI_DATA/fw-standin.args`; a flash copies the daemon's record
# (`flash/job.json`) to `fw-standin.record` as it starts. The dry run's plan includes the text of
# `$KISEKI_DATA/fw-standin.plan`, if any (to change the plan).
d="${KISEKI_DATA:-.}"
mode=ok
[ -f "$d/fw-standin.mode" ] && mode=$(cat "$d/fw-standin.mode")
{
    echo "--"
    for a in "$@"; do echo "$a"; done
} >>"$d/fw-standin.args"
if [ "$1" != flash ]; then
    echo "error: the stand-in plays \`ks-fw flash\` only, not \`$1\`" >&2
    echo "Nothing was touched." >&2
    exit 2
fi
device=main
dry=no
for a in "$@"; do
    case "$a" in
    --device=*) device="${a#--device=}" ;;
    --dry-run) dry=yes ;;
    esac
done
# What ks-fw prints before every flash or dry run.
echo "board:    btt-skr-mini-e3-v3.0 (stand-in), link usb"
echo "chip:     STM32G0B1RE -> crate kiseki-fw-stm32, target thumbv6m-none-eabi"
if [ "$dry" = yes ]; then
    echo "stand-in: this tool touches no board"
    if [ "$mode" = dry-fail ]; then
        echo "error: $device: the stand-in's dry run fails" >&2
        echo "Nothing was touched." >&2
        echo "" >&2
        echo "Failed." >&2
        exit 2
    fi
    echo "flash plan for $device:"
    if [ "$mode" = dry-probe ]; then
        echo "  method        probe-rs (a debug probe is named)"
    else
        case "$device" in
        eddy*) echo "  method        rp2040-rom (bootloader none, RP2040 on USB)" ;;
        *) echo "  method        katapult (bootloader katapult, USB link)" ;;
        esac
    fi
    echo "  find          Kiseki USB device \`stand-in\` in /dev/serial/by-id"
    [ -f "$d/fw-standin.plan" ] && cat "$d/fw-standin.plan"
    echo "  nothing is touched by --dry-run"
    exit 0
fi
# The daemon's record of this flash, as it stands when the tool starts.
[ -f "$d/flash/job.json" ] && cp "$d/flash/job.json" "$d/fw-standin.record"
echo "Building $device (stand-in: nothing is built)"
case "$mode" in
refuse)
    echo "error: $device is in use by another Kiseki process (pid 1, ks-printer)" >&2
    echo "Nothing was touched." >&2
    echo "" >&2
    echo "Failed." >&2
    exit 2
    ;;
refuse-enter)
    echo "error: $device refused to enter its bootloader (refused: busy)" >&2
    echo "Nothing was written." >&2
    echo "" >&2
    echo "Failed." >&2
    exit 2
    ;;
hang)
    echo "Entering Katapult"
    exec sleep 3600
    ;;
wait)
    echo "Entering Katapult (waiting for fw-standin.go)"
    while [ ! -e "$d/fw-standin.go" ]; do sleep 0.02; done
    ;;
flood)
    i=0
    while [ $i -lt 5000 ]; do
        echo "flood line $i"
        i=$((i + 1))
    done
    ;;
esac
echo "Entering Katapult"
echo "Katapult on /dev/serial/by-id/usb-katapult_stm32g0b1xx_standin-if00"
echo "writing 61440 bytes (549 blocks of 112) to 0x08002000:"
case "$mode" in
midwrite)
    echo "error: flash failed at block 213 of 549, address 0x08007d40 (no answer)" >&2
    echo "  $device holds a PARTIAL image and waits in Katapult; the bootloader itself is intact" >&2
    echo "  run again: ks-fw flash --config C --device $device --port /dev/serial/by-id/usb-katapult_stm32g0b1xx_standin-if00 --yes" >&2
    echo "" >&2
    echo "Failed." >&2
    exit 3
    ;;
fail)
    echo "Done: verified 549 blocks (0 resends, 0 NACKs)"
    echo "error: $device did not come back as \`stand-in\` within 10 s (devices seen: none)" >&2
    echo "  the image was written and read back through Katapult, then started; the board may wait in Katapult again" >&2
    echo "" >&2
    echo "Failed." >&2
    exit 1
    ;;
esac
echo "Done: verified 549 blocks (0 resends, 0 NACKs)"
echo "$device is back: build hash checked"
exit 0
