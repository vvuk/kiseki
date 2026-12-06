# Handoff: ksk-eipv, H723 thermistors on ADC1 (Manta M8P V2.0)

Branch `h7-adc12`, one commit on top of `manta-board` (b4d167e3).

## What is built

- `kiseki_fw_support::chip`: `h723_adc12_channel` (PA7 7, PC4 4, PC5 8,
  PB0 9, PB1 5; DS13313 Rev 5 Table 7, p. 61), `H7Adc` and
  `h7_thermistor_adc`: ADC3 if every thermistor pin is an ADC3 input,
  ADC1 if every one is an ADC12 input, otherwise a build error (an unknown
  pin, or a mix: "thermistors on two ADCs (...): one ADC per H723 image is
  supported"). No thermistors: ADC3, as before. `adc_parts` uses it.
- `build.rs`: `cfg(h7_adc = "adc1" | "adc3")` on H7 builds.
- `fw/kiseki-fw-stm32/src/chip/h7/adc1.rs`: ADC1 by whole-register writes
  through the PAC (no `unsafe`): ADC1/2 block reset, CCR (asynchronous
  per_ck = HSI 64 MHz, /4 = 16 MHz, 8 MHz analog after the ADC's own /2),
  DEEPPWD exit, ADVREGEN + 10 µs + LDORDY (bounded, warning only),
  offset + linearity calibration (ADCALLIN = 1, 60 ms bound), BOOST = 10, 16-bit, 64.5-cycle sampling,
  PCSEL for the channels used, ADEN/ADRDY, then every configuration
  register read back. Conversions go through the existing
  `kiseki_fw_support::adc_seq::Sequencer`; DR values go through the new
  `adc_seq::wire_value` (16 bit -> 12, `None` if DR is wider than 16 bits).
- `chip/h7.rs`: the ADC3 items gated with `cfg(h7_adc = "adc3")`, code
  unchanged.

## Channel table

The bean's tentative mapping is correct: TB PB1 INP5, TH0 PB0 INP9,
TH1 PC5 INP8, TH2 PC4 INP4, TH3 PA7 INP7 (DS13313 Rev 5 Table 7, p. 61).

## How a failed conversion is reported

`Thermistors::read` returns `None` for: init step not completing, a
configuration register not reading back, timeout, overrun, SQR1 read-back
mismatch, DR wider than 16 bits, or the ADC out of service (16 failures
in a row, or a stop that did not stop). `None` leaves the published
sample old, so fw-core's stale rule reports `SensorStale` and the heaters
go off. Open and shorted thermistors are valid conversions (full scale,
zero) caught by the range check (`SensorRange`).

## Sizes (flash = vector table + text + rodata + data; region 393 216)

- Manta `cargo build-fw btt-manta-m8p-v2.0 --board`: 138 192 (35.1 %);
  `KISEKI_BOARD=btt-manta-m8p-v2.0 cargo build-h7` the same size.
- Manta `cargo build-fw configs/printers/trident-manta-ebb36.kdl --device main`: 137 596 (35.0 %).
- Octopus `KISEKI_BOARD=btt-octopus-v1.1-h723 cargo build-h7`: 137 520
  before and after. The flash binary differs in 5 bytes: the `movw`
  immediates of five defmt string indices in the main task (passed to
  `defmt::export::acquire_and_header`), which move by one when source
  lines move. The code is otherwise the same.

## Choices for the user

- One ADC per H723 image; a board with thermistors on both ADC1 and ADC3
  is refused at build time (supporting both would mean two bring-ups).
- ADC1 at 16 bit (the reset resolution), reported as 12 on the wire.
- Sample time 64.5 ADC clocks (about 9 µs per conversion, 46 µs per
  millisecond for five channels), not the longest: the 0.1 µF at each pin
  is the source for the 4 pF sampling capacitor.
- BOOST = 10, chosen to cover both readings of "ADC clock" in RM0468
  (16 MHz into the ADC, 8 MHz after its internal /2).
- Only the five Manta pins are in the ADC12 table; other ADC12 pins are
  refused until a board needs them.

## Tests

- `chip::tests::manta_thermistors_are_adc1_channels`,
  `chip::tests::octopus_still_reads_adc3_and_a_mix_or_unknown_pin_is_refused`,
  `adc_seq::tests::wire_value_scales_16_bit_and_refuses_what_does_not_fit`.
  The sequencer's own tests already cover the conversion failures.

## Checks (all run once)

- `cargo test-quick`: 1736 passed, 1 failed
  (`kiseki-host::triggered_links pty_to_pty_clean_trigger`, a pty test;
  host code was not changed; it passes when run on its own).
- `cargo test --workspace --doc`, `cargo clippy --workspace --all-targets`,
  `cargo fmt --check`, the thumbv6m build: clean.
- The build-fw blocks (resolve, flash plan, EBB36 tool image): pass.
- The full firmware block, including the new Manta `build-h7` and
  `clippy-h7` lines: pass; fw-support tests 231 passed.

## Not verified

Nothing has run on hardware. The register facts come from RM0468 Rev 3
chapter 28, the electrical limits from DS13313 Rev 5 Table 80. LDORDY availability is not settled by
RM0468 (28.3 Table 220 has no LDO row): it is polled but not fatal (fix
round). hwtest 272 (ksk-53ib) covers the readings; it is numbered after
main's 269 and manta-board's 270/271.

## Fix round (review of 08763936)

Rebased first: the commit sits on manta-board 3be598b8 (its fix round);
the five two-sided doc conflicts (docs/config.md, docs/dev/12-status.md,
docs/hardware-test-queue.md, docs/user/05-printer-configuration.md,
fw/README.md) were resolved keeping both sides: manta-board's hwtests
270 (board facts) and 271 (first boot), its `configs/sim/trident-manta-extras.kdl`
rows, and this branch's ADC1 text. This branch's hwtest is now **272**
(ksk-53ib renamed, file and every reference).

1. major (LINCALRDYW toggled at enable): fixed. ADEN is now set by a
   read-modify-write (`kiseki_fw_support::adc_seq::h7_adc12_cr::enable`:
   every bit kept as read, action bits written 0, ADEN set), so the six
   LINCALRDYWx bits are written back as read. After ADRDY all six must read
   1 (`h7_adc12_cr::linearity_kept`); otherwise init fails with "linearity
   calibration bits not all set" and the ADC gives no value, like the other
   bring-up failures. The writes before calibration stay whole-register
   (the bits are 0 since the block reset and are written 0). The boot log
   now prints ADC1_CR after ADRDY and the LDORDY state (for hwtest 272).
2. minor (LDORDY): the reviewer's reading is half right. RM0468 Rev 3
   documents LDORDY in the ADC1/ADC2 chapter's ADC_ISR (28.6.1, bit 12,
   p. 1057) and 28.4.6 (p. 983) says it can be checked, but both refer to
   28.3 "for the availability of the LDO regulator status", and Table 220
   (p. 977) has no LDO row. So: wait 10 µs (tADCVREG_STUP max, DS13313
   Table 80), then poll LDORDY for up to 1 ms; if it never sets, log a
   warning and continue (by then the regulator has had 100x its startup
   time). Making it fatal waits on hwtest 272 recording LDORDY = 1 on the
   Manta. Choice for the user: fatal or warning after the bench result.
3. minor (width failure not counted): fixed. `Sequencer::convert_wire`
   does the width check inside the sequencer: a DR wider than the
   resolution is `Failure::Width`, counts towards
   MAX_CONSECUTIVE_FAILURES (so it reaches the out-of-service latch and its
   log line), and is logged per occurrence (`ADC1: result wider than 16 bit
   on channel N, discarded`). `convert` (ADC3) is unchanged in behaviour.
4. minor (hot end of the curve): hwtest 272 now has 1 kΩ and 470 Ω 0.1 %
   resistors on TH0 with expected raw sums (11 495 and 5 956, ±655 = 1 %
   of full scale; 10 kΩ corrected to 44 571), the neighbour-pull check
   (470 Ω on one input, the next channel in the sequence open, both ways),
   and ADC1_CR read at boot (log line and a read-only probe-rs read of
   0x4002_2008; expected 0x1FC1_0201, bits 27:22 all 1) plus LDORDY.
5. minor (stale comment adc.rs:11): fixed ("ADC3 or ADC1 on the H723,
   chosen from the pins").
6. note (sample-time arithmetic): the module doc now gives the
   steady-state worst case, about 0.25 LSB12 at one conversion per channel
   per ms.
7. note (pin leakage): recorded in hwtest 272's Record line (up to about
   3 LSB12).
8. note (H723 + CAN would not build): not changed; it belongs to ksk-no9u
   (Manta FDCAN), which has to add `adc_mut` or drop the call.
9. note (handoff wording): the "Not verified" paragraph above now cites
   RM0468 for register facts.

New tests (kiseki-fw-support, adc_seq):
`a_value_wider_than_the_resolution_counts_as_a_failure`,
`adc12_enable_keeps_lincalrdyw_and_clears_action_bits`.

Sizes after the fix round: Manta board image 138 604 B (35.2 %), Trident
main 138 028 B (35.1 %); Octopus H723 137 520 B (unchanged).

Checks (run once, on the final state): `cargo test-quick` 1744 passed, 26
skipped; doc-tests, `cargo clippy --workspace --all-targets`, `cargo fmt
--check`, thumbv6m build: clean; the build-fw block (resolve, flash plan,
EBB36 tool image): pass; the full firmware block (every image incl. both
Manta lines, both tick-code guards, every clippy, RP build/UF2/clippy):
pass, fw-support tests 237 passed. Web not touched.

Base: manta-board 3be598b8 on main b195b3cc; no conflicted commit.
