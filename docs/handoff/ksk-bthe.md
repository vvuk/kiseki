# Handoff: ksk-bthe, LIS2DW12 accelerometer driver

Branch `lis2dw` (workspace `../kiseki-ws-lis2dw`), on `main` (`bfb33a09`)
plus the bean commit. Never run on hardware.

## What is built

An ST LIS2DW12 driver beside the ADXL345, end to end, from the datasheet
DS11811 Rev 9 alone (`~/proj/kiseki-docs/lis2dw12_datasheet_rev9.pdf`, not
committed). Design and datasheet table: `docs/resonance-measurement-proposal.md`
section 17.

* **fw-support** — the slice 5 task was made chip-independent:
  * `accel_chip.rs` (pure): the `AccelChip` trait (SPI frames, id register,
    configuration and start write lists, read-backs, stall check, FIFO
    count decoding, pop gap, start discard), `Regs`, `check_id`,
    `poll_us`/`POLL_SAMPLES` (moved from `adxl345.rs`, re-exported there).
  * `accel_task.rs`: the old `adxl345_task.rs` body, generic over
    `C: AccelChip`. New for both chips: a job of another kind is refused
    `WrongChip(<id read>)`, a rate the chip lacks `NoSuchAccel`, both after
    the id read and before any write; the first `START_DISCARD` entries of a
    stream are read and not pushed.
  * `adxl345.rs`: `Adxl345` implements `AccelChip` from its existing
    functions (values unchanged). `adxl345_task.rs` is now
    `run = accel_task::run::<Adxl345, ..>` plus re-exports; its 18 tests
    are unchanged and pass.
  * `lis2dw12.rs` (pure): registers, values, `Lis2dw12`; unit tests.
  * `lis2dw12_task_tests.rs`: 10 tests of the shared task against a
    register-level LIS2DW12 model (reset values, CTRL1 power/rate, FIFO
    bypass/continuous with Diff and FIFO_OVR, address auto-increment with
    roll-back, unsettled first samples).
  * `tables.rs`: `AccelBus::kind`; `accelerometer()` accepts
    `kind="lis2dw12"`; `accelerometer_render` writes
    `pub type AccelChip = kiseki_fw_support::<chip>;` into `board.rs`.
  * Feature `adxl345-task` renamed `accel-task` (nobody enabled it; the
    firmware gets the task through `ldc1612-task` as before).
* **fw-stm32** — `src/adxl345.rs` renamed `src/accel.rs`, runs
  `accel_task::run::<board::AccelChip, ..>`; `spi_bus.rs` takes the chip's
  `SPI_HZ`/mode and asserts the clock under the chip's maximum at compile
  time. G0 only, as before.
* **Fixture board** `fw/check-boards/stm32g0b1-lis2dw-check.board.kdl`:
  the EBB36 file with its ADXL345 replaced by a LIS2DW12 (`LIS2DW`, same
  SPI2/PB12). Not a board; never flash.
* **proto** — `AccelKind::Lis2dw12` (SCHEMA_HASH changes; no other wire
  change), `kiseki_proto::lis2dw12` facts, `AccelKind::{ALL, board_kind,
  from_board_kind, chip_id, name, has_rate, fifo_depth, g_per_lsb}`,
  `AccelRange::index`; doc updates on `NoSuchAccel`, `WrongChip`,
  `AccelChipId`, `AccelRange`, `ACCEL_MAX_LEFT`.
* **config** — `AccelerometerConfig::kind` from the board's `kind=`;
  `lis2dw12` accepted; `resonance-test sample-rate 3200` refused when a
  LIS2DW12 is declared.
* **host** — `raw_to_g(kind, range, raw)`; `accel_error_text(WrongChip)`
  lists both chips' ids.
* **machine** — the measurement configures the config's kind and scales by
  it (`RANGE` = ±16 g as before); the simulated printer gives the simulated
  chip the board's kind.
* **sim** — `SimAccelSpec::chip`: id, rates, kind check, quantisation
  (14 bits left justified at the range's sensitivity), 3 dropped start
  samples (`LIS2DW12_START_DISCARD`).
* **AGENTS.md** — the build-fw resolve line for the fixture, the fw build
  and clippy lines for the LIS2DW image, the repo map's fixture note.
* **Docs** — proposal section 17 (and pointers in 14.1), `fw/README.md`
  "Accelerometer" and the source map, `docs/config.md`,
  `docs/board-definition.md`, `docs/user/06-running-kiseki.md`,
  `docs/dev/02`, `10`, `11`, `12-status.md`.

## Deviations from the brief

* The LIS2DW image is built on a **fixture board**, not with
  `cargo build-fw btt-ebb36-v1.2 --board`: the EBB36's board file says
  `kind="adxl345"` and the kind comes from the board, so no config node
  can turn it into a LIS2DW12.
* **F1 not built**: the F1 accelerometer build is refused by build.rs
  ("STM32G0 firmware only so far") and the toolhead board has no
  accelerometer entry; that is ksk-iwoq's. No F1 check line added.
* The **simulator** models the LIS2DW12 at the FIFO/sample level (as it
  does the ADXL345); the register-level model is in the fw-support task
  tests, where the firmware's code runs.
* hwtest numbers 349 to 351 (renumbered at integration from 345 to 347,
  which main and the unlanded CAN-bridge branch use): free on main and on
  that branch (it uses up to 348).

## Choices for the user

1. **Board kind string** `kind="lis2dw12"` (the full part name; `lis2dw`
   is refused).
2. **Rate refused on the device** with the existing `AccelError::NoSuchAccel`
   (a LIS2DW12 asked for 3200 Hz), and a job of the wrong kind with
   `WrongChip(<id read>)`, instead of a new error variant (no wire change
   beyond the kind). The config refuses 3200 Hz first, so the host never
   asks.
3. **No axis mapping** in the `accelerometer` node: the measurement already
   fits the sensor's orientation; the Zero's x, z, y mounting is tested on
   the simulator.
4. **Setup**: high-performance 14-bit, low-noise on, bandwidth ODR/2
   (400 Hz at 1600 Hz; the ADXL345 has 800 Hz there), BDU on, I²C off,
   FIFO continuous, interrupts off, SPI 4 MHz (chip max 10 MHz), the
   measurement's ±16 g (1.952 mg/digit; the ADXL345's full resolution is
   3.9 mg).
