# Handoff: resonance measurement slice 5 (ksk-wwyf, parent ksk-2xzs)

Status: **done**: built, host-tested, documented. Never run on hardware.
Branch `resonance-fw` in `../kiseki-ws-resonance-fw`, on `main` at
`9393620a` (not rebased; `main` has moved, firmware included).

## What is built and where

* `fw/kiseki-fw-support/src/adxl345.rs`: pure: SPI frames (read 0x80,
  multi-byte 0x40), register values, `config_writes`, `START_WRITES`,
  `STANDBY`, `check_devid`, `fifo_entries`, `poll_us`.
* `fw/kiseki-fw-support/src/adxl345_task.rs`: the sampling task, generic
  over `embedded_hal_async::spi::SpiDevice` (re-exported as
  `adxl345_task::spi`) and an `AccelLink` hand-off. Compiled with feature
  `adxl345-task` **or** `ldc1612-task` (see "Deviations").
* `fw/kiseki-fw-stm32/src/spi_bus.rs` (SPI master + CS guard),
  `src/adxl345.rs` (hand-off under the link lock, site `Other`), `hal.rs`
  (`Accelerometers for BoardLink` under `cfg(accelerometer)`; `AccelPort`
  in a `StaticCell`), `motion.rs` (flush in `link_work`; the tick's
  flush-slot wake-up now `cfg!(any(eddy_probe_bus, accelerometer))`),
  `main.rs` (task joined with the eddy probe task), `build.rs` (option).
* `fw/kiseki-fw-support/src/tables.rs`: `accelerometer()`,
  `accelerometer_render()`, `STM32G0B1_SPI`. `fw/kiseki-fw-rp/build.rs`
  refuses the option.
* `crates/kiseki-board`: `OptionKey::Accelerometer`
  (`KISEKI_ACCELEROMETER`, file name `accelerometer`).
* `crates/kiseki-config`: `FirmwareView::accelerometers`;
  `accelerometer::resolve_sensors` (split out of `resolve`); `parse.rs`
  firmware view reads `accelerometer`; `firmware_options::derive` sets the
  option for the carrying device only, refuses H723 and RP2040.
* `crates/kiseki-fwbuild`: printer-mode check through
  `tables::accelerometer`; board mode accepts `accelerometer` config nodes.

Docs: `docs/resonance-measurement-proposal.md` section 14 (and 3.1/3.3
VERIFY resolved, 9 updated), `fw/README.md` "Accelerometer", `docs/config.md`,
`docs/board-definition.md`, `docs/user/04-building-firmware.md`,
`docs/dev/12-status.md`, `AGENTS.md` (checks, index row).

## Pins, alternate functions, DMA

EBB36 `ADXL345` on `SPI2`: SCK PB10 AF5, MISO PB2 AF1, MOSI PB11 AF0
(DS13560 Rev 6, Table 15, p. 58), CS PB12 as a GPIO. INT pins unused.
DMA1 CH4 (TX) / CH5 (RX), vector `DMA1_CH4_7_DMA2_CH1_5_DMAMUX1_OVR`
(already in `irq_prio::G0B1_DRIVER_LINES`). In use elsewhere: CH1/CH2 eddy
I2C, CH3 the LED chain; DMA2 only on the H7 socket bus. Every combination
builds (eddy + accelerometer built and linked).

## Datasheet facts

All from ADXL345 **Rev. 0** only (the vendor site reset, then timed out,
one try each). Table with pages and the decisions resting on each: proposal
14.2. Rest on Rev. 0 alone: SPI mode 3 and 5 MHz max; R/W polarity (only
from the figures); multi-byte bit; 5 µs pop gap and CS-high above 1.6 MHz;
DEVID 0xE5; standby-then-measure; turn-on time; BW_RATE codes and
LOW_POWER; DATA_FORMAT bits (SPI bit 0 = 4-wire); FIFO_CTL modes and bypass
clearing; FIFO_STATUS bits (bit 6 = 0) and the 33-entry maximum; Overrun
in stream mode; INT_ENABLE. Unresolved (not in Rev. 0): rate tolerance,
noise above 100 Hz, output beyond full scale. Bean ksk-h544.

