# Handoff: ksk-iwoq, the LIS2DW12 on the Sovol Zero toolhead (STM32F103)

Branch `zero-accel` (workspace `../kiseki-ws-zero-accel`), on `main`
(`e946bc74`). Never run on hardware.

## What is built

The STM32F103 image reads the toolhead's LIS2DW12 on SPI2 (SCK PB13, MISO
PB14, MOSI PB15, CS PB12). The driver and the sampling task are ksk-bthe's,
unchanged; only the per-family bus glue is new. Design notes and sources:
`docs/resonance-measurement-proposal.md` section 18.

* **fw-support `tables.rs`**
  * `accelerometer(device, spec, res, family)`: takes the chip family. The
    bus pins are checked against the family's SPI table (`spi_table`:
    `STM32F103_SPI` on the F1, from ksk-nadl); on the F1 the accelerometer
    must be on SPI2 (the only DMA mapping wired up); the H7 is refused here
    (this check used to be in build.rs).
  * `AccelBus::family`; `accelerometer_render` writes the family's DMA
    channels and interrupt binding: F1 `tx: DMA1_CH5, rx: DMA1_CH4`,
    `DMA1_CHANNEL4`/`DMA1_CHANNEL5` with one vector each; the G0 is unchanged
    (TX CH4, RX CH5, the shared DMAMUX vector). It also writes
    `pub type AccelSpi = embassy_stm32::peripherals::<SPI>`.
* **fw-support `accel_chip.rs`**: `spi_clock_at_most(kernel_hz, at_most)`,
  the fastest power-of-two divider (2..256) at or below the target.
* **fw-stm32 `spi_bus.rs`**: asks embassy for exactly that clock, computed
  from `rcc::frequency::<board::AccelSpi>()`, and logs it. Why: embassy-stm32
  0.6.0's `compute_baud_rate` rounds to the nearest divider and would run
  36 MHz / 8 = 4.5 MHz for a 4 MHz request. Result: F1 2.25 MHz (36/16),
  F1 fallback tree 4 MHz (32/8), G0 4 MHz (64/16, as before).
* **fw-stm32 `build.rs`**: the "STM32G0 firmware only" check is removed;
  `tables::accelerometer` gets the family.
