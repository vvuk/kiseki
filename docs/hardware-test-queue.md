# Hardware test queue

Every hardware test is a Lific issue, one per test, titled `hwtest NNN:
<what it checks>`. This file keeps the rules, the board notes and the
common setup every test assumes; nothing per test.

## How hwtest issues work

- **Title:** `hwtest NNN: ...`, the number zero-padded. A reference such
  as "test 45", "#73" or "hardware test 227" means the issue `hwtest 045`,
  `hwtest 073`, `hwtest 227`. A new test takes the next free number
  (after the highest existing `hwtest` title).
- **Body:** Closes / Equipment / Setup / Do / Expected, then the recorded
  results with the observed numbers, and a line `Implementation: <issue id>`
  naming the issue whose hardware claim it checks (an older test may name
  a bean id: the Lific page "Bean to Lific mapping" maps it). The
  implementation issue names the hwtest issues in turn.
- **Label, module, plans:** label `hwtest`, module `hardware-test`.
  The tests are grouped in one Lific plan per printer or board
  ("Hardware tests: Ender 3 ...", "... Voron Trident ...", "... Octopus
  H723 ...", "... Sovol Zero ..."), and inside each plan by area
  (board bring-up and link, bootloader and flashing, motion, drivers,
  heaters and fans, probes and levelling, daemon and host, CAN, ...).
  A new test is a step of its printer's plan, under its area.
- **Order:** a test that needs an earlier one is blocked by it.
  The Lific MCP tool `list_issues(project='K', label='hwtest')` lists
  them; with `workable=true` it lists the ones whose prerequisites have
  passed. Within an area, work in number order.
- **Status:** `todo` until run. When a test passes, add the observed
  numbers as a comment and set it `done`; a partial run stays `todo`
  with the result recorded. When it fails, open a bug issue, link it
  and leave the test `todo`. A superseded test is `cancelled` with the
  reason.
- Nothing has run on hardware unless its hwtest issue says so.

## Board notes

**Every board file assumes Katapult**: the default image is a `katapult`
build with the IWDG on (`firmware { watchdog #false }` opts out for bench
work; such an image does not heat). A test written for the stock SD-card
bootloader needs `--config-node 'bootloader "sd-card" offset=0x2000'` on
the build.

**Ender 3**: BTT SKR Mini E3 V3.0 (STM32G0B1), firmware
`fw/kiseki-fw-stm32` (`fw/README.md`).

**Sovol Zero toolhead (STM32F103, CAN)**: the board file
`configs/boards/sovol-zero-toolhead.board.kdl` has the stock setup's pins
but no status LED. The part reads as an STM32F103xB (128 KiB flash, 20 KiB
RAM; hwtest 333) and the images are built as the STM32F103CB; the package
marking and DEV_ID are not read (they need SWD). The image drives the
extruder, its TMC2209 on the PA12 line. Debug image: add `log #true` to
the `firmware` node; with both sensors and logging on, add
`unused-motors "E"` too (no room for the extruder).

**Sovol SV08 and Mellow Fly SHT36 V3**: board files
`configs/boards/sovol-sv08-main.board.kdl` (STM32F103VE),
`sovol-sv08-toolhead.board.kdl` (STM32F103CB) and
`mellow-fly-sht36-v3.board.kdl` (RP2040), no printer config. The toolhead's
image builds (`cargo fw build --board sovol-sv08-toolhead`). The main
board's image builds with all six motors on their four STEP ports
(`fw/test-configs/sv08-main.kdl`: six driver lines); the tests of K-1225
flash it, and the inspection test (K-1218) stays on the
stock firmware or Katapult in place. The SHT36's image builds for USB
(`cargo fw build --board mellow-fly-sht36-v3`) and for CAN (with
`--config-node 'link "can"'`; `docs/rp2040.md` "What the
image drives") and goes on through the ROM bootloader (hold BOOT), which
replaces Mellow's Katapult. Its inspection test is done before the first
flash. The facts to read are the ones the board files mark
UNVERIFIED.

**SKR Pico V1.0 bench (RP2040, USB)**: the owner's bare board on the
machine `garage` by USB, no printer; nothing on the motor, heater or fan
outputs unless a test says so. Config `configs/machines/skr-pico-bench.kdl`
(it includes the simulator printer `configs/sim/cartesian-skr-pico.kdl`),
image `cargo fw build --config configs/machines/skr-pico-bench.kdl
--device main`, flashed through the ROM bootloader (`ks-fw flash`, or the
jumper JP1 fitted at reset for BOOTSEL). The RP2040 runs from USB power
only with the jumper JP3 fitted; the TMC2209s answer only with the motor
supply on VIN. TH0 and THB need a thermistor or a 100 kOhm resistor each
before a daemon bring-up (an open input faults it with `SensorRange`).
The bench measurement image (the motion tick's statistics for `ks-device
tick-bench`; driver enables held inactive, nothing sent to the drivers,
so USB alone is enough): `cargo fw build --config
configs/machines/skr-pico-bench.kdl --device main --set motors-only=1
--features bench-stream`, with `--set steps-per-tick-limit=N` for a
sweep at another limit (`docs/rp2040.md`, "Tick statistics and the
bench image").

## Common setup

From the repository root unless noted. Firmware images are built with
`cargo fw` (`docs/user/04-building-firmware.md`): `--board <board-id>`
plus `--config-node` for options, `--set key=value` for bench options,
`--features` for cargo features; `cargo fw debug-run` under the debug
probe. An older issue that spells a `KISEKI_X=v` variable means the config
node or `--set` of the same option (`KISEKI_WATCHDOG=on` is
`--config-node 'firmware { watchdog #true }'`,
`KISEKI_STEPS_PER_TICK_LIMIT=25` is `--set steps-per-tick-limit=25`); the
variables themselves are no longer read. `steps-per-tick-limit` is
refused on an image with motor groups, which a printer config derives
for burst on an STM32 when a kinematics role or an extruder has two or
more steppers on one device (bigfoot's main board, the SV06 ACE's): build
such a bench image in board mode, or with `group=#false` on the role, or
sweep at the image's own limit.

**Trident** (main board: a BTT Manta M8P V2.0 (STM32H723) with the host, a
Raspberry Pi CM5, on it, ssh host `bigfoot`; toolhead: an EBB36 V1.2 on CAN
through a USB-CAN adapter on the CM5; two toolheads, only one is in the
config, at present toolhead 1, `trident-ebb36-7572`; nothing is built on
the CM5): hwtest 270 (board facts) comes before its first Kiseki
power-up. The Octopus H723 tests (74, 106 to 131) are for an Octopus,
which the Trident does not have. Deploy the tree from this machine with `scripts/deploy.sh bigfoot
configs/machines/bigfoot.kdl` (host programs, the `main` and
`tool` images under `fw/`, configs, web app into `~/kiseki-dev/<id>/`,
`~/kiseki-dev/current` pointing at it), then run the commands of a test there
from the deployed directory: `ssh -t bigfoot 'cd ~/kiseki-dev/current &&
./bin/ks-device ...'`. Where a test below says `ks-device` or
`ks-printer`, it is `./bin/<name>` in `~/kiseki-dev/current`; `cargo
fw` stays on this machine. `docs/development.md` "Developing for a
printer host that cannot build".

**Old program names.** Hardware-test issues written before the rename
(K-714) name the programs by their old names and are not edited. Read
them with this table; the deployed tree has only the new names:

| in older issues | now |
|---|---|
| `kiseki-printer` (before that `kiseki-daemon`) | `ks-printer` |
| `kiseki-cli` | `ks` |
| `kiseki-device` | `ks-device` |
| `kiseki-fwbuild`, `cargo fw` | `ks-fw`, `cargo fw` unchanged |
| `kiseki-uf2` | `ks-uf2` |
| `kiseki-sim` | `ks-sim` |
| `kiseki-schema-dump` | `ks-schema-dump` |
| `kiseki-printer.service` | `kiseki.service` |
| `kiseki-device bench stream ...` (`ks-device bench stream`) | `ks-device tick-bench ...` (same options) |
| `kiseki-device stream` | removed: use `ks-device move`, or `tick-bench` for load |
| `kiseki-device bench stream` without `--config`/`--gcode` (used built-in defaults) | `ks-device tick-bench` needs both for profiles b, d, all |
| `kiseki-device --sim-bench ...` | `ks-device --sim tick-bench ...` |

**A test that runs `ks-printer serve --config configs/printers/<x>.kdl ...` (bring-up
from a config) needs an image built for that config**: `cargo fw build
--config configs/printers/<x>.kdl --device <name> --out DIR`. The build hash an image reports folds
in the firmware options, so a
generic-board image (`<board> --board ...`, the default image) is refused by the
config's bring-up with `ERROR: device ... runs firmware that was not built for
this config ...` (hwtest 223). Tests that talk to the board without a
config (`--serial`, `--can`, `devices`) take any image. Where a test says
"the default image" and then runs a config, build the config's image
instead.

**Run hardware tests with the owner's machine configs**:
`configs/machines/bigfoot.kdl` (the Trident),
`configs/machines/deadender.kdl` (the Ender 3) and
`configs/machines/crankyfrank.kdl` (the Sovol Zero). Each includes the tested,
representative config in `configs/printers/` and replaces the nodes that
belong to that one machine; a test that names
`configs/printers/trident-manta-ebb36.kdl`, `ender3-skr-mini-eddy.kdl` or
`sovol-zero.kdl` runs with the machine config instead (same images: the overrides change no
firmware option). A config change a hardware test leads to goes:

* into the machine config when it is specific to that instance of the
  printer: a calibration or tuning result (probe Z offset, homing
  `position`, eddy drive current, StallGuard threshold, rotation distance
  measured with a ruler, PID or model values, input-shaper frequencies),
  device ids, positions measured on that frame. Write only the values
  that change: a node there merges into the included one (`docs/config.md`
  "Includes");
* into the representative config only when it holds for every printer of
  that configuration: a wrong pin or board fact, a direction fixed by the
  build, a missing node a new feature needs, a limit that is wrong for the
  design. Such a change can break tests; it goes through the normal
  branch, review and checks.

When in doubt, the machine config, and say so in the report.

The image of a config is the image of its options, not of the printer: the two
Ender 3 configs derive different options (`ender3-skr-mini-test-fixture.kdl`, the
simulator fixture: eddy probe on EXP1.4/EXP1.5 and the LED driver;
`ender3-skr-mini-eddy.kdl`, the real printer: no eddy probe on `main` (the Eddy USB
is its own device) and no LED driver), and a Trident
has one image per device. **Switching between configs on the same board needs a
reflash** with the other config's image. Cargo features
(`bench-stream`, `tick-profile`, `panic-test`, `watchdog-test`, ...) are part of
the hash too, and so are the bench options that change the image
(`test-pwm-outputs`, `test-neopixel`, `steps-per-tick-limit`, `step-mirror`,
`boot-marker`, `motors-only`), so a config always refuses a test or bench image. (A config's own `stepper-mirror` derives `step-mirror`: the host
then expects that term, and refuses the image without it.)

**Escape hatch for tests that deliberately run a config against another image**
(a test or bench image, or an image built for other options, as test 91 does to
reach the device-side `Bus` refusal): `ks-printer ... --allow-firmware-mismatch
...` (a command-line option of the daemon and its one-shots; not the API,
not the config). A hash mismatch is
then a `WARNING: device ... runs firmware that was NOT built for this config`
line naming both hashes and bring-up goes on; every other check (schema, id,
previous-id, link kind, the device's own refusals) stays. The entries below say
where it is used. Without it a mismatch is the refusal of hwtest 223.

```sh
# Firmware (default board file). Add --config-node 'firmware { spare-pins "IO.1" }' for tests 11
# and 12 (exposes header I/O pin 1 = PD5 as pin 0; the default image has no
# host pins: the status LED belongs to the firmware).
cargo fw build --board btt-skr-mini-e3-v3.0
# Host tools (`$DEVICE`) and the schema file `call` needs:
cargo build -p kiseki-device -p kiseki-cli
cargo run -p kiseki-proto --features std --bin ks-schema-dump   # writes schema-out/
DEVICE=target/debug/ks-device   # device-level commands (ks: the printer client)
CLI=target/debug/ks
DEV=$(ls /dev/serial/by-id/usb-Kiseki_Kiseki_device_*-if0[01])   # -if01: an image with a CAN bridge
```

Equipment: debug probe (SWD), logic analyser (>= 24 MS/s, 3.3 V logic),
micro-USB data cable. A scope is optional. A motor and 12/24 V supply only for
tests 15 and 27-31 (motor supply only, no motor, for 27, 29, 30).

The defmt log (`cargo fw debug-run --config <input>`, with `--port <tty>` or
`--dead-board` for a board-mode image; or `probe-rs attach ...`) is
needed for tests 1, 9 and 13. Without a probe, skip the log checks.

**Configuration before use.** The firmware refuses to enable
or stream a motor until its TMC2209 is configured: every test that enables
or streams a motor first runs, once per firmware boot and motor,

```sh
$DEVICE --serial $DEV driver setup <motor> --current 0.6
```

which needs the **12/24 V motor supply on** (the drivers' logic runs from
it; no motor needs to be connected). On USB power alone `driver setup`
fails with `NoReply` and enable/stream fail with "driver not configured"
(test 28). So tests 13, 14, 22, 23-24 and every `move` needs VM.

> **HAZARD: motors stay energised for 5 s after the host goes quiet.**
> The device releases every driver once it has heard nothing from a host
> for its host-loss timeout (default 5 s at every boot): after `ks-device` exits, an enabled motor is released about 5 s
> later, and a USB unplug or port close stops motion at once and releases
> 5 s later (tests 40-42 check this). Between two `ks-device` invocations
> a motor therefore holds only if the next one starts within 5 s. A test
> that needs it to hold longer runs `$DEVICE --serial $DEV host-timeout off`
> first (RAM only; a reset restores 5 s); the motor then stays energised until `motor disable`, a reset or a `Shutdown`
> fault. End every test that enables a motor with
> `$DEVICE --serial $DEV motor disable <motor>`, and keep a hand near the
> power switch.