## Where the task runs, per-poll cost, jitter

Thread mode; poll every 8 nominal periods (10 / 5 / 2.5 ms). Per poll: a
2-byte status transfer + one 7-byte transfer per entry (≤ 33) at 4 MHz,
≥ 6 µs timer gap per entry: ~0.17 ms bus time for 8 entries, ~0.7 ms full
FIFO, plus embassy set-up (unmeasured). Lock per entry: one constant
`accel_push`. Motion tick: +2 instructions (`cmp`/`beq`) in `SysTick` of a
CAN image without the eddy probe (the eddy image already has them);
`run_chore` identical; eddy+accelerometer `SysTick` identical to the eddy
image's; `check-tick-code.sh` unchanged and passes (twice). Jitter: a
`left == 0` read's tick lags its sample by < 1 period + (n − 1) entry
reads (~0.15–0.3 ms for 8): inside the host's stated bound by estimate.

## Image sizes (text / data / bss; budget 116 736 B text + data)

| EBB36 image | base `9393620a` | this branch, no option | with `KISEKI_ACCELEROMETER=ADXL345` |
|---|---|---|---|
| CAN | 88 572 / 168 / 13 232 | identical (flash image `cmp`) | 99 188 / 168 / 14 120 (17 380 left) |
| USB | 85 652 / 80 / 12 128 | identical | 96 856 / 80 / 13 016 (19 800 left) |
| CAN + eddy probe I2C.3,I2C.4 | 103 968 / 168 / 14 072 | identical | 113 828 / 168 / 14 808 (**2 740 left**) |
| Trident `--device tool` (build-fw) | 88 908 / 168 / 13 232 | identical | (config has no accelerometer) |

Through `cargo build-fw` board mode: 99 180 / 168 / 14 120, and with the
eddy probe 113 848 / 168 / 14 808 (2 720 left). RP2040 image identical.
SKR default image: same size, code identical, **two bytes differ**: the
line numbers of two panic locations in `kiseki-fw-stm32/src/main.rs`
(406→410, 99→103), moved by the added `mod` lines.

## Build option and `--print`

`cargo build-fw btt-ebb36-v1.2 --board --config-node 'accelerometer
"toolhead" from="main:ADXL345"' --print` shows `accelerometer "ADXL345"` in
the options and `accelerometer <- from= of accelerometer "toolhead"
(--config-node #1:1)`. A device without one gets no option (hash
unchanged).

## Trident config and AGENTS.md

The Trident config does **not** declare the sensor (it would put the plant
into every Trident simulator test; bean ksk-vbyg). AGENTS.md lines added:
the `cargo build-fw` board-mode resolve line with `grep -q 'accelerometer
"ADXL345"'`; in the firmware block `KISEKI_EDDY_PROBE=I2C.3,I2C.4
KISEKI_ACCELEROMETER=ADXL345 cargo build-small` and
`KISEKI_ACCELEROMETER=ADXL345 cargo clippy-small` (EBB36). The "one real
image" comment is unchanged (its image is unchanged).

## Deviations from 3.1 / 3.3 and the brief

* Status read is one more 2-byte transfer per poll; INT_SOURCE not read
  (a full FIFO stands for Overrun, same condition).
* Added: read-back of BW_RATE/DATA_FORMAT, the stall check (4 empty polls),
  a boot standby write.
* Option value is the board resource only (no pin form).
* To keep images without the sensor byte-identical, `kiseki-fw-stm32`
  enables no new feature and adds no dependency: the task module also
  compiles under `ldc1612-task`, and the SPI trait is re-exported from
  fw-support. (A new feature changed the crates' symbol hashes and with
  them the function order of the USB and eddy images.)
* The task's lock site is `Other`, not a new site (same reason; ksk-thp5).
* No change to fw-core, kiseki-proto, wire, evaluator; `SCHEMA_HASH`,
  `PROTOCOL_VERSION` unchanged. No `unsafe`. No module for the Miri filter
  (the task has no `unsafe`).

## Choices for the user