* **kiseki-config `firmware_options`**: an accelerometer on an F103 device
  is accepted; H7 and RP2040 still refused ("read by the STM32G0 and
  STM32F103 firmware only so far"). **kiseki-fwbuild `printer.rs`**: runs
  `tables::accelerometer` for the F1 too, with the family.
  **fw-rp `build.rs`**: message text only.
* **Board file** `configs/boards/sovol-zero-toolhead.board.kdl`: the
  `accelerometer "LIS2DW" kind="lis2dw12" spi-bus="SPI2" cs="PB12"` entry was
  already there (ksk-fxtx); comments updated (what the image reads, DMA,
  clock).
* **AGENTS.md**: a resolve line (toolhead with the accelerometer,
  `--print | grep -q 'accelerometer "LIS2DW"'`), a `build-f1` line with
  `KISEKI_ACCELEROMETER=LIS2DW` followed by `check-tick-code.sh`, a
  `clippy-f1` line.
* **Docs**: proposal section 18 (new) and pointers in 14 and 17;
  `fw/README.md` "Accelerometer" (STM32F103 paragraph) and the toolhead
  notes; `docs/config.md`; `docs/dev/11-build-system.md`;
  `docs/dev/12-status.md` (new row, ksk-ve3r follow-ups row);
  `docs/user/06-running-kiseki.md`.

### Verified facts (RM0008 Rev 21, DS5792 Rev 13)

* SPI2 is on APB1: DS5792 Table 20 p. 56; RM0008 7.3.8 RCC_APB1ENR SPI2EN
  p. 116. APB1 at most 36 MHz: DS5792 Table 10 p. 44. The firmware sets
  APB1 = 72/2 = 36 MHz (crystal tree) or 64/2 = 32 MHz (HSI fallback,
  `chip/f1.rs`).
* SPI_CR1 BR = fPCLK/2..256: RM0008 25.5.1 pp. 742-743. F103 SPI master
  up to 18 MHz: DS5792 Table 53 p. 98. LIS2DW12 up to 10 MHz: DS11811 Rev 9
  Table 6 p. 9.
* DMA1: SPI2_RX channel 4, SPI2_TX channel 5: RM0008 13.3.7 Table 78
  p. 282; stm32-metapac 21.0.0 agrees (the image compiles against
  embassy's `RxDma`/`TxDma` traits). Same channels: I2C2 TX/RX, USART1
  TX/RX, TIM1 CH4/TRIG/COM/UP, TIM4 CH2/CH3. No F1 user today: the F1 image
  has no I2C (refused, ksk-6afm), no LED chain (G0 only), no DMA on bxCAN,
  USB or the driver line.
* Mode 3: the chip constants' compile-time assert in `spi_bus.rs`
  (unchanged).

## Deviations from the brief

* No board-file entry to add: it existed. No new hwtest: 349 is amended to
  cover the F1 bus (clock, mode, CS, poll pattern with an optional
  analyser, the boot log line) and 349 to 351 name ksk-iwoq as
  implementation; 349 is now also blocked by hwtest 333 (ksk-1r0z).
* Firmware images for the checks were built with the AGENTS.md `fw/` lines;
  the hand-over image was built once with `cargo build-fw` (board mode,
  below) and gives the same 125 508 + 188 bytes.

## Choices for the user

1. **SPI clock on the F1: 2.25 MHz** (APB1 36 MHz / 16), the fastest divider
   at or below the chips' 4 MHz `SPI_HZ`, not the 4.5 MHz embassy would
   round to. The rule applies to every family (the G0 is unchanged at
   4 MHz). 4.5 MHz would be within both chips' limits (10 and 5 MHz) if
   preferred: raise `SPI_HZ` or allow rounding up.
2. **F1 accelerometer on SPI2 only**; SPI1 and SPI3 refused with a message
   (their DMA channels are not wired up; no board needs them).
3. **DMA1 channels 4/5** are now the LIS2DW12's; the toolhead's eddy probe
   on I2C2 (ksk-6afm) uses the same fixed channels: noted on ksk-6afm; it
   needs a decision (I2C without DMA, sharing, or one sensor per image).
4. The image **logs the SPI clock** at start ("lis2dw12: SPI clock
   2250000 Hz"; nothing in `DEFMT_LOG=off` images).
5. The H7 refusal now comes from `tables::accelerometer` with a new text
   ("read by the STM32G0 and STM32F103 firmware only so far (not the
   STM32H7 ...)"); the config's message gained "and STM32F103".

## Tests

* fw-support: `tables::tests::the_zero_toolhead_lis2dw12_on_the_f103_spi2`
  (pins, F1 DMA channels and vectors, `AccelSpi`, chip type, H7 refused,
  SPI1 refused); `accel_chip::tests::the_spi_clock_is_the_fastest_divider_at_or_below_the_target`
  (G0 64 MHz -> 4 MHz, F1 36 MHz -> 2.25 MHz, 32 MHz -> 4 MHz, a sweep of
  kernel clocks and targets: never above, power of two, fastest); the
  existing accelerometer tests take `Family::G0`.
* kiseki-fwbuild: `the_f1_toolhead_refuses_what_its_image_cannot_run` now
  expects the toolhead plan with the LIS2DW12 to succeed with
  `accelerometer LIS2DW`, `spi-bus SPI2`.
* kiseki-config: the H7/RP2040 refusal test checks the new text.

## Check results (2026-12-09)

* `cargo test-quick`: 2459 passed, 41 skipped.
* `cargo test --workspace --doc`: ok (all results ok).
* `cargo clippy --workspace --all-targets`: no warnings. `cargo fmt --check`: ok.
* no_std cross-build line: ok.
* AGENTS.md build-fw resolve block, run verbatim (14 logical commands,
  including the new toolhead line and the EBB36 tool image build): 0
  failures.
* Firmware: `cargo fmt --check` ok; `cargo test -p kiseki-fw-support
  --features build`: 386 passed. Built: toolhead F1 (plain, SPI2, SPI2 +
  LIS2DW) with `check-tick-code.sh` on the LIS2DW image (run_chore 1308,
  SysTick 2787: within bounds), the F1 USB fixture and both its
  packet-SRAM refusal lines + tick-code check, EBB36 eddy + SPI2 + ADXL345
  (115 136 + 168, 1 432 bytes left of the 95 % budget), the LIS2DW G0
  fixture (100 352 + 168) + tick-code check. Clippy: the four F1 lines
  (plain, SPI2, SPI2 + LIS2DW, USB fixture), EBB36 SPI2 + ADXL345, LIS2DW
  fixture: no warnings from our code.
* Hand-over image: `cargo build-fw sovol-zero-toolhead --board
  --config-node 'firmware { status-pin "PC13"; unused-motors "E"; }'
  --config-node 'spi-bus "accel" from="main:SPI2"' --config-node
  'accelerometer "a" from="main:LIS2DW" bus="accel"'`: 125 508 + 188 bytes
  (24 % of the 504 KiB window; +17.8 KiB over SPI2 only). Its status pin
  PC13 is a build-check choice, not the board's LED: not for flashing.
* Not run: the rest of the firmware block (G0 SKR, H7, H750, RP2040 lines),
  which this change touches only through `tables.rs`'s accelerometer
  functions and build.rs's accelerometer section (reached only with
  `KISEKI_ACCELEROMETER`); no Miri, no test-gate (not asked).

## Untested

Everything on hardware: hwtests 349 to 351 (ksk-37vn, ksk-qizk, ksk-4a5a),
all gated by hwtest 333 (the F103xE part). In particular: SPI2 with DMA on
the real chip, 2.25 MHz on the toolhead's wiring, the stream at 1600 Hz
over CAN beside the rest of the F1 image.

## What remains

* ksk-6afm: the DMA channel conflict with I2C2 (note on the bean).
* ksk-7a90 (existing): size and bus-time optimisations.
