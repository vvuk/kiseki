# RP2040 main board that drives motors: BTT SKR Pico V1.0 (proposal)

Status: stages (a) (slices A1 to A5) and (b) built; stage (c) designed, not built. The user decided the stage order, the
PIO mode, the 125 MHz clock and bench-only hardware, and the eight
decisions of section 14 (all 2026-12-16); those choices are marked
DECIDED. Every other choice is PROPOSED or OPEN. Plan: Lific K-PLAN-29
(anchor K-139).

This proposal makes `fw/kiseki-fw-rp` drive a main board: the BTT SKR
Pico V1.0, an RP2040 with four soldered TMC2209s, two heaters, three
fans, two thermistors, four endstop inputs and an RGB LED. Today the
crate builds only the probe-only Eddy USB image ([rp2040.md](../rp2040.md)):
fw-core with zero motors, no step output, drivers, heaters, PWM, inputs
or LEDs.

Read first: [rp2040.md](../rp2040.md), [dev/06](../dev/06-step-output-and-drivers.md),
[dev/06a](../dev/06a-dma-step-output.md), [thermal.md](../thermal.md)
"Safety argument", `fw/README.md` "Tick from SRAM", "Execution contexts",
"Interrupt priorities".

## Contents

1. What it is and is not
2. Sources
3. Board facts
4. Stage (a): parity with the SKR Mini on one core, `burst` output
5. Stage (b): the motion tick on core 1
6. Stage (c): a PIO step output (`precise-pio`)
7. Wire, evaluator, schema
8. Simulator and tests
9. Costs
10. Build plan
11. Hardware tests
12. Where this disagrees with older design text
13. Open points
14. Decisions (user, 2026-12-16)

## 1. What it is and is not

| in scope | not in scope |
|---|---|
| a board file for the SKR Pico V1.0 from the vendor schematic | a printer with this board: none exists (user, 2026-12-16) |
| motors, TMC2209s on one UART, heaters, thermistors, fans on hardware PWM, endstops and probe input, the RGB LED | homing and print tests on hardware (bench tests only until a printer exists) |
| a simulated cartesian printer on the board, pinned by tests | the UART host link on the Pi header (GPIO0/1; after K-904) |
| stage (a) in buildable detail; stages (b) and (c) designed far enough that (a) leaves them open | a faster boot2 (K-623), a bootloader other than the ROM (K-828) |
| an RP2040 safety argument equal to the STM32 one | a system clock other than 125 MHz (DECIDED) |
| | the servo output (GPIO29), the laser header, the proximity-switch input beyond a plain input |

**Stages.** DECIDED (user, 2026-12-16): (a) parity with the SKR Mini
E3 V3.0 on one core with `burst` step output; (b) the motion tick moved to
core 1; (c) a new PIO step output, the RP2040 counterpart of
`precise-dma` (no CPU at step time), not a port of `precise-ring`. Each
stage lands on its own. The system clock stays 125 MHz.

## 2. Sources

| source | what | where |
|---|---|---|
| RP2040 Datasheet, release 13, build 4c5ccacb2c2f, build date 2026-11-19 | every chip fact below, cited "DS section, printed page" (PDF page = printed + 1) | `~/proj/kiseki-docs/rp2040_datasheet_build-4c5ccacb2c2f.pdf` (the build `docs/rp2040.md` cites; downloaded again 2026-12-16) |
| BTT SKR Pico schematic V1.0 (Altium, 2021-12-13) | every board fact, read from the net labels (text layer) and rendered crops | `~/proj/kiseki-docs/btt-skr-pico_schematic_v1.0.pdf` |
| BTT SKR Pico pin sheet V1.0 | connector placement only (its PDF holds designators; the drawing is graphics) | `~/proj/kiseki-docs/btt-skr-pico_pinout_v1.0.pdf` |
| embassy-rp 0.10.0, cortex-m 0.7.10, cortex-m-rt 0.7.7 source (MIT/Apache) | HAL behaviour (watchdog, multicore, critical section, PIO programs) | `~/.cargo/registry` |
| `cargo fw build` of today's images (2026-12-16, this workspace) | the size numbers of section 9 | `llvm-size -A` |

Nothing from another printer firmware or its configs was read.

## 3. Board facts

Read from the schematic nets (section 2). Everything here goes into
`configs/boards/btt-skr-pico-v1.0.board.kdl`. UNVERIFIED: not readable
from the schematic; settled by hwtest 427 (inspection) or a later test.

### MCU, clock, flash, power

| fact | value | source |
|---|---|---|
| MCU | RP2040 (U2) | schematic |
| crystal | X1 12 MHz, 10 pF load caps | schematic |
| flash | U1 W25Q16 (2 MB), QSPI, boot2 `generic-03h` as on the Eddy USB | schematic; part marking UNVERIFIED |
| SWD | header P9: SWCLK, SWDIO, GND, 3.3 V, RUN | schematic |
| reset / BOOTSEL | K2 button on RUN; BOOTSEL is the jumper JP1 (QSPI_SS through R4 1 kOhm to JP1 to GND); whether a button is fitted on its footprint UNVERIFIED | schematic |
| power | VIN 12/24 V -> TPS5450 -> 5 V -> AMS1117 -> 3.3 V. USB VBUS reaches the 5 V rail only through F1, D16 and the jumper **JP3** | schematic |
| ADC reference | ADC_VREF = AVDD through R5 0 Ohm (R3 to 3.3 V not fitted): the thermistor pull-ups and the ADC share AVDD, so readings are ratiometric | schematic |

**The bare board on USB needs JP3 fitted** (or VIN): without it the
RP2040 is unpowered. Every hwtest in section 11 says which supply it
needs.

### Steppers (TMC2209, soldered)

| motor | STEP | DIR | EN (active low) | UART address (MS1_AD0, MS2_AD1) | DIAG jumper | connectors |
|---|---|---|---|---|---|---|
| X | GPIO11 | GPIO10 | GPIO12 | 0 (GND, GND) | X-DIAG (P2) to X-STOP | X |
| Y | GPIO6 | GPIO5 | GPIO7 | 2 (GND, 3.3 V) | Y-DIAG (P10) to Y-STOP | Y |
| Z | GPIO19 | GPIO28 | GPIO2 | 1 (3.3 V, GND) | Z-DIAG (P18) to Z-STOP | Z1, Z2 in parallel |
| E | GPIO14 | GPIO13 | GPIO15 | 3 (3.3 V, 3.3 V) | E0-DIAG (P26) to E0-STOP | E |

Common to all four (schematic): STEP, DIR, EN through 100 Ohm networks
RN1-RN4; ENN pulled up to 3.3 V by 20 kOhm (R6, R32, R41, R70), so a
floating EN disables the driver; CLK to GND through 20 kOhm (internal
clock); VREF not connected; SPREAD, STDBY, INDEX not connected; sense
resistors 0.11 Ohm on BRA and BRB; PDN_UART to the shared net `UART`
with a 20 kOhm pull-down.

**Driver UART.** GPIO8 (TX4) -> R81 100 Ohm -> R82 1 kOhm -> `UART`;
GPIO9 (RX4) -> R83 100 Ohm -> `UART`. The SKR Mini's wiring exactly
(`single-wire-resistor`: the MCU reads its own echo). GPIO8 is UART1 TX
and GPIO9 UART1 RX, function F2 (DS 2.19.2, Table 280, printed p. 231).

### Power outputs

All five gate signals pass through U7, a 74HCT365 hex buffer on 5 V:
inputs FAN3_PWM, FAN2_PWM, FAN1_PWM, HB_PWM, HE_PWM and RGB, each with
a 10 kOhm pull-down (R68, R71, R73, R63, R69, R72); **OE1 and OE2 tied
to GND**, so the buffer always drives. Each MOSFET gate has a 10 Ohm
series resistor and a 20 kOhm pull-down; a high MCU pin turns the load
on (non-inverting buffer, low-side N-MOSFET).

| output | GPIO | PWM slice/channel (Table 280) | MOSFET | note |
|---|---|---|---|---|
| HE (extruder heater) | GPIO23 | PWM3 B | Q7 HY1904C2 | software PWM, as every heater |
| HB (bed heater) | GPIO21 | PWM2 B | Q6 APG120N04NF | software PWM |
| FAN1 | GPIO17 | PWM0 B | Q3 | hardware PWM |
| FAN2 | GPIO18 | PWM1 A | Q4 | hardware PWM |
| FAN3 | GPIO20 | PWM2 A | Q5 | hardware PWM; slice 2 also carries HB's pin, which stays a SIO pin |

**GPIO20 is both FAN3 and the laser header.** The pin sheet prints
GPIO20 twice; the schematic resolves it: the MCU pin's net carries both
labels FAN3_PWM and Laser_PWM. Laser_PWM goes to header P12 pin 1
through R38 100 Ohm, **unbuffered at 3.3 V**; FAN3_PWM goes through the
74HCT365. So FAN3 and the laser header are one signal. The board file
declares FAN3 and a header "LASER" whose pin 1 is GPIO20 with that note;
nothing drives the laser on its own.

### Analog inputs

| thermistor | GPIO | ADC input | divider |
|---|---|---|---|
| TH0 | GPIO27 | AIN1 | 4.7 kOhm (R25) to ADC_VREF; 2 x 2.37 kOhm in series to the pin; 0.1 uF; BAV99 clamp |
| THB | GPIO26 | AIN0 | 4.7 kOhm (R11), the same network |

Board order puts TH0 first (ADC channel 0 = TH0 on AIN1), as on the SKR
Mini. GPIO26..29 are AIN0..3 (DS 4.9.1).

### Digital inputs

| input | GPIO | wiring |
|---|---|---|
| X-STOP | GPIO4 | connector P1 pin 1, 10 kOhm pull-up to 3.3 V, 100 Ohm, 0.1 uF, then a 74LVC2G34 buffer (U11) to the pin |
| Y-STOP | GPIO3 | P4, same, U11 |
| Z-STOP | GPIO25 | P6, same, U12 |
| E0-STOP | GPIO16 | P8, same, U12 |
| PROBE | GPIO22 | net P_2 on the 3-pin jumper P21: pin 1 P_S (the proximity-switch input P14 "WD-DET" through optocoupler U6, 10 kOhm pull-down R42), pin 2 P_2 (the MCU), pin 3 PROBE (header P13, no pull-up seen). The jumper picks the source |

