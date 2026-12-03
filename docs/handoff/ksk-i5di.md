# Handoff: ksk-i5di (run-time eddy probe bus mode, bus settings on the bus; closes ksk-ekpa)

Bookmark `i5di`, workspace `../kiseki-ws-i5di`, on main `83e72664`.

## What is built

1. **Run-time bus mode** (DECIDED by the user 2026-12-02).
   - `kiseki_proto::EddyProbeBusMode::from_code` decodes the wire byte. The wire is unchanged and the schema dump is identical to main.
   - `fw-support` `ldc1612_task`:
     - `BusPort::open(mode)` and `lines(internal_pull_ups)`.
     - A session ends with `End::Switch` when a job, or a configuration fw-core holds, asks for another mode. The task then reopens the bus at the new mode, with no retry pause and no failure count.
     - At start it uses the held configuration's mode, else 400 kHz with the pull-ups off.
   - `i2c::check_bus` checks the pins and decodes the mode. A byte with an undefined bit is refused with `Bus`.
   - STM32 `i2c_bus.rs` and RP2040 `ldc1612.rs` set the clock, the timeout and the pull-ups per open.
   - The build scripts and `tables.rs` no longer carry a mode.
   - `KISEKI_EDDY_PROBE_KHZ` and `_PULLUPS` are removed from `kiseki-board::build_options`, and a set value is refused with "was removed". They are also gone from `kiseki-config::firmware_options` and from the build hash.
2. **Bus settings live on the bus** (syntax PROPOSED).
   - Board `i2c-bus` takes `speed-khz` and `internal-pull-ups`. They are serde-skipped, so they are not in the board hash.
   - The printer config has a new `i2c-bus` node (`crates/kiseki-config/src/i2c_bus.rs`), in two forms:
     - on pins with `scl=`/`sda=`;
     - `from="<dev>:<board bus>"`, which overrides the board bus child by child. At most one printer bus may name a given board bus.
   - `eddy-probe` names its bus with `bus=`, or takes the board probe's bus through `from=` together with any printer override of that bus.
   - The old `sensor=`, `scl=`/`sda=`, `i2c-khz` and `i2c-internal-pull-ups` are refused with the new form; the board-file probe refuses the last two as well.
   - Board-mode `--config-node` accepts `i2c-bus`.
3. **Migration.**
   - `btt-eddy-usb.board.kdl`: the bus carries the settings. Its board hash changes, so the bench Eddy USB needs one reflash (new hash `0x84131b55db600387`, test 245).
   - Updated the printer configs, sim, tests and docs: config.md, eddy-probe.md, board-definition.md, rp2040.md, the firmware-build-proposal inventory, the board-mode proposal as-built note, the user guide pages 02 and 05, dev/11 and dev/12, fw/README.md, and the AGENTS.md text and check block.
   - Added decision rows. Added hardware test 246 and updated 91, 190, the intro at 90, 234 and 245.

## Deviations

- The RP2040 power-on default changed from 100 kHz with internal pull-ups to 400 kHz with external pull-ups, as the brief asked.
- Test 234 step 1 used `i2c-khz` to force a new hash; it now uses `firmware { watchdog #false; }`.
- `configs/printers/ender3-eddy-usb-hwtest.kdl` changes its effective bus mode from 100 kHz/internal pull-ups (`main`, through its build options) to 400 kHz/external (the board bus's settings); intended (ksk-ekpa), now also noted in hardware tests 245/246.
- I recorded `kiseki-daemon` test `reload_to_a_config_...` as an extra change: it now differs by bus pins instead of by `i2c_khz`.

## PROPOSED

- The node and child names (`i2c-bus`, `speed-khz`, `internal-pull-ups`, `bus=`).
- Removing the `sensor=`, `scl=`/`sda=` forms from `eddy-probe`.
- At most one printer bus per board bus.

## Sizes (text + data)

| image | size |
|---|---|
| SKR with the probe on EXP1.4/EXP1.5 | 160 444 B |
| RP2040 Eddy USB | 104 548 B |
| EBB36 with the probe on I2C.3/I2C.4 (`KISEKI_BOOTLOADER=none` to measure) | 122 940 B (main: 121 884) |

- The EBB36 probe image is 60 B over the 120 KiB Katapult region, so the fw-block line `KISEKI_BOARD=btt-ebb36-v1.2 KISEKI_EDDY_PROBE=I2C.3,I2C.4 cargo build-small` fails to link. The brief said to ignore the budget; tracked as bean ksk-k1u0.
- The EBB36 CAN and USB images without the probe link.

## Checks

| check | result |
|---|---|
| `cargo test-quick` | 1406 passed, 19 skipped |
| doc tests | ok |
| clippy (workspace, all targets) | clean |
| fmt (root and fw) | clean |
| thumbv6m core build | ok |
| build-fw `--print` block (boards, printers, flash plans) | ok |
| slow tests `package(kiseki-machine) & binary(eddy_probe)` | 27 passed |
| fw block | every line ok except the EBB36 probe link (above) |

The fw block covers the builds, `check-tick-code` (burst and timed), the clippy lines, `build-rp`, the UF2, `clippy-rp` and the fw-support tests (227 passed). A removed variable that is set fails the build with "was removed".

No `--flash` was run, nor Miri or `test-gate`.

## Not verified

- Nothing has run on hardware; tests 245 and 246 cover it.
- The real embassy reconfiguration at a different clock and pull-ups is exercised only through the mock bus and the simulator.

## Remaining

- ksk-k1u0: the EBB36 probe image budget.

## Fix round

Review: `ksk-i5di-review.md` (verdict land; no blocker, no major).

- 1: the `ldc1612_task.rs` comment and the test `a_held_configuration_at_another_mode_is_polled_at_its_own_mode` reworded: fw-core clears its held configuration on accepting a job and sets it only on success (`link.rs`), so the held-mode check serves a task restart (and a future fw-core); the test is marked defensive.
- 2: Deviations line added here; hardware test 246 prerequisites say the Eddy USB bench config now runs 400 kHz/external.
- 3: `i2c_bus::resolve` refuses a pin-form `i2c-bus` on the wires of another printer bus or of a board bus (named by a printer bus or not); an `i2c-bus` no probe uses is a warning (`eddy_probe::resolve`). Test `one_description_per_wire_pair_unused_bus_warns_summary_shows_mode` (`kiseki-config/tests/board_probe.rs`). Wires swapped (SCL/SDA exchanged) count as another bus. `docs/config.md` rules updated.
- 4: the `config` summary's eddy-probe line ends its bus part with `, <khz> kHz, internal pull-ups on|off` (same test).
- 5: documented in hardware test 246's expected results (one `SdaStuck`/`SclStuck` boot warning on a bus with no pull-ups); not suppressed (it would need a firmware change to the recovery reporting; it is a true observation of floating lines).
- 6: left: `EddyProbeBusMode::code` is a `const fn` in a no-panic device crate; every entry (`kiseki-board` `i2c_speed_khz`, config) validates 100|400 and the wire decode uses `from_code`.
- 7: process note only, nothing to do.
- Extra reviewer tests adopted in `ldc1612_task_tests.rs`: `a_mode_switch_during_a_stuck_bus_clear_still_answers_the_job`, `a_job_during_the_dead_bus_retry_loop_is_answered`, `a_restart_with_a_held_configuration_keeps_its_pull_ups_from_the_start`.

No new PROPOSED choices beyond the existing "one printer bus per board bus" (now extended to wire pairs and the unused-bus warning; same row). No `--flash` command run.