* Option name `KISEKI_ACCELEROMETER` / `accelerometer "<board resource>"`,
  derived from the config's `accelerometer` node; no `off` value.
* An accelerometer on an H723 or RP2040 device: `cargo build-fw` and the
  host's image check refuse the config ("read by the STM32G0 firmware only
  so far").
* SPI 4 MHz, mode 3; poll every 8 sample periods; transfer timeout 1 ms;
  idle check every 1 ms; overflow reported when the FIFO reads ≥ 32;
  4 empty polls → stream ended (`Bus`, or `NotConfigured` if the chip
  reset); chip put into standby at boot and after every stream.
* Trident config left without the sensor (ksk-vbyg).

## Tests

fw-support (host): `adxl345::tests` (3: frames, values, decoding) and
`adxl345_task::tests` (14): boot standby and idle silence; every rate ×
range configured, chip in standby; wrong DEVID, MISO low/high, dead bus
(no writes after DEVID); read-back failure; bus error and hang at each
configuration step; stream drained at 800/1600/3200 Hz (order, no
duplicates, `left` per poll, poll count, pop gap, timestamps); late poll
→ full FIFO, `Overflow`, gap equal to the samples overwritten; bus error at
start/status/entry → `Bus`, one standby write, silence; hanging transfer
bounded; MISO 0xFF mid-stream → `Bus`; MISO low → `Bus` after the stall
check; chip reset → `NotConfigured`; stop/restart empties the FIFO; new
configuration after a stream; `next_poll`. Two mutations (no pop gap, wrong
`left`) fail the tests. `tables`: EBB36 resolution, refusals, SPI table.
kiseki-config: derivation per device and hash unchanged elsewhere, full
load and view agree; H723 and RP2040 refused. kiseki-fwbuild: printer and
board mode. kiseki-board: key count, rerun lines.

## Check results (2026-12-07, on this branch)

* Firmware block: fmt OK; every image built; `check-tick-code.sh` passes
  (burst and timed); clippy G0 (burst, timed), EBB36 small (plain and with
  the accelerometer), both H7 boards, RP: no warnings; RP image + UF2
  built; fw-support tests 267 passed. Accelerometer images (CAN, USB,
  eddy + accelerometer) built under budget. H7 and RP builds with the
  option refuse it.
* Every `cargo build-fw` line of AGENTS.md plus the new one: pass; the
  Trident tool image built (identical to base).
* Host: `cargo test-quick` 2153 run, 2152 passed, 1 failed
  (`rerun_lines_watch_every_variable_and_the_file`: a count) → fixed,
  `kiseki-board` re-run 87/87; not re-run as a whole afterwards. Doc-tests
  pass; clippy clean; fmt clean; thumbv6m line builds;
  `mutated_configs_never_panic` passes.
* Not run: Miri, `cargo test-gate`, `test-realtime`, web (not needed).

## Untested

Everything on hardware: the chip, the SPI timing, DMA, sizes on a booted
board, tick cost, CAN throughput, timestamp jitter. Embassy's per-transfer
set-up time is unmeasured.

## hwtest beans (for slice 4 to block on)

301 ksk-fs4k (images: size and boot), 302 ksk-oaxx (DEVID, gravity, noise),
303 ksk-m3eg (CAN 1600 Hz 120 s: rate, loss, load, clock model),
304 ksk-x4np (CAN 3200 Hz at 1 Mbit/s: loss seen; settles ksk-aohv),
305 ksk-sm22 (fault/thermal behind a stream, stop latency),
306 ksk-s2b5 (tick cost with the task; epic ksk-e56h). Numbers were 297
to 302 on the branch; renumbered at landing (`main` took 297 to 300).

## Commits

See the final report (`jj log -r 'main..resonance-fw'`).

## Fix round 1 (2026-12-07; review `ksk-wwyf-review.md`)

Squashed into the four commits. Base `main` unchanged (`9393620a`, not
rebased). Supersedes above: the "4 empty polls" rule, the stream-start
writes, the image sizes and the test counts.