The endstops reach the MCU through buffers, so the MCU pull has no
effect on them (the board file says `external-pull="up"`, buffered).
No pull-up is drawn on the PROBE net; the board file defaults the MCU
pull-up, as the SKR Mini's Z-PROBE (`pull "none"` when P21 selects the
proximity input).

### Other pins

| what | GPIO | note |
|---|---|---|
| RGB | GPIO24 | through the 74HCT365 (5 V) to net RGB_1, which feeds **both** the on-board LED7 (RGB-2020, DI; DO not connected) and header P24 pin 2. The on-board LED and the first LED of an external strip receive the same data |
| SERVOS | GPIO29 | header P11 pin 3 (also ADC3 through R1, not fitted) |
| Pi header P5 | GPIO0 (TXD0), GPIO1 (RXD0) | pins 1, 2 5 V; 3 GND; 4 RXD0; 5 TXD0. UART0 (F2) |
| status LED | none | LED1-LED6 are supply and output indicators, none on a GPIO. LED1-LED5 light from VIN |

No free GPIO is left except GPIO0/GPIO1 (Pi header), GPIO29 (servo
header) and GPIO22 when no probe is used.

## 4. Stage (a): parity with the SKR Mini on one core, `burst` output

### 4.1 Structure

Same contexts as today's RP image and the STM32 burst images: the
motion interrupt is SysTick on core 0 at the highest priority, owning
fw-core's `MotionCtx` (M and its housekeeping chores) through an
`IrqCell`; thread mode runs the Embassy executor (USB link, driver task,
ADC task, LED task, supervisor). Core 1 stays in the boot ROM's wait
loop (DS 2.8.2), so the `single-core` feature of fw-support stays sound.

| piece | stage (a) |
|---|---|
| device tick | the system timer's TIMERAWL, 1 MHz (unchanged; 4.2) |
| motion tick | SysTick, **10 kHz** (100 device ticks), level 0 |
| step output | `burst`: `kiseki_fw_support::step::emit` with an RP2040 `StepIo` (SIO stores, cycle-counted waits) |
| code placement | the whole image runs from SRAM (4.3; decision 1) |
| driver bus | UART1, GPIO8/GPIO9, 115 200 Bd, the shared `single-wire-resistor` transaction |
| heaters | SIO outputs, fw-core's software PWM |
| fans | PWM slices 0, 1, 2 (hardware PWM) |
| thermistors | the shared ADC task (`adc.rs`), one-shot reads, 1 ms per channel |
| inputs | SIO inputs, pull set at run time |
| LED | PIO1 SM0 (WS2812 timing) on GPIO24; PIO0 is reserved for stage (c) |

### 4.2 Pulse timing (question 1)

The device tick stays the 1 MHz system timer. The wire carries the rate
(`Capabilities::tick_rate_hz`), the host's clock model and the simulator
already run a 1 MHz device beside 8 MHz ones (`kiseki_sim::firmware_rp_ticks`),
and the Eddy USB shares the crate. Step placement in stage (c) needs no
finer tick either: `step_interval::Entry` carries a 16-bit fraction of
a device tick.

Only the STEP and DIR pulse widths need a finer clock than 1 µs. The
burst output times them by **cycle-counted waits on the core clock**
(DECIDED, decision 2), not by counter reads:

* A STEP edge is one store to SIO `GPIO_OUT_SET` or `GPIO_OUT_CLR`
  (DS 2.3.1.2, printed p. 29; SIO is on each core's single-cycle IOPORT,
  DS 2.3.1, printed p. 27). All four STEP pins (6, 11, 14, 19) are in
  one 30-bit bank: every edge of a slot is one store, whatever pins step.
* A wait of N cycles is a loop of `subs` (1 cycle) and a taken `bne`
  (2 cycles) (DS 2.4.3, Table 82, printed pp. 72-73). Executed from SRAM
  it takes exactly 3 cycles per iteration with no other master on the
  bank; bus contention and an interrupt can only lengthen it (nothing
  preempts SysTick at level 0). So the wait is a lower bound, which is
  all the pulse rules need. 250 ns = 31.25 cycles at 125 MHz: 11
  iterations = 33 cycles = 264 ns.
* `StepTiming` is computed for the core clock (125 MHz): high, low and
  DIR setup 33 cycles each (`wait_ticks` adds one unit for phase, which
  a cycle loop does not have; harmless).

Rejected: SysTick's current value as the counter (it reloads every motion
tick, so a wait across the reload reads as elapsed: too short a pulse);
a PWM slice as a free-running 125 MHz counter (16-bit wrap every 524 µs
needs masked arithmetic in the wait, and an APB read per poll); PIO pulses
in stage (a) (that is stage (c)'s machinery).

**fw-support change.** `StepIo` gets a `wait(&self, units)` method
whose default is today's counter loop (`now()`, spin), so the STM32
code is the same; the RP2040 `StepIo` overrides it with the cycle loop.
`step::PortWords` is an STM32 BSRR word (16 set bits, 16 reset bits per
port); the RP2040 needs one 32-bit set mask and one clear mask for its
single bank. PROPOSED: `emit` becomes generic over an edge-word type
(`PortWords<P>` for the STM32, a new `SioWords` with `set`/`clr` for the
RP2040), with the STM32 instantiation unchanged; checked by the
existing `step.rs` tests and identical `check-tick-code.sh` counts on
the SKR and EBB36 images.

*As built.* `emit` is not generic. The generic version (an edge-word
trait and one `emit_words`) changed the STM32 tick code: the SKR's
`emit_pending` went from 602 to 599 instructions and the Manta's H7
`emit_pending` shrank by 468 bytes, a different slot loop on a path whose
cost is fitted. `emit` and `PortWords` stay as they were. The RP2040 has
`emit_sio`, the same steps, DIR setup and waits over `SioWords`, stored
through `BankIo::write_bank` (a trait of its own with no default, so the
pairing is a compile-time requirement); a property test checks its stores
against `emit`'s BSRR stores for random counts, polarities and DIR
changes. About 45 lines are duplicated; if the duplication hurts, the
generic version is the fallback at the price of the H7's byte identity.
On the EBB36 `emit_pending` gained 3 instructions of setup before the
first edge (code generation; the cause was not found); its pulse loop and
every wait are the same, and the SKR's tick code is identical.

*As built (A3b).* The wait is `cortex_m::asm::delay` (inline assembly
`subs` + `bne` after `.p2align 3`) in an out-of-line `stepper::step_wait`.
The count above is one cycle short: the last pass's `bne` is not taken
(1 cycle), so k passes take at least 3k - 1 cycles, and 11 passes give
32 cycles, 256 ns (not 33, 264 ns); 11 still meets 250 ns
(`step::cycle_loop_iterations`, `StepTiming::for_cycle_loop`, host
tests and const assertions). `fw/check-rp-ram.sh` checks the loop's
instructions, its alignment, its count (a `movs` of at least 11 in the
function itself, nothing else before the loop) and its three call sites
in every image with motors. The burst cost model's `slot` term
(two 264 ns waits) was not changed.

### 4.3 Code placement and XIP (question 2)

The XIP cache is 16 kB, two-way, 8-byte lines, 1-cycle hit (DS 2.6.3.1,
printed p. 124). A miss is a serial read through the SSI. With
embassy-rp's `boot2-generic-03h` (03h command, one data line, CLKDIV 2:
K-623) a miss costs 8 + 24 + 64 = 96 SCK cycles at 62.5 MHz, about
1.5 µs plus overhead (ESTIMATE from the command format, not measured).
The Eddy and SKR Mini images are 6 to 8 times the cache, and thread-mode
code (USB, the executor) evicts the tick's lines between ticks. A tick
that misses a dozen lines loses 20 µs of its 100 µs.

What `tick-in-ram` offers (`fw/kiseki-fw-stm32/build.rs`
`ramtext_sections`): a list of mangled function names placed in an
output section `.kiseki_ramtext` (VMA in RAM, load image in flash), an
ASSERT per entry, a boot copy with read-back (`ramtext.rs`, boot check
`RAM_CODE`), and `check-tick-code.sh` counting calls out of it. On the
G0 a function left in flash only costs wait states. On the RP2040 it can
cost a miss, and so can every `.rodata` load (jump tables, constant
tables) and every compiler intrinsic called from the tick (the M0+ has
no divide instruction: `__aeabi_uidiv` and friends live in `.text`).
The list does not cover `.rodata` or intrinsics.

DECIDED (decision 1): **the whole image runs from SRAM.** The same
`INSERT BEFORE .text` mechanism with patterns `*(.text .text.*)` and
`*(.rodata .rodata.*)` instead of a list, except the reset path and the
copy itself. The copy runs in a `__pre_init` hook, in flash, after the
safe levels are driven (4.6) and before `.data`/`.bss` initialisation,
with the read-back check (`RAM_CODE` on a mismatch). After that nothing
executes or reads from XIP, on either core, so stage (b) inherits it
without a per-core analysis.

Sizes (2026-12-16, `llvm-size -A`, release; bytes):

| image | .text | .rodata | .data | .bss |
|---|---|---|---|---|
| Eddy USB (RP2040), `--board btt-eddy-usb` | 97 676 | 7 992 | 252 | 9 276 |
| SKR Mini E3 V3.0 (G0), `--board`, tick in SRAM | 110 456 + 9 248 RAM code | 10 092 | 192 | 23 292 |

ESTIMATE for the SKR Pico board image: code and rodata 140 to 160 KB
(the Eddy's USB and executor plus the SKR Mini's motion, driver, thermal
and PWM paths), `.data` + `.bss` 25 to 30 KB, stack 16 KB. Total 180 to
205 KB of the 256 KB striped SRAM (DS 2.6.2: four 64 KB banks striped
at 0x2000_0000, plus two 4 KB banks). A new link-time ASSERT caps the
RAM use (PROPOSED 240 KB, leaving SRAM4 and SRAM5 for core 1's stack and
the stage (c) ring). The 512 KiB flash budget stays.

