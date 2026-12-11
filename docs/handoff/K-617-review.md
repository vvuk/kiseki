# K-617 review: I2C disabled before the embassy driver is dropped

Branch `k617b`: `sklopqrs` (fix), `mzmqyzsk` (crankyfrank config), on
main `lzmkspmn`. Reviewer read the handoff, K-617/K-616/K-625/K-626/K-627
with comments, `RESULTS-k617.md` and its raw logs, the diff, embassy-stm32
0.6.0 `i2c/{mod,v1}.rs`, `rcc/mod.rs`, `dma/dma_bdma.rs`, embassy-rp 0.10.0
`i2c.rs`; built and disassembled two images.

Verdict: **land** after a short doc/issue touch-up (no code change
required). 0 blocker, 0 major, 3 minor, 3 note.

## Findings

### 1. minor: F1 NACK path: CR1 = 0 can cancel a STOP still being generated; the docs say only the timeout path leaves a communication open

`fw/kiseki-fw-stm32/src/i2c_bus.rs:98-105`, module docs `:34-37`,
`docs/eddy-probe.md` (new bullet, "which only a transfer cut off by the
timeout leaves"); `fw/kiseki-fw-support/src/ldc1612_task.rs:425-431`.

On an address NACK, embassy's v1 `write_frame`/`read_frame`
(`i2c/v1.rs:450-456`, `:634-640`) sets CR1.STOP and returns the error.
In a stream session the task then does `link.push(Bus)` (no await),
returns `End::Failed`, and the `Bus` is dropped: CR1 is written to 0 a
few hundred cycles (a few µs at 72 MHz) after STOP was requested. A STOP
after a NACK needs SCL low time plus tSU:STO, about 2-3 µs at 400 kHz and
about 10 µs at 100 kHz. RM0008 Rev 21 26.6.1: STOP is "set and cleared by
software", so writing 0 can withdraw the request; PE = 0 is deferred
until the communication ends, which then never comes, and the clock is
gated right after. So the NACK path also drops the driver mid-
communication, most likely at 100 kHz (hwtest 368's case). The bench
evidence for an idle bus at the drop is the `End::Idle` case only
(`remote/k617-bp-predrop1.log`: code 3, CR1 0x401); no predrop capture of
an `End::Failed` exists, contrary to the handoff's "the bench cases
(Idle, Failed after a NACK) had an idle bus".

Not worse than before the fix: embassy's drop gates the clock a few
instructions later anyway, which freezes the STOP just the same, and the
pins then go to analog (lines released), the GPIO bus clear and the next
driver's RCC reset + SWRST follow. The configuration path awaits
`link.finish` before the drop, so it usually has time.

Fix direction: either (a) in `Bus::drop` on the F1 only, spin while
CR1.STOP is set, bounded by about two SCL periods of the slowest mode
(e.g. 50 µs via a cycle count, no timer), then write 0; or (b) leave the
code and correct the docs and handoff: the NACK path, too, may drop with
a STOP in flight, recovered by the bus clear as before. Either way, have
hwtest 368 note whether a NACK at 100 kHz recovers on the next session.

### 2. minor: the new `BusPort::Bus` contract is not met by the RP2040 port

`fw/kiseki-fw-support/src/ldc1612_task.rs:118-122` says "Dropping it must
leave the peripheral disabled, not only unclocked". The RP2040 port
(`fw/kiseki-fw-rp/src/ldc1612.rs:56-58`) uses embassy-rp 0.10.0's
`I2c` directly, which has no `Drop` at all (grep `Drop` in
`embassy-rp-0.10.0/src/i2c.rs`: none): IC_ENABLE stays set and the block
stays clocked. It works because embassy-rp's `new_inner` resets the
block (`i2c.rs:394-396`) and the GPIO lines take the pads, but the
shared trait now states a rule one of its two implementations breaks
(the code is the truth).

Fix direction: reword the trait doc to the actual requirement, e.g.
"the next `open` must find a working peripheral; on the STM32 that needs
it disabled before the drop (K-617), the RP2040's driver resets the block
when built", or make it an STM32 note in `i2c_bus.rs` only.

### 3. minor: hwtest 367 (K-625) names tools that do not exist

K-625 step 3: "the daemon's eddy stream or `kiseki-device` decimate 1";
step 4: "a short accelerometer stream, or `kiseki-cli`'s accelerometer
read". `kiseki-device` has no eddy or decimate command (grep
`crates/kiseki-device/src`), and `kiseki-cli` has no accelerometer read;
the nearest is `kiseki-cli resonance check x|y`, which "moves nothing"
and "configures the sensor (one exchange with its board)"
(`docs/user/06-running-kiseki.md:733-745`), and the user guide asks for
the axis homed first. A bench agent cannot run steps 3-4 as written.

Fix direction: rewrite steps 3-4 with existing commands: `kiseki-cli
eddy status` repeated for the eddy side (each one a stream start after a
hand-over), `kiseki-cli resonance check x` for the accelerometer (state
whether X must be homed, or home X first, which hwtest allows on
crankyfrank only if motion is in scope; otherwise say what does exercise
the LIS2DW12 without motion). Keep "repeat ten times".

### 4. note: "every STM32 family" covers F1 and G0 only in practice; H7 and F4 are not compiled

The config loader refuses an eddy-probe I2C bus on anything but the
STM32G0, the STM32F103 and the RP2040: `cargo build-fw btt-manta-m8p-v2.0
--board --config-node 'i2c-bus "probe" from="main:I2C3"'` ->
"is on an STM32H7 device: the I2C bus (the eddy probe's) is built for the
STM32G0, the STM32F103 and the RP2040 only so far (bean ksk-19g5)". So the
RM0468 (H723) argument in the docs and handoff concerns code no image
builds, and the F4 (I2C v1, like the F1) is the same. No harm; the
generated constant is `embassy_stm32::pac::{periph}` with the same
`periph` as `EddyProbeI2c` (`build.rs:1113-1116`), so it will be right
when those families are enabled. Suggest one clause in the docs: "where
the bus is built (G0, F1)", and that ksk-19g5's work re-checks it.

### 5. note: `sovol-zero.kdl` says "fixed since"

`configs/printers/sovol-zero.kdl:167-168`: "probably the K-617 cause
(fixed since, not re-tested: hardware test 368)". The fix has not run on
hardware either (hwtest 367). Suggest "fix built, not run on hardware:
hardware tests 367 and 368".

### 6. note: root mechanism still unexplained

`I2c::new` does an RCC reset (`rcc/mod.rs:318-`) and v1 `init` clears PE
and pulses SWRST (`i2c/v1.rs:47-77`), yet the first transfer NACKed when
PE had been left set across the clock gate. The fix is the bench's
empirical cure (diagH), and the docs say the wire was not observed. Fine
as recorded; if hwtest 367 fails intermittently, a logic-analyser capture
around `I2c::new` is the next step (pins go to AF in `new_pin!` before the
peripheral is reset).

## What held up

- **Drop order.** `Bus` has a `Drop` impl and one field: Rust runs
  `Bus::drop` before dropping the field, so CR1 is written before
  embassy's `I2c` fields drop (`tx_dma`, `rx_dma`, then `_drop_guard`:
  `rcc.disable_without_stop`, then the `Flex` pins to analog). `I2c`
  itself has no `Drop` impl. Disassembly of the crankyfrank toolhead image
  (F103): `str r0(=0) -> 0x40005800` at 0x080115d4, then `cpsid i;
  bl RccInfo::disable_with_cs` at 0x080115e2, then two `set_as_analog`.
  One I2C drop site in the image (the other `disable_with_cs` call is
  SPI2's), reached by every session end. G0B1 (`skr-i2c-exp1-4`, I2C1):
  `movs r2,#0; str r2 -> 0x40005400` at 0x08007284, then the refcount
  decrement and APB enable-bit clear inline.
- **Clock on at the write.** The driver holds an RCC refcount from
  `enable_and_reset_without_stop` until `_drop_guard` drops; the write
  precedes it.
- **Timeout path.** `with_timeout` drops the transfer future first: v1's
  `OnDrop` clears DMAEN/ITERREN/ITEVTEN, the DMA `Transfer` drop does
  `request_reset` and spins until the channel stops (`dma_bdma.rs:1157-
  1164`); then the `Bus` drops. The shared channels are released only
  after (`run`: the `end` block ends before `port.release()`;
  borrowck ties the DMA borrows to the driver). CR1 = 0 there is deferred
  on the F1 and immediate on the G0; either way no worse than the clock
  gate that followed before.
- **Forwarding.** All four `embedded_hal_async::i2c::I2c` methods are
  forwarded to the inner driver's own implementations; transaction /
  repeated-start semantics unchanged.
- **RAM.** Rebuilt toolhead image: `.kiseki_stack` 0x1a88 = 6792 B, `.data`
  0x54, `.bss` 0x3514 = 13 588, `.text` 0x17d48 = 97 608: as the handoff
  says, equal to main except 12 B of text.
- **Register constant per image.** Generated in the same block as
  `EddyProbeI2c` from the same `periph`; the G0 image's `board.rs` has
  `EDDY_PROBE_I2C_REGS = pac::I2C1` with `EDDY_PROBE_BUS = ("I2C1",
  "PB8", "PB9")`. No `unsafe`; `decisions.md` untouched (nothing that
  warrants an entry).
- **Config commit.** Only the TEMPORARY (K-617) block removed; the probe-
  cable TEMPORARY block kept; the included `resonance-test { accel
  "lis2dw" ... }` applies again. `machine_configs_load` passes;
  `check-fw-config.sh` passes.
- Commit messages follow AGENTS.md; no personal names; hwtest issues
  K-625/K-626 are steps #432/#433 of K-PLAN-11 and name K-617; K-627
  is accurate (the poll path loses the kind; a wire change).

## Checks run

- `cargo build-fw configs/machines/crankyfrank.kdl --device toolhead`:
  builds (cached), stack-frame check printed, disassembled.
- `cargo build-fw fw/test-configs/skr-i2c-exp1-4.kdl`: builds (5.8 s),
  disassembled.
- `cargo nextest run --workspace -E 'package(kiseki-config) &
  binary(machines)'`: 1 passed.
- `scripts/check-fw-config.sh`: all passed, total 9 s.

## Not checked

- The full `check-host.sh` and `check-fw.sh` (builder's numbers taken).
- The other test-config images' disassembly (ebb36-i2c-spi-adxl,
  zero-toolhead-eddy without the accelerometer).
- Any hardware behaviour; the STOP-cancel timing in finding 1 is an
  estimate from the code path and I2C timing, not measured.
