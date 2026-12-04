---
# ksk-jnvq
title: "hwtest: probes, stops, homing, levelling"
status: todo
type: epic
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
---

Hardware tests of this area, one hwtest bean each (`beans list -S hwtest`). Common setup: `docs/hardware-test-queue.md`.

## From the queue section "Eddy-current Z probe: LDC1612 (90-105, 190-195)"

In bring-up order (fix round renumbering; formerly 90-99 and 90a-90f).

**The user's wiring and image** (user-stated 2026-12-01): BTT Eddy coil
board (0x2A, own 12 MHz oscillator and 3.3 V regulator, **no I2C
pull-ups**) on EXP1: SCL pin 8 (PA9), SDA pin 6 (PA10), 5 V pin 1, GND
pin 2; the bus at 100 kHz on the STM32's internal pull-ups. Image:
`cargo build-fw configs/printers/ender3-eddy-hwtest.kdl --device main` (the
bus pins come from the config's `i2c-bus`; its 100 kHz and pull-ups are set at run time, ksk-i5di; by hand
`<board> --board --config-node 'i2c-bus "b" scl="main:EXP1.8" sda="main:EXP1.6"' --config-node 'eddy-probe "p" bus="b" {}'` without the config's `link id=` builds a different image, which the config
refuses); config
`configs/printers/ender3-eddy-hwtest.kdl` (no PLACEHOLDER since 2026-12-02: Z
`invert-direction #false` measured, probe `offset x=-40 y=-10` user-stated). Where a test below names EXP1.4/
EXP1.5 or 400 kHz, the user's printer uses this instead.

**Z session rule (every test that energises Z on the Ender 3).** Z is
belted through a geared motor and **drops** when the drivers release:
on `disable`, `estop` and M84/M18, at the end of every `kiseki-printer`
run (the daemon's shutdown on Ctrl-C/SIGTERM, and every one-shot
`run`/`exec` when it exits), 5 s after the host program dies, at reset
and power-up, and on a device-side `Shutdown`-severity fault (host loss
and the firmware self-checks of `docs/protocol.md`, heater or not)
(`faulted-release-timeout` is "off" in the first-run config: a faulted
machine holds Z until the user acts). So: run every Z step of a test
against **one running daemon**, never as a series of one-shot `exec`
calls (each one releases at its end): terminal 1 `kiseki-printer
--config configs/printers/ender3-eddy-hwtest.kdl` (keep it running, on
the machine itself or inside `tmux`/`screen`, so a dropped SSH session
does not stop it), terminal 2 `kiseki-cli console` (one command per
line: `status`, `enable`, `home z`, `force-move z=-1`, `probe-at X Y`,
`eddy status`, G-code such as `G1 X100 F3000` and `M114`; or one
`kiseki-cli COMMAND` per step). Leaving the console (Ctrl-D, `quit`, a
closed terminal) changes nothing on the printer: the motors stay
enabled while the daemon runs. Ctrl-C in the console aborts the running
line (`machine.abort`), and an abort **faults the machine** with every
device halted: the drivers stay enabled only until the config's
`faulted-release-timeout` (default 600 s) and then release, so Z drops
then unless the config sets it "off" (both eddy first-run configs,
`ender3-eddy-hwtest.kdl` and `ender3-eddy-usb-hwtest.kdl`, do; any
other config used for a Z test must set it "off" too, or the carriage is
supported before that timeout runs out). Never rely on Ctrl-C to hold Z.
**Start:** carriage supported (resting on the bed or a block), bed
clear; lift the carriage by hand to **20 mm above the bed measured with
a ruler (never above 22 mm)** and hold it, `enable`. (Since ksk-nbu7,
2026-12-02, Z is lowered blind by `force-move z=...`, which has no budget
and no limit: every move goes exactly as far as typed.) **End:** Z
lowered to a few mm or a block under the carriage, hand under it,
`disable` (or stop the daemon with Ctrl-C in its terminal, which
releases the same way). Do not stop or kill the daemon with the carriage
over the bed and no hand under it (Ctrl-C releases at once, a kill 5 s
later).

**Order for the first run on the Ender 3** (added 2026-12-01, ksk-qp36,
fix round): **195** (I2C waveform with the internal pull-ups, drivers
off: FIRST, before the chip-ID test), 90, 91 (chip and bus, drivers
off), 191, 192 (Z axis facts, with `configs/printers/ender3-hwtest.kdl`; then
the Z direction is filled since 2026-12-02), 190 (first light with the eddy config, drivers
off), 93, 94, 193 (getting to the bed), 95, 96 (calibration), 194
(approach bounds), 98, 97, 99, 100, 101, 102, 103, 104. 92 is the
400 kHz / external pull-up version of 195 (other boards); 105 is not
this printer. Tests 190-195 are at the end of this section. **Needs the
user at the printer:** 191 to 194 and 94 to 104 (Z moves or the coil is
handled); 195, 90, 91, 93 and 190 need the wiring done but no motion
(the analyser for 195).

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.