Runtime check: the XIP block counts every access (`CTR_ACC`, 32-bit,
saturating, write to clear; DS 2.6.3, printed p. 128). On one core
during the tick body nothing else reads XIP, so the tick clears it on
entry and reads it on exit: any non-zero count is logged and counted in
the tick statistics. Kept in stage (a) (two register accesses); it
proves the placement on hardware (hwtest 428). In stage (b) core 0's
accesses would mix in, so it becomes a bench-image check only.

Boot copy time: the copy runs before the clocks are set up, on the ring
oscillator (nominal 6.5 MHz, 1.8 to 12 MHz; DS 2.17.1, printed p. 216),
with the flash at half that. Copy and read-back read the image twice, at
48 to 64 flash clocks per word: for 150 KB about 1.5 s nominal, up to
5.3 s at the slowest guaranteed oscillator (ESTIMATE; the arithmetic is
in `docs/rp2040.md` "Image in SRAM"). The pins are already safe (4.6)
during it.

*As built (A3a).* The whole image runs from SRAM as designed, with these
differences:

* The stack is at the bottom of the SRAM, below the image, not at the
  top: an overflow faults below 0x2000_0000 instead of running through
  the statics into the code and the vector table copy. The HardFault entry
  takes a fresh stack pointer, as the STM32F103's and H7's do, and is in
  the SRAM image. No MPU region is used. The cap is a 16 KiB stack floor,
  which is the same 240 KiB of static RAM.
* The vector table is copied to SRAM too and VTOR points at the copy.
* embassy-rp's `__pre_init` is replaced through `--wrap=__pre_init`
  (`rt` cannot be dropped: it carries the time driver's interrupt
  handler); the boot code does its PSM reset of SIO and core 1 itself.
* The boot code stops the watchdog as its first store: the watchdog block
  survives every reset but power-on and RUN, and a watchdog a previous
  image left counting could cut the copy short on every boot.
* A read-back that differs halts in flash with interrupts masked, the
  pins at their safe levels and the watchdog stopped, instead of a
  `RAM_CODE` lock-out with the link up: the link's own code is in the
  copy that failed. The board stays dead until its power is cycled.
* The boot copy is far slower than the 30 ms first estimated (above). No
  faster copy is built.
* The XIP access count is logged by the supervisor at most once a second
  when it changes, and readable as `motion::XIP_TICKS`/`XIP_MAX` with a
  debug probe. It is not in the tick statistics (built since, in the
  bench image; the wire has no field for it).
* `fw/check-rp-ram.sh` checks every RP2040 image: only the boot path in
  flash.

### 4.4 Motion tick rate and the step limit (question 3)

**Rate: 10 kHz** (100 device ticks), as the Eddy image and the G0 burst
build. 20 kHz does not fit four motors (below).

**Cost model.** `step::BurstCost` with an `RP2040_BURST_COST` constant.
Its units must resolve a 0.75 µs slot, finer than the 1 µs device tick,
so the RP2040 model is kept in 125 ns units like the G0 one (period 800
at 10 kHz); the build converts the advertised limit, and the overrun
guard works in device ticks as everywhere. Every term is an ESTIMATE:
the G0's measured cycle counts (same Thumb-1 instruction set, both from
SRAM) scaled by 64/125 for the clock, then +25 % on every term because
nothing is measured on this chip yet.

| term | G0 (125 ns, measured or estimated) | RP2040 estimate (125 ns units) | µs |
|---|---|---|---|
| `other` | 110 | 72 | 9.0 |
| `motor` | 33 | 22 | 2.75 |
| `emit` | 80 | 52 | 6.5 |
| `plan` | 9 | 6 | 0.75 |
| `run` | 27 | 18 | 2.25 |
| `dir` | 10 | 8 | 1.0 |
| `slot` | 8 | 8 (2 x 264 ns waits + 2 edges) | 1.0 |
| `segment` | 37 | 24 | 3.0 |

Four motors, steps per tick `n` >= 4 (with the struct's own 25 % margin
on `plan`, `run`, `dir` on top): typical tick 320 + 8n, catch-up
408 + 16n, reversal catch-up 664 + 16n (units of 125 ns). Against 600
(3/4 of the period) and 1200 (3/2): **25 steps per tick per motor** (the
cap of `MAX_STEPS_PER_TICK`; the reversal tick alone would allow 33),
250 000 steps/s. At 20 kHz (period 400, budget 300) not even one step
fits four motors. Modelled idle tick (four motors, no steps) 160 units =
20 µs, 20 % of the core; four motors at 12 steps 52 µs.

DECIDED (decision 3): advertise `min(model, 16)` until hwtest 431 has
measured the terms, then the model's value. The terms were then fitted
to the bench sweep and the user decided on 2026-12-17 to raise the
limit to 25, the cap of every build (`step::MAX_STEPS_PER_TICK`); the
model alone allows 46 to 64 (`docs/rp2040.md`, "Burst cost model").

