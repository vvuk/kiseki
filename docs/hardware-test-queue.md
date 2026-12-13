# Hardware test queue

Every hardware test is a Lific issue (user decision 2026-12-02, moved
from beans to Lific 2026-12-09): one issue per
test, titled `hwtest NNN: <what it checks>`. This file keeps only the
board notes and the common setup every test assumes; nothing per test.

## How hwtest issues work

- **Title:** `hwtest NNN: ...`, the number zero-padded. A reference such
  as "test 45", "#73" or "hardware test 227" means the issue `hwtest 045`,
  `hwtest 073`, `hwtest 227`. A new test takes the next free number
  (after the highest existing `hwtest` title).
- **Body:** Closes / Equipment / Setup / Do / Expected, then the recorded
  results with the observed numbers, and a line `Implementation: <issue id>`
  naming the issue whose hardware claim it checks (older tests name a
  bean id: see the Lific page "Bean to Lific mapping"). The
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

Board: BTT SKR Mini E3 V3.0 (STM32G0B1) in the Ender 3, firmware
`fw/kiseki-fw-stm32` (see `fw/README.md` for building and flashing).

**Since 2026-11-27 every board file assumes Katapult** (user decision):
the default image is a `katapult` build, with the IWDG on like every
image since 2026-12-03 (`firmware { watchdog #false }` opts out for
bench work; such an image does not heat). A test written for the stock SD-card bootloader (SD
card flashing, `NotSupported` in #46 (c)) needs `--config-node 'bootloader "sd-card" offset=0x2000'`
on the build.


**Sovol Zero toolhead (STM32F103, CAN)**, hwtest epic ksk-klkn (333 to
338, 343 to 345): the board file `configs/boards/sovol-zero-toolhead.board.kdl` has
the stock setup's pins (ksk-fxtx) but no status LED (the image has none). The part read as an
STM32F103xB (128 KiB flash, 20 KiB RAM; hwtest 333, K-549, through
Katapult over CAN) and the images are built as the STM32F103CB; the
package marking and DEV_ID are not read yet (they need SWD). The image
drives the extruder, its TMC2209 on the PA12 line (K-639).
Images: `cargo build-fw sovol-zero-toolhead --board` (opt-level s, logging off by default; add `log #true` to the
`firmware` node for a debug image; with both sensors and logging on, add
`unused-motors "E"` too: that image has no room for the extruder).

## Common setup

From the repository root unless noted. Firmware images are built with
`cargo build-fw` (`docs/user/04-building-firmware.md`): `<board> --board`
plus the option flags, `--set key=value` for bench options, `--features` for
cargo features, and `CARGO_TARGET_DIR=<dir>` in front for a separate
directory (relative to `fw/`, as before). It is the only way: the
`KISEKI_*` option variables are refused and a bare `cargo build` in `fw/`
fails (user decision 2026-12-08). An older issue or bean that spells a
`KISEKI_X=v` variable means the config node or `--set` that
`cargo build-fw` names when the variable is set (`KISEKI_WATCHDOG=on` is
`--config-node 'firmware { watchdog #true }'`, `KISEKI_STEPS_PER_TICK_LIMIT=25` is
`--set steps-per-tick-limit=25`). Under the debug probe: `--run`; a cargo profile
level: `--set opt-level=V`.

**Trident** (main board: a BTT Manta M8P V2.0 (STM32H723) with the host, a
Raspberry Pi CM5, on it, ssh host `bigfoot`; toolhead: an EBB36 V1.2 on CAN
through a USB-CAN adapter on the CM5; two toolheads, only one is in the
config, at present toolhead 1, `trident-ebb36-7572`; nothing is built on the CM5): its `main` image builds (H723
thermistors on ADC1, ksk-eipv; readings: hwtest 272), and hwtest 270 (board facts)
comes before its first Kiseki power-up. The Octopus H723 tests (74, 106 to
131) are for an Octopus, which the Trident does not have. Deploy the tree from this machine with `scripts/deploy.sh bigfoot
configs/machines/bigfoot.kdl` (host programs, the `main` and
`tool` images under `fw/`, configs, web app into `~/kiseki/<id>/`,
`~/kiseki/current` pointing at it), then run the commands of a test there
from the deployed directory: `ssh -t bigfoot 'cd ~/kiseki/current &&
./bin/ks-device ...'`. Where a test below says `ks-device` or
`ks-printer`, it is `./bin/<name>` in `~/kiseki/current`; `cargo
build-fw` stays on this machine. `docs/development.md` "Developing for a
printer host that cannot build".

**Old program names.** Hardware-test issues written before the rename
(K-714) name the programs by their old names and are not edited. Read
them with this table; the deployed tree has only the new names:

| in older issues | now |
|---|---|
| `kiseki-printer` (before that `kiseki-daemon`) | `ks-printer` |
| `kiseki-cli` | `ks` |
| `kiseki-device` | `ks-device` |
| `kiseki-fwbuild`, `cargo build-fw` | `ks-fw`, `cargo build-fw` unchanged |
| `kiseki-uf2` | `ks-uf2` |
| `kiseki-sim` | `ks-sim` |
| `kiseki-schema-dump` | `ks-schema-dump` |
| `kiseki-printer.service` | `kiseki.service` |
| `kiseki-device bench stream ...` (`ks-device bench stream`) | `ks-device tick-bench ...` (same options) |
| `kiseki-device stream` | removed: use `ks-device move`, or `tick-bench` for load |
| `kiseki-device bench stream` without `--config`/`--gcode` (used built-in defaults) | `ks-device tick-bench` needs both for profiles b, d, all |
| `kiseki-device --sim-bench ...` | `ks-device --sim tick-bench ...` |

**A test that runs `ks-printer --config configs/printers/<x>.kdl ...` (bring-up
from a config) needs an image built for that config**: `cargo build-fw
configs/printers/<x>.kdl --device <name>`. The build hash an image reports folds
in the firmware options (`docs/firmware-build-proposal.md` section 6), so a
generic-board image (`<board> --board ...`, the default image) is refused by the
config's bring-up with `ERROR: device ... runs firmware that was not built for
this config ...` (hardware test 223). Tests that talk to the board without a
config (`--serial`, `--can`, `devices`) take any image. Where an entry below
says "the default image" and then runs a config, build the config's image
instead (the hardware session of 2026-11-30 ran before this check existed).

**Run hardware tests with the owner's machine configs** (user decision
2026-12-08): `configs/machines/bigfoot.kdl` (the Trident) and
`configs/machines/deadender.kdl` (the Ender 3). Each includes the tested,
representative config in `configs/printers/` and replaces the nodes that
belong to that one machine; a test that names
`configs/printers/trident-manta-ebb36.kdl` or `ender3-skr-mini-eddy.kdl` runs
with the machine config instead (same images: the overrides change no
firmware option). A config change a hardware test leads to goes:

* into the machine config when it is specific to that instance of the
  printer: a calibration or tuning result (probe Z offset, homing
  `position`, eddy drive current, StallGuard threshold, rotation distance
  measured with a ruler, PID or model values, input-shaper frequencies),
  device ids, positions measured on that frame. Replace the whole node
  (copy it from the included config first);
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
reflash** with the other config's image. The image now on the bench board predates
the build-option check (it reports only the board and link): the first
`--config` bring-up with it is refused ("predates build-option checking"); build
and flash the config's image once with `cargo build-fw`. Cargo features
(`bench-stream`, `tick-profile`, `panic-test`, `watchdog-test`, ...) are part of
the hash too, and so are the bench options that change the image
(`test-pwm-outputs`, `test-neopixel`, `steps-per-tick-limit`, `step-mirror`,
`boot-marker`; since the review of ksk-uxyw), so a config always refuses a test
or bench image. (A config's own `stepper-mirror` derives `step-mirror`: the host
then expects that term, and refuses the image without it.)

**Escape hatch for tests that deliberately run a config against another image**
(a test or bench image, or an image built for other options, as test 91 does to
reach the device-side `Bus` refusal): `ks-printer --config ... --allow-firmware-mismatch
...` (a command-line option of the daemon and its one-shots; not the API,
not the config). A hash mismatch is
then a `WARNING: device ... runs firmware that was NOT built for this config`
line naming both hashes and bring-up goes on; every other check (schema, id,
previous-id, link kind, the device's own refusals) stays. The entries below say
where it is used. Without it a mismatch is the refusal of #223.

```sh
# Firmware (default board file). Add --config-node 'firmware { spare-pins "IO.1" }' for tests 11
# and 12 (exposes header I/O pin 1 = PD5 as pin 0; the default image has no
# host pins: the status LED belongs to the firmware).
cargo build-fw btt-skr-mini-e3-v3.0 --board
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

The defmt log (`cargo build-fw <input> --run`, with `--port <tty>` or
`--dead-board` for a board-mode image; or `probe-rs attach ...`) is
needed for tests 1, 9 and 13. Without a probe, skip the log checks.

**Configuration before use (protocol 8).** The firmware refuses to enable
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
> Since protocol 9 the device releases every driver once it has heard
> nothing from a host for its host-loss timeout (default 5 s at every
> boot): after `ks-device` exits, an enabled motor is released about 5 s
> later, and a USB unplug or port close stops motion at once and releases
> 5 s later (tests 40-42 check this). Between two `ks-device` invocations
> a motor therefore holds only if the next one starts within 5 s. A test
> that needs it to hold longer runs `$DEVICE --serial $DEV host-timeout off`
> first (RAM only; a reset restores 5 s), and then the old rule applies:
> the motor stays energised until `motor disable`, a reset or a `Shutdown`
> fault. End every test that enables a motor with
> `$DEVICE --serial $DEV motor disable <motor>`, and keep a hand near the
> power switch.