5. **3 samples dropped** at every stream start (Table 13: 2 at 1600 Hz,
   plus the first FIFO sample; 2 ms).
6. **Overflow** reported on FIFO_OVR or a full FIFO (32), like the ADXL345.
7. **ADXL345 images +600 B** from the shared task (the EBB36 eddy +
   accelerometer image: 1 532 bytes left of its 95 % budget, was 2 156
   on this base); optimisation parked in ksk-7a90.
8. Feature renamed `adxl345-task` -> `accel-task`; file renamed
   `fw/kiseki-fw-stm32/src/adxl345.rs` -> `accel.rs`.

## Tests

* fw-support: `lis2dw12::tests` (3: frames, values, FIFO decoding),
  `lis2dw12_task_tests` (10: boot power-down and idle silence; both rates
  and every range configured, powered down; 3200 Hz and the ADXL345 kind
  refused without writes; wrong/missing/deaf chip; stream drained at 800
  and 1600 Hz without its first 3 samples, in order, `left` counting down;
  late poll flags the overflow and loses exactly the overwritten samples;
  a bus error at every start step and in a poll ends the stream and powers
  down; garbage MISO; a reset mid-stream found as `NotConfigured` within 8
  polls, stuck-low MISO as `Bus`; stop and restart), `tables::tests::
  a_lis2dw12_accelerometer_renders_its_chip`, the ADXL345 render
  assertion; the 18 ADXL345 task tests unchanged.
* proto: `accel_kinds_name_their_facts`.
* config: `a_lis2dw12_accelerometer_loads_and_its_rates_are_checked`.
* host: `raw_to_g` per chip and range.
* sim: `a_lis2dw12_reads_14_bits_left_justified_and_drops_its_first_samples`.
* machine (virtual time, simulator): `a_lis2dw12_measures_both_axes_with_the_zero_axis_mapping`
  (1600 Hz over 1 Mbit/s CAN through the firmware CAN model, X 47.96 Hz,
  Y 37.00 Hz, g1 0.999 / 0.998, nothing lost, alignment 1.47 / 1.44 ms),
  `a_lis2dw12_config_against_another_chip_is_refused`.

## Check results (2026-12-09)

* `cargo test-quick`: 2446 passed, 41 skipped.
* `cargo test --workspace --doc`: ok.
* `cargo clippy --workspace --all-targets`: clean. `cargo fmt --check`: ok.
* no_std cross-build line: ok.
* build-fw resolve block (AGENTS.md, 12 logical commands including the new
  line and the EBB36 tool image build): all exit 0.
* Slow tests of the area (`accel_share`, gate profile): 4 passed.
* Firmware: `cargo fmt --check` ok; `cargo test -p kiseki-fw-support
  --features build`: 376 passed; built: SKR default (+ tick-code check),
  SKR with both I2C buses, EBB36 CAN, USB, I2C, SPI1, I2C+SPI2+ADXL345,
  the LIS2DW fixture (+ tick-code check on the small build), Octopus H723,
  Manta, Manta CAN bridge, Sovol main (H750), toolhead F1 with and without
  SPI2 (+ tick-code check), RP2040; clippy: SKR timed and I2C, EBB36,
  EBB36 SPI2+ADXL345, LIS2DW fixture, Manta H7, toolhead F1 SPI2, RP2040
  with I2C: no warnings from our code. Not run: the remaining lines of
  the firmware block (H7 SPI variants, H750 SPI, F1 USB fixture lines,
  bench-stream, timed build, UF2, `clippy-rp` without I2C, the other
  clippy-h7/h750/f1 variants) — untouched by this change beyond the
  shared fw-support crate, which the lines run compiled.
* No Miri, no test-gate (not asked).

## Untested

Everything on hardware (hwtests 349 to 351, ksk-37vn, ksk-qizk, ksk-4a5a,
under the Zero toolhead epic ksk-klkn, blocked by ksk-iwoq). In particular
unverified: the BDU/FIFO interplay when one burst reads OUT_X_L..OUT_Z_H,
FIFO_OVR clearing, the ODR tolerance, the settling samples count, SPI at
4 MHz on the Zero's wiring.

## What remains

* ksk-iwoq: the Zero toolhead board file's `accelerometer "LIS2DW"
  kind="lis2dw12" spi-bus="SPI2" cs="PB12"`, the F1 accelerometer build
  (build.rs and `firmware_options` refuse non-G0 today; tables'
  `stm32g0_spi_fits` is G0-only), F1 DMA channels for SPI2.
* **ksk-fxtx (branch `zero-toolhead-pins`)** adds a refusal for a lis2dw
  accelerometer naming ksk-bthe/ksk-iwoq; when both land, revisit it: the
  driver exists now, the refusal should then only cover the F1 build
  until ksk-iwoq.
* ksk-7a90: size and bus-time optimisations.

## Commits

See the reply (bookmark `lis2dw`).