**Measurement** (hwtest 431): the bench image's tick statistics and
`ks-device tick-bench` profiles a and b (the SKR's #73 procedure) at
1..4 motors and 1..25 steps, drivers unpowered; pulse widths on the
logic analyser.

*As built (A3b).* The motion tick is 10 kHz and the build advertises
`step::rp2040_max_steps_per_tick(driven motors)`, 25 for one to four
motors (the fitted model's limit bounded by `MAX_STEPS_PER_TICK`), as the
simulator does. A sample above it latches `Late` (`StopMotion`), and so
do three overrunning ticks in a row while moving (`OverrunMonitor`), as
on the STM32 burst images; the `TickGuard` is unchanged. Built since:
the tick statistics, `kiseki/system/timing` and the `bench-stream`
image with `steps-per-tick-limit` (`docs/rp2040.md`, "Tick statistics
and the bench image"), so hardware test 431 part B runs `ks-device
tick-bench` on the bare board.

### 4.5 Peripherals (question 5)

| peripheral | use | detail | source |
|---|---|---|---|
| UART1 | TMC2209 bus | GPIO8 TX, GPIO9 RX (F2), embassy-rp `BufferedUart`, 8N1 115 200 Bd, full duplex reading the echo. UART1_IRQ at the HAL level (2) | DS 2.19.2 Table 280; 4.2 |
| PWM slices 0, 1, 2 | FAN1 (0 B), FAN2 (1 A), FAN3 (2 A) | one frequency per slice, so three independent fans. 16-bit counter, divider 1 to 255 15/16: 125 MHz / (256 x 65 536) = 7.5 Hz up to MHz. Compare 0 = output low | DS 4.5 |
| PWM slices 2 B, 3 B | none | HB and HE stay SIO pins (heaters are on software PWM on every board) | |
| ADC | TH0 (AIN1), THB (AIN0) | the shared one-shot ADC task, 2 µs per conversion at 48 MHz. Round-robin and the FIFO are not needed for two channels. Known erratum RP2040-E11: DNL peaks at codes 512, 1536, 2560, 3584 (ENOB 8.7 bits); a thermistor near those codes reads up to a few codes off, inside the jump and range rules | DS 4.9.2; Appendix B RP2040-E11, printed p. 605 |
| PIO1 SM0 | RGB LED, GPIO24 (F7) | 800 kHz WS2812 waveform from a small program of our own ("As built (A5)" below); the colour bytes pushed by DMA | DS 3 |
| PIO0 | reserved | stage (c) | |
| DMA | one channel for the LED | stage (c) takes two more (PROPOSED: the board macro hands channels 10 and 11 to nobody else) | |
| TIMER | device tick (TIMERAWL), alarm 0 = embassy's time driver | unchanged | DS 4.6 |
| SysTick | motion tick | core 0 in stage (a) | |
| watchdog | 500 ms | as today; 4.6 | DS 4.7 |

*As built (A5).* The LED is PIO1 SM0 fed by DMA channel 0 as in the
table, with a program of its own instead of embassy-rp's
`pio_programs::ws2812` (its `Pio` driver wants PIO1's interrupt bound
and its program uses side-set; neither is needed): four instructions,
`out x, 1` / `set pins, 1 [d1]` / `mov pins, x [d2]` / `set pins, 0
[d3]`, the timing in the delay fields, encoded by
`kiseki_fw_support::neopixel::pio_program` and host-tested by an
interpreter against the WS2812B and SK6812 windows. At 125 MHz the
integer clock divider is 3 (24 ns per cycle): 52 cycles per bit
(1 248 ns), high 360 ns for a 0 and 696 ns for a 1. The DMA writes the
colour bytes themselves (byte transfers, replicated to all four lanes:
DS 2.1.4), so the buffer is 256 bytes, not one word per bit; the state
machine autopulls 8 bits. The registers are written through the PAC in
thread mode; no `unsafe`, no interrupt. fw-core's LED port, its frame
buffers, latching and 500 µs reset gap are the STM32 images'; the gap
adds two bytes' time (about 20 µs) for what the state machine still has
to send once the FIFO reads empty (the rest of one bit and the last
byte, about 11.3 µs). The recoverable force leaves the chain running
(SIO does not reach a PIO pin, as the STM32's recoverable force leaves
the LED timer); the terminal force overrides the pad low and stops the
DMA channel and the state machine. The build refusal is narrowed to
plain `output`s (`docs/rp2040.md` "What the image drives" lists what is
still not built). Test configs: `skr-pico.kdl` (board mode, every motor,
the LED, log on), `full/skr-pico-log-off.kdl`, and the earlier
`full/skr-pico-software-pwm.kdl` and `full/skr-pico-mirror.kdl` (which
holds `unused-motors "E"`). Sizes in `docs/rp2040.md` "Sizes": 127 004
bytes of code and read-only data, 151 152 of static RAM, a 110 848-byte
stack, 128 256 bytes of flash; the budgets (512 KiB of flash, the 16 KiB
stack floor) are unchanged, as this proposal gives no other.

### 4.6 Safe states (question 4)

**Two ways to force a pin.** SIO `GPIO_OUT_SET/CLR` for pins the SIO
drives, PWM compare 0 for the fans: these are the *recoverable* forces
(stall layer 2, overrun guard, lock-outs), after which the outputs can
run again. The *terminal* force writes `IO_BANK0 GPIOn_CTRL.OUTOVER` =
LOW or HIGH and `OEOVER` = ENABLE for every safe pin (DS 2.19.6.1,
printed pp. 240-241): the pad then drives that level whatever FUNCSEL
selects (SIO, PWM, PIO) and whatever either core later writes to SIO.
It is one store per pin, needs no lock, and replaces the STM32's
`hw_pwm_safe` plus `hw_pwm_park` with one mechanism. Terminal paths:
panic, HardFault, DefaultHandler, bootloader entry.

`SAFE_LEVELS` (from `tables::safe_levels`, extended to GPIO numbers):
EN X/Y/Z/E high (inactive), STEP low, HE, HB, FAN1-3 low, RGB low.

| state | STEP / DIR | EN (active low) | HE, HB, FAN1-3 gates | basis |
|---|---|---|---|---|
| power-on, reset to `__pre_init` | input, pad pull-down (50-80 kOhm): low | input with pad pull-down against the board's 20 kOhm pull-up: 3.3 V x R/(R + 20k) = 2.36 to 2.64 V (UNVERIFIED that this is above the TMC2209's input-high threshold; hwtest 429 measures it) | MCU pin pulled down; buffer input has 10 kOhm to GND; buffer always enabled: gate low | DS 2.19.6.3 Table 346 (PDE reset 1, printed p. 292); IO_BANK0 FUNCSEL reset 0x1f = null (Table 286, printed p. 241); DS 5.5.3.4 (pull 50-80 kOhm, printed p. 592); schematic |
| `__pre_init`, before the image copy | SIO outputs, low | SIO output, high | SIO outputs, low | first instructions; register writes, no HAL |
| running | as driven | inactive until `kiseki/motor/enable` on a configured driver | off until a configured, armed, commanded heater | fw-core, unchanged |
| ROM bootloader entered by the host (`kiseki/bootloader/enter`) | driven low by fw-core's `all_off`, then the terminal force, then `reset_to_usb_boot(0, 0)` | driven high | driven low | as on the Eddy; the ROM's own handling of the pads after its watchdog reboot is UNVERIFIED: either the drive stays or the pads reset to pull-down; both are inactive (hwtest 429) |
| JP1 (BOOTSEL) fitted at power-on or reset | pad reset state (row 1) | row 1 | row 1 | the ROM drives only the QSPI pins and, if asked, an activity LED (DS 2.8.3.1.5); UNVERIFIED that it touches no other pad (hwtest 429) |
| watchdog reset | reset state (row 1) | row 1 | row 1 | embassy-rp's `Watchdog::start` writes PSM WDSEL = every block except ROSC and XOSC (embassy-rp 0.10.0 `watchdog.rs`), which includes RESETS; resetting RESETS puts every peripheral it controls back in reset, IO_BANK0 and PADS_BANK0 included (DS 2.13.4, Table 200, printed p. 168; RESETS RESET reset value all 1, Table 203). The firmware reads PSM WDSEL back after `start` and latches a boot lock-out if RESETS is not set |
| panic, HardFault, DefaultHandler | terminal force: low | terminal force: high | terminal force: low | `force_safe_terminal`, then `udf` / halt; the watchdog resets 0.5 s later |
| lock-out (`TickOverrun`, boot checks, refused tick) | recoverable force; the tick then only re-forces each period | high | low, heaters disarmed | as the STM32 images |

The PSM WDSEL reset value is 0 (DS 2.13.5, Table 200), so a watchdog
armed by other code than embassy's `start` would reset only the cores,
leaving pads and peripherals as they were. The read-back check above
guards against a future HAL change.

*As built (A3a).* The forces, the masks (`tables::rp2040_safe_words`), the
handlers, the bootloader entry, the WDSEL read-back and both stall
layers are built as in the table. Differences:

* `embassy_rp::init` resets IO_BANK0 and PADS_BANK0 a second time: the
  pins are in their reset state again for the milliseconds of the crystal
  start and the PLL locks, then `safe::after_init` selects SIO on the safe
  pins again (the SIO values survive). The table in `docs/rp2040.md`
  "Safe states" has both windows; hwtest 429 captures them.
* A system clock other than the build's is a `BootCheck` lock-out
  (`TICK_CLOCK`) instead of a log line. The value checked is embassy-rp's
  computed frequency, not a measurement.
* The WDSEL lock-out is `InternalError` with cause
  `INTERNAL_WATCHDOG_SCOPE` (WDSEL bits 0..15 in the detail), decoded by
  the host.

**Thermal safety argument restated for the RP2040.** Every row of
[thermal.md](../thermal.md) "Safety argument" that is fw-core holds
unchanged (command deadline 2 s, host-loss 5 s, `host_link_lost` on USB
disconnect, range, jump, stale, stuck, runaway window, `OverTemp`,
faults disarm heaters, no heating without a watchdog). The firmware rows
become:

| hazard | RP2040 mechanism | bound |
|---|---|---|
| host loss, link loss | fw-core, unchanged | as thermal.md |
| panic | `force_safe_terminal` (OUTOVER), then the watchdog | at once; reset in 0.5 s |
| HardFault, unhandled exception | `DefaultHandler` (`unsafe` by signature) and the assembly `HardFault` entry (a fresh SP, reads a frame only from inside the stack) force the same | at once |
| stack overflow | the stack starts the SRAM: the first access below 0x2000_0000 faults (UNVERIFIED on the part, hwtest 441), HardFault takes a fresh SP and forces the pins, the watchdog follows | at once; reset in 0.5 s |
| motion interrupt dead | layer 1: watchdog not fed (the supervisor feeds only while `MOTION_TICKS` moves); layer 2: `kiseki_fw_support::stall`, recoverable force + `MotionStalled` | 0.5 s; 100-150 ms |
| executor dead | the motion interrupt sees the supervisor beat frozen: `SupervisorLost`; watchdog | 350 ms; 0.5 s |
| tick over budget | `TickGuard`, as today | 8 ticks or a 64-tick window |
| flash stall delaying the tick | none possible: the image runs from SRAM (4.3) | - |
| reset hi-Z window | pad pull-downs and the board's buffer-input and gate pull-downs hold every gate low; EN at 2.4-2.6 V (hwtest 429) | reset to `__pre_init`: boot2 plus a few µs; again during `embassy_rp::init`: milliseconds |
| watchdog reset leaves pins driven | PSM WDSEL read back (above) | boot lock-out |
| bootloader entry | fw-core `all_off`, terminal force, ROM call | at once |

*As built (A4).* Heaters, fans, thermistors and inputs as in 4.5 and the
table above (`power.rs`, `inputs.rs`; `docs/rp2040.md` "Heaters, fans,
thermistors, inputs", `docs/thermal.md` "RP2040 firmware"). Differences
and details:

* The "running" row: fans on their PWM slice from `power::init`, which
  resets the PWM block and starts each slice at compare 0 (an
  active-low channel inverted) before the pin selects F4: the first
  period on the compare the reset latched, the written one from the
  first wrap (CC double-buffered); inputs at rest until configured:
  the pad pull-down on a line the board does not pull (the header
  pins), no pull on one it does (the endstops).
* A pulled USB cable reads as a USB suspend on the RP2040 (embassy-rp
  has no VBUS detection), not as a disconnect as the "host loss, link
  loss" row assumed; the link ends the session on the suspend, so
  `host_link_lost` turns the heaters off about 5 ms after the pull
  (`docs/thermal.md` "RP2040 firmware").
* At a bootloader request fw-core turns only the heaters off; fans follow
  at the terminal force, 100 to 150 ms later.
* The recoverable force's compare 0 acts at the slice's next wrap (CC is
  double-buffered, DS 4.5.2.3): within one PWM period (10 ms at the
  board's 100 Hz), not at once as the STM32's update event. Only fans
  are affected; heaters stay on SIO.
* The build refusal is narrowed to `output`s and an LED chain the config
  uses (`neopixel` not `"off"`); the `motors-only` image stays and
  refuses `hardware-pwm` and `heat-without-watchdog`. Both options are
  built for a normal image (K-1015).
* The ADC hand-over moved to `kiseki_fw_support::adc_latest` (host
  tests of a failed and a stalled conversion); the Eddy USB's
  instructions are unchanged.
* SERVOS (GPIO29) stays an input slot: the board model has no plain
  output object for it.
* The DIAG-or-switch rule and the PROBE pull with P21 on P_S are board
  file comments and doc text; the config does not check them.

### 4.7 What moves to fw-support (question 6)

The Eddy port copied `usb_link.rs`, `motion.rs`, `status.rs` and
`panic.rs`. For motors the copy would grow by the driver bus and the
step path. PROPOSED, each with the STM32 image's behaviour unchanged
(same `check-tick-code.sh` counts, same image sizes within a few
bytes, the same tests):

| moves to fw-support | from | how the STM32 image keeps it |
|---|---|---|
| the TMC2209 shared-UART transaction (`driver_bus::transact`), generic over `embedded-io-async` `Read + ReadReady + Write` | `kiseki-fw-stm32/src/driver_bus.rs` | a one-line call; embassy-stm32 and embassy-rp `BufferedUart` both implement the traits |
| `StepIo::wait` with today's loop as the default; `emit_sio` over `SioWords` (not a generic `emit`, see 4.2) | `step.rs` (already shared) | default method; `emit` and `PortWords` untouched |
| `tables::safe_levels` and the motor tables for `GPIOn` pins (port 0, pin n, a 32-bit bank) | `tables.rs` (already shared) | STM32 rows unchanged |
| RP2040 pin-function tables: UART (`rp2040_uart_pin`), PWM slice (`rp2040_pwm`) next to `rp2040_i2c_pin` | new in `chip.rs` | - |
| `RP2040_BURST_COST` | new in `step.rs` | - |

*As built (A2).* The transaction is in `kiseki-fw-core`
(`tmc_uart_bus`, feature `uart-bus`), not in fw-support: the TMC2209
codec is in fw-core, which depends on fw-support, so fw-support cannot
call it. `driver_bus::transact` returns that future. The `GPIOn` motor
tables are not built: a pin name is in the chip's own notation (the
board loader refuses `GPIOn` on an STM32 and `P<port><n>` on an RP2040),
`tables::port_pin` maps STM32 names only and `tables::bank_pin` maps
`GPIO0` to `GPIO29`. The RP2040 motor and safe-level tables are to be
written over `bank_pin` with the RP2040 build.

Stays duplicated, with a reason: `usb_link.rs` (HAL types, Katapult
touch), `motion.rs` (the RP file grows motors; the STM32 one carries
four step outputs and the CAN link), `status.rs` (watchdog and LED
HALs differ; the stall logic is already shared), `panic.rs` (the forcing
is chip-specific; the handlers are ten lines). Shared by `#[path]` as
today: `outbox.rs`, `logger.rs`, `adc.rs`.

### 4.8 Board file and config surface (question 7)

**Board file** `configs/boards/btt-skr-pico-v1.0.board.kdl`, modelled
on the SKR Mini's, with the facts of section 3:

```kdl
mcu "RP2040" { hse-hz 12_000_000; bootloader "none"; flash-kib 2048 }   // swd: OPEN 1
link "usb" { usb dp="USB_DP" dm="USB_DM" }
link "pi-uart" { uart "UART0" tx="GPIO0" rx="GPIO1"; connector "P5" }   // not built (K-904)
uart-bus "TMC-UART-BUS" peripheral="UART1" tx="GPIO8" rx="GPIO9" { mode "single-wire-resistor" }
stepper "X" connector="X" { step "GPIO11"; dir "GPIO10"; enable "GPIO12" active-low=#true
    driver "tmc2209" { uart-bus "TMC-UART-BUS" address=0; sense-ohm 0.11; diag "GPIO4" jumper="X-DIAG" } }
// Y (6/5/7, address 2), Z (19/28/2, address 1, also-connector "Z2"), E (14/13/15, address 3)
heater "HB" pin="GPIO21" active-low=#false connector="HB"
heater "HE" pin="GPIO23" active-low=#false connector="HE"
pwm-output "FAN1" pin="GPIO17" active-low=#false pwm="PWM0_B"
pwm-output "FAN2" pin="GPIO18" active-low=#false pwm="PWM1_A"
pwm-output "FAN3" pin="GPIO20" active-low=#false pwm="PWM2_A"
thermistor "TH0" pin="GPIO27" pullup-ohm=4700
thermistor "THB" pin="GPIO26" pullup-ohm=4700
input "X-STOP" pin="GPIO4" external-pull="up" filter="rc"   // buffered (74LVC2G34)
// Y-STOP GPIO3, Z-STOP GPIO25, E0-STOP GPIO16
neopixel "RGB" pin="GPIO24"          // on-board LED7 and header P24 in parallel
header "PROBE" { pin 1 gnd=#true; pin 2 "GPIO22" label="PROBE" pull="up" }   // via jumper P21
header "SERVOS" { pin 1 gnd=#true; pin 2 power="5V"; pin 3 "GPIO29" label="SERVOS" }
header "LASER" { pin 1 "GPIO20" label="Laser_PWM"; pin 2 gnd=#true; pin 3 power="VIN" }   // = FAN3
jumper "X-DIAG" connects="X.diag" to="X-STOP"   // and Y, Z, E0
```

The SWD pins are dedicated on the RP2040 (not GPIOs). The Eddy USB's
file has no `swd` node; adding one needs pin names `SWDIO`/`SWCLK` in
`kiseki-board`'s pin set (OPEN 1).

**Board model changes** (`kiseki-board`):

| change | rule |
|---|---|
| `pwm="PWM<s>_<A\|B>"` on an RP2040 | checked by formula: slice = (n / 2) mod 8, channel A for even n (DS 2.19.2 Table 280); one frequency per slice |
| `neopixel` on an RP2040 | no `timer=`; every GPIO can be driven by PIO, so the line is usable without it (the STM32 rule "without `timer=` only held low" does not apply). The PIO block is the firmware's choice, not a board fact |
| `uart "UART0\|UART1"` (link), `peripheral="UART0\|UART1"` (`uart-bus`) | pins checked in the firmware build against Table 280 (`rp2040_uart_pin`), as the I2C pins are |

**Firmware options of an RP2040 device** (`kiseki-config`
`firmware_options.rs`; today it takes `watchdog` and `log` only):

| option | stage (a) |
|---|---|
| `watchdog`, `log` | as today |
| `step-output` | `"burst"` only; the precise outputs are refused naming the STM32; stage (c) adds `"precise-pio"` |
| `unused-motors`, `hardware-pwm`, `spare-pins`, `status-pin` | allowed, as on the STM32 |
| `neopixel` (derived), `heat-without-watchdog` | allowed |
| `tick-in-ram` | refused: the RP2040 image always runs from SRAM |
| `stepper-mirror` | allowed with mirror pins GPIO0, GPIO1, GPIO29 only (DECIDED, decision 5; built in A3) |
| `spi-bus`, `accelerometer`, `can-bridge` | refused, as today |

**Build hash.** The must-match word is unchanged for an RP2040 (CPU,
boot2 variant, offset 0, board-name hash, link kind). New options enter
the config hash exactly as on the STM32: an RP2040 device derives its
options the same way, `neopixel "off"` included (DECIDED, decision 4).
This changes the Eddy USB image's build hash once: **after A1 lands the
Eddy USB must be reflashed once** with an image built from its config
(hwtest 438), or bring-up refuses it.

**Checks and images.**

| file | line |
|---|---|
| `scripts/check-fw-config.sh` | `cargo fw plan --board btt-skr-pico-v1.0`; `cargo fw plan --config configs/sim/cartesian-skr-pico.kdl --device main`; a flash dry run with `rp2040-rom` for the board |
| `fw/test-configs/skr-pico.kdl` | board mode, every motor, the LED, log on: the most complete image |
| `fw/test-configs/full/skr-pico-*.kdl` | log off; `unused-motors "E"`; software PWM fans (`hardware-pwm #false`) |
| `fw/README.md` "Size" | flash budget 512 KiB (unchanged); new RAM budget (4.3) |

*As built (A1).* The board file follows the snippet above, with
`connector=` on the fans and a header `PI` (P5: GPIO0, GPIO1) added; P5
pins 1-2 are 5 V through fuse F4 (3.5 A); only the flash part marking and
a button on the JP1 footprint are marked UNVERIFIED. The PROBE net has no pull-up drawn. The `PWM<s>_<A|B>` form is a `slice` flag
on `HwPwm` (serialised only when set, so STM32 board hashes are
unchanged); a timer channel on an RP2040 and a slice on an STM32 are
refused. The options are as in the table; `stepper-mirror` on an RP2040
is checked by the config loads (GPIO0, GPIO1, GPIO29 only) and derives
`step-mirror` as on the STM32. The Eddy USB's hash changed from
0x01a4144012d1698e to 0x01a41440bf9d460e (only `neopixel "off"`
added; the must-match word is unchanged). Not in the design: since no
firmware drives the SKR Pico before A3 and A4, `kiseki-fw-rp`'s build
script refuses any board with steppers, heaters, PWM outputs, inputs,
outputs or neopixels, and the `status-pin`, `spare-pins` and
`step-mirror` options (A3 to A5 lift what they build): `cargo fw plan`
works, `cargo fw build` fails with that reason. `check-fw-config.sh`
plans the board, the sim config (its `neopixel "board"`), the bench
machine config, a refused precise output and a flash dry run in board
mode. In the simulator an RP2040 device always gets burst output.
`configs/machines/skr-pico-bench.kdl` (section 8) is built here.

*As built (A3b).* `kiseki-fw-rp` drives the steppers and refuses a board
with heaters, `pwm-output`s, inputs, `output`s or neopixels unless the
build is the bench image `--set motors-only=1` (a new bench option with
its own build hash term): it holds those gates at the boot code's safe
levels, reads no input, reports `<version>-motors` in identify and logs
what it holds off. `unused-motors` is built (K-1015); `hardware-pwm` and
`heat-without-watchdog` came with A4 (the refusal narrowed then: "As
built (A4)" in 4.6). `step-mirror` is built (GPIO0, GPIO1, GPIO29). Refused until
built: `status-pin`, `spare-pins`, `motor-groups`, `socket-modules`,
`comm-pin-idle`, `steps-per-tick-limit`, `test-pwm-outputs`,
`test-neopixel`, `boot-marker`. Test configs: `fw/test-configs/skr-pico.kdl`
(the bench image) and `full/skr-pico-mirror.kdl`; the `full/` variants
for log off and software PWM fans wait for A4 and A5. The driver task
(4.5) is embassy-rp's `BufferedUart` with 32-byte buffers and fw-core's
`tmc_uart_bus::transact`. Sizes in `docs/rp2040.md` "Sizes": 116 636
bytes of code and read-only data, 139 792 bytes of static RAM, 122 112
bytes of stack, against the 180 to 205 KB estimated with a 16 KiB stack.

### 4.9 Behaviour on fault, stop, host loss and restart

All of it is fw-core's and unchanged; the board's part is the forcing
in 4.6. An ordinary stop (halt, triggered stop, session end) lets a
burst already handed over finish (a burst is inside one tick, so there
is nothing to drop). A lock-out forces the pins and latches. Host loss:
fw-core's 5 s timer releases drivers and disarms heaters; a USB
disconnect ends the session at once. Restart: every boot starts with
drivers released and unconfigured (the configuration gate), heaters
unconfigured.

**Stage (a) complete.** Slices A1 to A5 are built: the SKR Pico image
drives everything its board file has on one core with the burst step
output, the safety argument of 4.6 holds, and every hardware claim waits
for its hwtest (427 to 438, section 11; bench only). What is not built
(`docs/rp2040.md`, "What the image drives", lists all of it):

| not built | issue |
|---|---|
| plain `output` objects | K-1049 |
| `status-pin`, `spare-pins` | K-1050 |
| bench options `test-pwm-outputs`, `test-neopixel`, `boot-marker` | K-1051 |
| `steps-per-tick-limit`, tick statistics, the `bench-stream` image | K-1035 (built: `docs/rp2040.md` "Tick statistics and the bench image") |
| a precise step output (`precise-pio`) | K-963 |
| the motion tick on core 1 | K-962 (built: "As built (b)" in section 5) |

Stage (b) is built since ("As built (b)" in section 5). Stage (c) is the `precise-pio` step output as redesigned in
[rp2040-pio-step-redesign.md](rp2040-pio-step-redesign.md): one PIO0
state machine per motor fed with run words, the FIFO drain as the
dead-man, a simulator back end, and a cost model from the bench measured
with the RP2040 tick statistics (built).

## 5. Stage (b): the motion tick on core 1

Designed far enough to show stage (a) closes nothing off. Its own
proposal round may refine it (OPEN 6-9).

| core | runs |
|---|---|
| core 1 | SysTick (core 1's own; each M0+ has its own SysTick and NVIC, DS 2.3, printed p. 26) at level 0: fw-core's whole `MotionCtx` tick (fast path and chores), nothing else but embassy's SIO FIFO interrupt at level 2 |
| core 0 | the Embassy executor and every HAL interrupt (USB, UART1, timer alarm, DMA, PIO1) |

**Start.** `embassy_rp::multicore::spawn_core1` (embassy-rp 0.10.0
`multicore.rs`): resets core 1 through PSM FRCE_OFF, sets its stack,
launches through the SIO FIFO handshake of DS 2.8.2, installs an MPU
stack guard on core 1 (a stack overflow becomes a HardFault) and enables
`SIO_IRQ_PROC1` on core 1 for embassy's flash-write pause. Core 1's
stack: SRAM4 (4 KB, its own bank, DS 2.6.2) or a static in main SRAM,
PROPOSED 4 KB, measured by the stack-paint check the STM32 images use.
The vector table is shared (core 1 gets core 0's VTOR); core 0 never
enables its SysTick once core 1 runs, and the handler checks
`SIO.CPUID == 1` (one single-cycle read) and trips the guard otherwise.
`MotionCtx` is installed on core 0 before the launch.

**`IrqCell` soundness.** The `single-core` argument (preemption nests)
does not hold across cores. Stage (b) replaces it by *pinning*: the cell
records an owner core at install; `with` refuses (`None`, counted) on
any other core, one SIO CPUID read per access. Within the owner core the
existing protocol holds unchanged. The install's Release store and core
1's Acquire load order the value across cores. The `Sync` impl moves
from feature `single-core` to a feature `pinned-core` whose argument is
"one core touches the value after install". Thread mode on core 0 never
calls `with` once core 1 runs (today it does only before SysTick starts).

**No critical section in the motion context.** embassy-rp's
`critical-section-impl` masks interrupts on the calling core and spins
on hardware spinlock 31 (embassy-rp `critical_section_impl.rs`), so one
held on core 0 stalls core 1. Today's tick takes one: `LINK_WORK`
is an `embassy_sync::Signal<CriticalSectionRawMutex>` signalled from
SysTick. Stage (b) replaces it with a single-writer atomic flag plus a
doorbell: core 1 writes the SIO FIFO (one store; a full FIFO drops the
word, the flag still carries the event) and core 0's `SIO_IRQ_PROC0`
signals the executor. The defmt logger's gate (`logger.rs`) is
per-core; core 1 must not log unless the gate becomes a spinlock
*try*-claim that drops the line when taken (OPEN 7).

**Memory ordering.** Two cores need Release/Acquire on every published
word, not `Relaxed` plus `compiler_fence` (fw-core has 54 such sites to
audit). Every cross-context ring and word gets a host test with real
threads under Miri, whose weak-memory emulation catches a missing
Acquire.

**Watchdog.** Fed by the supervisor on core 0 only while `MOTION_TICKS`
(core 1) moves, so it covers both cores. A watchdog reset resets both
cores (PSM WDSEL PROC0, PROC1).

**Panic or HardFault on one core.** The handler forces the pins
(terminal force, OUTOVER: holds against the other core's SIO writes),
then stops the other core: from core 0, PSM FRCE_OFF.PROC1 (as
`spawn_core1` uses it); from core 1, set a `PANICKED` word that core
0's supervisor and every executor wake check, and stop feeding the
watchdog. Either way the watchdog resets the chip within 0.5 s.

**Expected `unsafe` register entries.** The `Sync` impl of `IrqCell`
under `pinned-core` (`irq_cell.rs`, already in the Miri filter; new
Miri tests with threads); core 1's stack (`static mut` borrowed once
for `spawn_core1`); core 1's SysTick and NVIC priority writes (per core,
as today's). PAC writes in embassy-rp (PSM, SIO, IO_BANK0) are safe
calls.

*As built (b).* Every RP2040 image runs the motion tick on core 1, the
Eddy USB's included (`fw/kiseki-fw-rp/src/core1.rs`; `docs/rp2040.md`
"Two cores"). There is no build option for one core: the crate has one
code path. So no build hash changes and no reflash is forced, and an Eddy
USB flashed before this stage keeps its one-core behaviour (everything
on core 0) until it is flashed again; bring-up accepts either image
(hardware test 452 runs the new one). The open points: OPEN 6, core 1's
stack is 8 KiB with a 1 KiB unused pad below it, its worst-case use
bounded by `fw/check-rp-ram.sh` (at most half the stack) and measured
by its paint on the bench; OPEN 7, core 1
logs nothing (core 0's supervisor logs the overrun guard's trip and a
stop note); OPEN 8, fw-core needed no change: its relaxed accesses are a
writer re-reading its own word, a nothing-new check followed by an
Acquire fence, the words of a sequence lock between its fences, or
statistics, and its two-thread tests already run under Miri; OPEN 9, H
stays in core 1's tick. Differences from the design above:

* Core 1 has no NVIC line enabled at all, not embassy's FIFO interrupt:
  its entry disables the two lines `spawn_core1` enabled there
  (IO_IRQ_BANK0, SIO_IRQ_PROC1) and starts the tick only if NVIC ISER
  then reads zero. Without SIO_IRQ_PROC1 on core 1 embassy-rp's
  `pause_core1` (its flash writes) would hang: nothing writes flash once
  core 1 runs (the flash unique id is read before the launch).
* Core 1's SysTick keeps its reset priority (0, the highest; nothing else
  runs on core 1), and core 0's SysTick priority write is gone: no
  priority-write `unsafe` for core 1.
* The stack is a static in `.bss` taken from a `ConstStaticCell`, not
  SRAM4 or a `static mut`: no `unsafe` for it. Below the stack, in the
  same static, lies a 1 KiB pad that holds nothing, so the one frame that
  steps over embassy-rp's 32-byte MPU guard lands there and not in another
  static; calls made from below the guard go further down unguarded, so
  the pad does not contain an overflow. Both are painted with 0xC5 before the launch. The protection
  is a check, not the guard: `fw/check-rp-ram.sh` bounds the worst-case
  stack use from the linked image and refuses an image above half the
  stack (the SKR Pico image: 1 040 bytes). SRAM4 and SRAM5 stay unused:
  the datasheet does not say where the boot ROM's code for core 1 keeps
  its stack while it waits for the launch, and `spawn_core1` writes its
  two launch words at the stack's top before that code runs. The
  HardFault entry picks the faulting core's stack by SIO CPUID (core 1's
  bounds are two words core 0 stores before the launch).
* A SysTick on a core other than core 1 returns at once (counted), rather
  than tripping the guard: the pinned cell refuses it anyway, and the
  guard's word has one writer.
* `LINK_WORK` stays an embassy `Signal`, signalled only on core 0 by the
  doorbell's interrupt (SIO_IRQ_PROC0); the doorbell is
  `kiseki_fw_support::dual_core::Doorbell` (a flag with one ring
  outstanding, `SeqCst` fences on both sides, a re-ring after 100
  skipped rings, which is 10 ms or more).
* A core 1 panic or fault does not power core 0 off: it leaves a stop
  note (`dual_core::StopNote`); core 0's supervisor then logs it, stops
  feeding the watchdog, forces the outputs and latches `MotionStalled`,
  so the host sees the fault until the reset.
* embassy-rp's start-up code on core 1 takes one critical section
  (`gpio::init`) before core 1's entry; nothing after the entry does.
  `fw/check-rp-ram.sh` checks the code reachable from SysTick and
  `core1_main`, in every executable section, for `cpsid`, the spinlock 31
  address, the critical-section acquire, the logger and indirect
  transfers (the compiler's jump tables excepted, walked whole).
* The XIP counter stays in the tick; it now counts both cores' accesses
  during the tick (both run from SRAM, so it still proves the placement).
* Tick statistics are not part of this stage (K-1035, built since:
  `docs/rp2040.md`, "Tick statistics and the bench image").

## 6. Stage (c): a PIO step output (`precise-pio`)

Superseded: the user decided on 2026-12-17 to build the redesign in
[rp2040-pio-step-redesign.md](rp2040-pio-step-redesign.md) (one state
machine per motor fed with run words) instead of the slot words below,
which did not fit the 100 us tick on the bench. Decisions 6 and 7 are
superseded by it.

### 6.1 Pin mapping (question 10)

An OUT instruction writes up to 32 bits; bit 0 goes to `OUT_BASE`, the
mapping continues for `OUT_COUNT` pins and wraps after GPIO31 (DS 3.5.6,
printed p. 329). A pin follows the PIO only if its FUNCSEL selects that
PIO block (Table 280: F6 = PIO0). So with `OUT_BASE = 0`, `OUT_COUNT =
32`, one `out pins, 32` sets every GPIO muxed to PIO0 from the matching
bit, and the scattered STEP pins 11/6/19/14 and DIR pins 10/5/28/13
need no contiguous range: they are simply the only pins muxed to PIO0.
Bit n of a word is GPIO n. Side-set and SET (at most 5 contiguous pins)
are not needed.

### 6.2 Words, slots, DMA

DECIDED (decision 6): **slot words**. One 32-bit word per 1 µs slot,
the levels of every STEP and DIR pin in that microsecond, as
precise-dma's 1 µs slots. SM0 of PIO0 runs `wait 0 irq 0` and
`out pins, 32` (the gate of 6.3 and the slot), with autopull at 32 bits,
delays making 25 cycles per loop and an integer clock divider of 5:
25 x 5 = 125 cycles = exactly 1 µs per word (an integer divider has no
jitter, DS 3.5.5). A DMA channel copies words from a ring
in SRAM to SM0's TX FIFO (TX joined, 8 deep: DS 3.5.3, printed p. 323),
paced by DREQ PIO0_TX0 (DS 2.5.3, Table 125, printed p. 113). The ring:
512 words, 2 KB, aligned to 2 KB, `RING_SEL` read, `RING_SIZE` 11 (DS
2.5.1, Table 125: 2 to 32 768 bytes). `TRANS_COUNT` reloads on every
trigger (DS Table 124); two channels chained to each other (A to B, B
to A, `CHAIN_TO`, DS 2.5.2.2) each of 512 transfers run for ever with
no CPU.

The renderer is `step_ring`'s: it already places steps on a 1 µs slot
line with the pulse rules (STEP high one slot, least period two, DIR
hold and setup), counts what was not played (`Renderer::pending`), and
has a decoder for tests. Two changes: its rings hold set/reset words, so
the RP2040 renders into two virtual 16-pin "ports" (GPIO0-15,
GPIO16-31) in BSRR layout and a *resolve* pass turns the coming slots
into level words (`level[s] = (level[s-1] | set[s]) & !reset[s]`, about
5 cycles per slot); and the cross-port `SKEW` is 0 (both halves are one
word). `step_interval::Filler::entry` is reused as is.

Alternative (event words: a delay word and a level word per change, a
merger as precise-ring's): fewer DMA words, a new renderer and timeline
slip on any underrun. Not recommended.

**Read-ahead.** The DMA keeps the 8-deep FIFO full, so a word leaves
RAM up to 9 slots before it reaches the pins (`AHEAD` >= 10, against
precise-dma's 2).

**Time alignment.** Slots and the device tick come from the same 12 MHz
crystal (clk_sys = PLL x 125/12; the timer tick = clk_ref / 12), so they
never drift. Arming reads TIMERAWL and the DMA's `TRANS_COUNT` back to
back and biases the slot origin up to one slot early, as `arm_tick`
does. An underrun (FIFO empty when SM0 pulls) stalls SM0 and shifts the
timeline for good: SM0's `FDEBUG.TXSTALL` (sticky, DS 3.7, printed
p. 357) and the per-tick position check (expected vs the DMA read
address) both catch it, latching `StepStreamStopped` with the count of
steps not played.

### 6.3 Dead-man gate

precise-dma's gate is a one-pulse timer the tick retriggers; if the tick
stops, the pacing stops. Here the ring would replay stale steps every
512 µs if nothing stopped it. DECIDED (decision 7): **a PIO countdown
on SM1 of PIO0.** Each motion tick pushes a permit (a count worth about
300 µs) into SM1's TX FIFO if it has room. SM1 loops `pull noblock`
(takes a new permit; on an empty FIFO it copies X into the OSR, DS
3.4.7.2, printed p. 317), `mov x, osr`, `jmp x-- loop`; at zero it sets
PIO IRQ flag 0 and halts. SM0's slot loop is `wait 0 irq 0` then
`out pins, 32`, so once the flag is set SM0 stalls before its next
`out`, with no CPU involved. Seven instructions of the 32-word
instruction memory (INSTR_MEM0..31, DS 3.7, printed p. 355). Re-arming clears the flag and restarts SM1, only from the
tick, only with nothing pending (as precise-dma's silent re-arm).

Alternative: re-point the playing DMA channel's `CHAIN_TO` each tick so
an un-refreshed chain ends. Rests on writing `CTRL` of a busy channel
through a non-triggering alias taking effect at completion, which the
datasheet does not state (Table 125); it would need a bench test first.

### 6.4 Stops

| stop | action |
|---|---|
| ordinary (halt, triggered stop, host loss) | nothing: placed steps play out, as precise-dma |
| `Shutdown` fault | disable SM0 and SM1, abort both DMA channels (CHAN_ABORT), wait one slot, force STEP low through SIO (FUNCSEL back to SIO with OUT low), count `pending`, re-arm on the next idle tick with a zeroed ring |
| lock-out | the same, then stays stopped until reset |
| panic, HardFault, bootloader | terminal force (OUTOVER) first, then disable the SMs; no wait |

**One writer of DIR**: in a `precise-pio` image DIR pins are muxed to
PIO0 while armed; the burst path is not built.

### 6.5 Limits and cost

Pulse rule: 100 slots per 100 µs tick, least period 2: 50 steps per
tick. The CPU decides: `step_ring` placement on the M0+ has no measured
cost; the H750 measured 45 cycles per step and 500 per sample on an M7.
ESTIMATE for the M0+ 2 to 3 times that, plus the resolve pass (500
cycles per tick) and the divisions in `Filler::entry` (no divide
instruction; the SIO hardware divider, 8 cycles, DS 2.3.1.5, is the
remedy). With the whole core 1 for the tick (stage (b)), about 15 steps
per tick per motor for four motors (150 000 steps/s), ESTIMATE. The
build computes it from an `RP2040_PIO_COST` model fitted by a bench
hwtest, as `H7_DMA_COST` was.

## 7. Wire, evaluator, schema

**No wire or evaluator change in any stage; `SCHEMA_HASH` does not
change.** The RP2040 reports its tick rate, motion tick and step limit
through the existing `Capabilities`; the precise output's `step_lead`
and `step_timed` are device-internal. The XIP access count is a log and
statistics value inside the image (no new `TickTiming` field).

## 8. Simulator and tests

| what | stage (a) |
|---|---|
| tick rates | `kiseki_sim::firmware_rp_ticks` unchanged: 1 MHz, 100 ticks per motion tick |
| step limit | `firmware_step_limit` gets an RP2040 arm: `RP2040_BURST_COST.advertised(driven)` (the model's limit bounded by 25); `kiseki-machine` `sim.rs` stops forcing 0 for every RP2040 device (0 stays for one with no stepper, the Eddy) |
| step output | `SimStepOutput::Burst`, unchanged |
| printer config | `configs/sim/cartesian-skr-pico.kdl`: a plain cartesian, 220 x 220 x 250, X/Y/Z endstop homing, extruder E, hotend on HE/TH0, bed on HB/THB, part fan FAN1, hotend fan FAN2 bound to the heater, FAN3 a controller fan bound to the motors, the RGB LED (1 LED). Under `configs/sim/` because no such printer exists |
| pinned by | a `kiseki-gcode` integration test in virtual time: bring-up, driver setup on all four UART addresses, home, heat both heaters, run `data/test-data/` G-code, bit-exact mirror on the 1 MHz device, the advertised limit not exceeded |
| `ks-printer check` | the config passes; `--sim` runs |
| bench machine config | `configs/machines/skr-pico-bench.kdl`, including the sim config, replacing the device id: the hwtests that run `ks-printer` use it (DECIDED, decision 8) |

Stage (b) adds nothing to the simulator (the cores are an
implementation detail; fw-core's contexts already run as separate
events). Stage (c) adds `SimStepOutput::PrecisePio`, a copy of the
precise-dma simulation with the 9-slot read-ahead, the PIO gate (a
switch for a missed permit) and a stalled-FIFO switch, plus an
end-to-end test on the sim config.

## 9. Costs

| cost | stage (a) | stage (b) | stage (c) |
|---|---|---|---|
| flash | image ~150-170 KB of 512 KiB budget (ESTIMATE; Eddy 106 KB measured) | +2 KB | +6-8 KB (renderer, PIO programs, setup) |
| RAM | whole image copied: 180-205 KB of 256 KB (ESTIMATE, 4.3) | +4 KB core 1 stack | +2 KB ring, +1 KB renderer state |
| wire | none | none | none |
| CPU | idle tick ~20 µs per 100 µs (20 %); four motors at 12 steps ~52 µs (model with margins, ESTIMATE) | core 0 freed of the tick | resolve pass ~4 µs per tick, placement ~100-150 cycles per step (ESTIMATE) |
| boot | +~30 ms image copy (ESTIMATE) | - | - |

## 10. Build plan

Stage (a) in five slices, landed in order (each its own branch, review,
landing). Sizes are rough line counts including tests.

| slice | Lific step | what | crates | size |
|---|---|---|---|---|
| A1 board, config, simulator | #637 | board file; `PWMs_X` and RP2040 neopixel rules in `kiseki-board`; RP2040 options in `firmware_options.rs` (4.8), derived as on the STM32 (the Eddy USB's hash changes once: reflash it, hwtest 438); `RP2040_BURST_COST` and the sim limit; `configs/sim/cartesian-skr-pico.kdl` and its integration test; `check-fw-config.sh` plan lines | kiseki-board, kiseki-config, kiseki-sim, kiseki-machine, kiseki-gcode (tests), fw-support (`step.rs` const), configs, scripts | ~1 000 |
| A2 fw-support shared pieces | new step under #638 | UART transaction generic (4.7); `StepIo::wait`; `emit_sio` with `SioWords`; GPIO-number pin mapping (`bank_pin`); RP2040 UART/PWM pin tables. STM32 behaviour unchanged (tick-code counts, sizes) | fw-support, fw-stm32 (call sites) | ~400 |
| A3 motors and drivers | #639 | RAM image (link, `__pre_init` copy, RAM budget, `RAM_CODE`); early safe levels; terminal force (OUTOVER); HardFault/DefaultHandler; motor tables and `StepOutput`; RP2040 `StepIo`; driver task on UART1; stall layer 2 and supervisor beat; PSM WDSEL read-back; XIP access statistic; `stepper-mirror` on GPIO0, GPIO1, GPIO29 (decision 5); limit from the burst model, bounded by 25; `MAX_STEPS_PER_TICK`. Safety-critical: opus build, review and delta review | fw-rp | ~1 600 |
| A4 heaters, thermistors, fans, inputs | #640 | heater SIO outputs; PWM slices for fans (`pwm=`), compare-0 recoverable force; thermistor channels; inputs with run-time pull; thermal doc section for the RP2040. Safety-critical: opus, delta review | fw-rp, docs | ~900 |
| A5 LED, test configs, docs | #641 | PIO1 WS2812 driver; `fw/test-configs/skr-pico.kdl` and `full/` variants; size table; `docs/rp2040.md` (main board), `fw/README.md`, user guide hardware status and flashing, `docs/board-definition.md` RP2040 rules, status rows, `docs/hardware-test-queue.md` board note | fw-rp, fw, docs | ~500 + docs |

Stage (b): one slice after A5 (#643), ~800 lines: `pinned-core`
`IrqCell`, the doorbell, the ordering audit with Miri thread tests,
`spawn_core1`, panic cross-stop, logger gate. Stage (c): two slices after
(b) (#644): (c1) the PIO programs, DMA ring and gate with the renderer
and resolve pass, host tests and the simulator back end (~1 500); (c2)
cost model from the bench and the build option (~300).

A1 and A2 touch `step.rs` both: A2 first, then A1 (or one branch).

## 11. Hardware tests

Bench tests on the bare board on `garage` (plugged in by USB; user,
2026-12-16). No homing or print test until a printer exists. Images are
flashed through the ROM bootloader on `garage` (deploy, then `ks-fw
flash`, or UF2 copy). Each test names what must be connected.

| hwtest | checks | needs connected |
|---|---|---|
| 427 | board facts by inspection: chip, crystal, flash part marking, TMC2209 markings, sense resistors, jumper positions (JP3, DIAG, P21), JP1 (BOOTSEL), silkscreen revision | nothing (eyes, magnifier) |
| 428 | first boot: identify, USB, reset cause, ROM flash and reboot to the ROM, tick statistics with the XIP access count 0, RAM use | USB with JP3 fitted |
| 429 | safe levels: EN voltage at reset and in BOOTSEL (the 20 k / pad pull-down divider), gate levels of HE/HB/FAN1-3 at power-on, in BOOTSEL, after a watchdog reset (`watchdog-test` image), a panic (`panic-test`), a lock-out; PSM WDSEL read-back logged | USB with JP3; multimeter or logic analyser on the gates (buffer outputs) and an EN pad |
| 430 | driver UART: read IOIN and GCONF of all four drivers at addresses 0-3, the echo check, a full `tmc2209::setup` without enabling | motor supply 12/24 V on VIN (the drivers answer only with VS); no motor |
| 431 | step timing: STEP high/low and DIR setup >= 250 ns, slots of four motors in parallel; tick-bench sweep fitting `RP2040_BURST_COST`; the advertised limit | logic analyser on the driver-side pads of RN1-RN4 (or the mirror pins GPIO0, GPIO1, GPIO29, decision 5); USB only (drivers unpowered) |
| 432 | one motor moves: enable, `ks-device move` both ways, step count on the analyser equals the commanded steps, release on host loss | one stepper motor on X, motor supply |
| 433 | thermistors: TH0 and THB at room temperature within 3 °C of a reference; open and short give `SensorRange` | a 100 k NTC (or a 100 kOhm resistor = 25 °C) on each input; USB with JP3 |
| 434 | power outputs: HE, HB, FAN1-3 switched by the host, indicator LEDs, fan PWM frequency and duty on the analyser, compare-0 force on a lock-out | motor supply on VIN (LEDs light from VIN); analyser on the FAN gate side |
| 435 | a controlled heat: hotend block to 60 °C under host control and back, runaway monitor armed, then a provoked `HeatingStalled` (thermistor pulled out of the block) | heater cartridge and thermistor in a block, VIN supply |
| 436 | inputs: X/Y/Z/E0-STOP and PROBE (both P21 positions) read by `ks-device`, the DIAG jumper path with a stall | a switch or a wire to GND per input; for DIAG one motor and supply |
| 437 | the RGB LED: colours on the on-board LED7; a strip on P24 shows the same first LED | nothing (5 V from VIN or JP3) |
| 438 | the Eddy USB reflashed once after A1 (its build hash changes, decision 4): the Ender 3 config's image flashed through the ROM, bring-up accepts it, an eddy probe sample | the Eddy USB on the Ender 3 (deadender) by USB |

Stages (b) and (c) file their own hwtests with their slices (core 1
tick timing and the cross-core panic; PIO pulse placement on the
analyser, the gate on a stalled tick, the limit sweep).

## 12. Where this disagrees with older design text

`docs/proposals/firmware-contexts-proposal.md` section 9 ("Dual-core
specifics for RP2040, outline, unverified"):

| section 9 says | this proposal |
|---|---|
| the 1 MHz timer is too coarse; a PWM slice or the system tick counter would be needed as the device clock | the device tick stays 1 MHz (it already works for the Eddy and on the wire); only pulse widths need a finer clock: cycle-counted waits in (a), PIO slots in (c) |
| M's code and data run from RAM by per-function placement | the whole image runs from SRAM: per-function placement misses `.rodata` and intrinsics, and a miss costs microseconds here |
| core 1 start, stack, vector table and the multicore critical section come from the HAL | start and stack do (`spawn_core1`, verified in embassy-rp 0.10.0); the multicore critical section must not be used by the motion context at all, and today's tick uses one (`LINK_WORK`); the shared vector table needs the CPUID check |
| section 4, panic row: "GPIO output is shared, so the forcing core's writes already hold the pins (assumed)" | SIO output is shared (DS 2.3.1.2), but the other core can write it again; the terminal force uses IO_BANK0 OUTOVER, which no SIO write overrides |
| section 2: core 1 "its own timer interrupt (or a tight loop on a timer alarm)" | agreed: core 1's own SysTick |

A pointer to this proposal is added at the top of section 9.

## 13. Open points

1. OPEN: the `swd` node for the RP2040's dedicated SWD pins (pin names
   in `kiseki-board`, or no node).
2. OPEN: whether the RP2040's TMC2209 EN level at reset (2.36-2.64 V,
   section 4.6) is a clean high; hwtest 429. If not, a board note and
   nothing else (the drivers are unconfigured and STEP is low).
3. DECIDED (decision 8): the bench machine config is
   `configs/machines/skr-pico-bench.kdl`.
4. DECIDED (user, 2026-12-17): the advertised limit after hwtest 431 is
   25, the model fitted to the sweep, bounded by `MAX_STEPS_PER_TICK`.
5. OPEN: whether `reset_to_usb_boot` resets the pads (hwtest 429; safe
   either way).
6. Built (b): core 1's stack is 8 KiB, with a 1 KiB pad below it; its
   worst-case use is bounded by `fw/check-rp-ram.sh` (at most half) and
   measured by the paint on the bench (hardware test 449).
7. Built (b): no logging from core 1.
8. Built (b): the fw-core ordering audit changed nothing ("As built (b)").
9. Built (b): H stays in core 1's tick.
10. OPEN (c): the M0+ cost of `step_ring` placement and of
    `Filler::entry`'s divisions; whether the SIO divider is needed.
11. OPEN (c): DMA channel numbers and PIO0 SM numbers fixed in the
    board macro.

## 14. Decisions (user, 2026-12-16: every recommendation accepted except decision 4)

1. **Where the code runs.** (a) The whole image from SRAM; (b) the
   tick's functions from SRAM by the `tick-in-ram` list, the XIP access
   counter proving it on hardware; (c) everything from flash.
   **DECIDED (a):** a cache miss costs about 1.5 µs, the list cannot
   cover `.rodata` or intrinsics, and with two cores the counter can no
   longer prove the placement per core. RAM use stays near 200 of 256 KB.
2. **Pulse timing in stage (a).** (a) Cycle-counted waits from SRAM;
   (b) a PWM slice as a 125 MHz counter; (c) PIO pulses already in
   stage (a). **DECIDED (a):** a lower bound from the datasheet's cycle
   counts, no peripheral, a few lines in `StepIo`.
3. **Step limit before measurement.** (a) The model's value capped at
   16 steps per tick until hwtest 431; (b) the model's 25 at once; (c)
   the SKR Mini's 12. **DECIDED (a):** the terms are estimates, and
   160 000 steps/s is more than a bench needs. Raised to 25 after the
   sweep (open question 4).
4. **The Eddy USB image's build hash.** (a) Unchanged: an RP2040 device
   derives new options only when not at their default; (b) the options
   enter the hash as on the STM32, and the Eddy is reflashed once. The
   draft recommended (a). **DECIDED (b), by the user:** one rule for
   every chip; the Eddy USB is reflashed once after slice A1 (hwtest
   438).
5. **Analyser access for the step tests.** (a) Clip onto the
   driver-side pads of RN1-RN4; (b) `stepper-mirror` on the RP2040 with
   mirror pins GPIO0, GPIO1, GPIO29. **DECIDED (b), in slice A3:** three
   header pins make hwtests 431 and 432 repeatable.
6. **Stage (c) word format.** SUPERSEDED 2026-12-17 by
   [rp2040-pio-step-redesign.md](rp2040-pio-step-redesign.md) (run words
   per motor). (a) One level word per 1 µs slot through
   `out pins, 32`; (b) event words (delay plus levels). **DECIDED (a):**
   it reuses the `step_ring` renderer, its rules and its tests, and a
   late tick cannot shift the timeline silently.
7. **Stage (c) dead-man gate.** SUPERSEDED 2026-12-17 by
   [rp2040-pio-step-redesign.md](rp2040-pio-step-redesign.md) (the FIFO
   drain is the dead-man). (a) A PIO countdown state machine that
   stalls the step machine when the tick stops renewing it; (b)
   re-pointed DMA chaining. **DECIDED (a):** it works without the CPU and
   the DMA, on documented PIO behaviour only.
8. **Bench machine config.** (a) `configs/machines/skr-pico-bench.kdl`
   for the bare board on `garage`; (b) none. **DECIDED (a):** the
   hwtests run like every other machine's.