| review finding | done |
|---|---|
| 1 hwtest numbers (should-fix) | renumbered at landing (below) |
| 5 reset while idle (should-fix) | reproduced (19 samples in 200 ms). Every stream start writes the whole configuration, stream mode and Measure, and reads back INT_ENABLE, BW_RATE, DATA_FORMAT, FIFO_CTL, POWER_CTL; mismatch ends the stream `NotConfigured`. Mid-stream: reproduced (100 Hz, no event); rule below |
| 2 checkout path (minor, pre-existing) | bug ksk-05n5 (under ksk-ppoi: the build tool epic ksk-2fxf is completed); `fw/README.md` sentence corrected, tables say "built in the same directory" |
| 4 tick guard (minor) | `AGENTS.md` block runs it on the EBB36 eddy + accelerometer ELF (SysTick 2 396, bound 3 550: no new bound); script and `fw/README.md` comments |
| 6 feature coupling (minor) | comment in `fw/kiseki-fw-stm32/Cargo.toml` and the task's first line |
| 7 `eddy_probe_task` name (minor) | **not renamed**: the review says a rename moves no byte, but it changed 4 more bytes of the SKR image, and a same-length comment edit of `main.rs` 2 more (deterministic over clean builds). `main.rs` is untouched; `fw/README.md` says the local holds both sensor tasks |
| 10 jitter sentence (minor) | proposal 14.3 corrected; fit residuals added to ksk-m3eg |
| 11 Trident (minor) | status row, user guide 04, every accelerometer hwtest's setup |
| 3 margin (note) | status, user guide, hwtest setups |
| 8 join re-polls (note) | line in ksk-thp5 |
| 9 CS from cold (note) | 10 power cycles added to ksk-oaxx |
| 12 plant switch (note) | line in ksk-vbyg |

**Bound for a mid-stream reset.** The task checks the chip when it delivers
fewer than 16 samples (half the rate) in 4 polls: `NotConfigured` within 8
poll periods (80 / 40 / 20 ms at 800 / 1600 / 3200 Hz), whether the reset
chip delivers nothing or samples at 100 Hz. No bus traffic in a healthy
stream. Samples read in that time may be in the reset format; the stream
ends with the status. Choice a user would notice: a chip delivering under
half its rate with correct registers now ends the stream as `Bus`.

**Image sizes** (EBB36, text + data of 116 736; one directory):

| image | before | after | left |
|---|---|---|---|
| CAN | 99 348 | 99 684 | 17 052 |
| USB | 96 924 | 97 380 | 19 356 |
| CAN + eddy probe | 114 016 | 114 420 (at `9393620a`, before the rebase) | 2 316 then; 2 136 (114 600 of 116 736) on `main` when slice 5 landed |

Without the sensor, against `9393620a` in the same directory: EBB36 CAN,
USB, eddy and RP2040 byte-identical; SKR default differs in the same 2
panic line numbers as before this round.

**New tests** (`adxl345_task`, 14 -> 18): reset while idle; a chip that
does not hold its configuration refused at start; 100 Hz mid-stream at 3
rates and 8 phases, within 8 polls; late and bunched polls raise nothing
but `Overflow`. The start-fault test now covers all 12 start transfers.

**Checks** (final state): firmware block with the new guard line: pass
(fmt, every image, tick guard x3, every clippy, RP + UF2, fw-support 271
passed). Every `cargo build-fw` line: pass. `cargo test-quick`: 2153 run,
**2152 passed, 1 failed**, 41 skipped:
`kiseki-fw-core tests_ctx::ctx_two_threads_stream_without_refusal_bit_exactly`
(38 s in the run, under load about 15; passed alone in 9 ms; crate untouched
by the branch; bug ksk-5w5a; the full run was not repeated). Doc-tests 2
passed; clippy clean; fmt clean; thumbv6m line builds;
`mutated_configs_never_panic` passed. Not run: Miri, `test-gate`,
`test-realtime`, web.

### For the integrator: hwtest renumbering

Done at landing (2026-12-07): `main` had taken 297 to 300, so the six are
now 301 ksk-fs4k, 302 ksk-oaxx, 303 ksk-m3eg, 304 ksk-x4np, 305 ksk-sm22,
306 ksk-s2b5.
