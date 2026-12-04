---
# ksk-fixw
title: "hwtest 169: Timed step output on the G0: event interrupt, fill cost, pins (ksk-3kkc round B; slot table superseded by #171)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-e56h
---

Hardware test 169 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 169" or "#169" mean this bean).

Implementation: ksk-3kkc

- [ ] **Closes:** the round-A/B cost estimates of `docs/motion.md` "Timed
  step placement" (QEMU Cortex-M0 instruction counts, not cycles,
  `fw/step-time-bench/run.sh`): fill + seal about 250 instructions per
  moving motor and 40 per step (typical tick 1 230, over budget 4 x 10
  6 189); event handler 127-135 instructions per isolated event, about 85
  per event back to back; and the timed output on real pins (DIR setup,
  spacing, counts, late frames, stops), `fw/README.md` "Timed step output".
- **Equipment:** SKR Mini E3 V3.0 over USB, logic analyser (>= 24 MHz,
  3 channels + GND) on EXP1: pin 4 = PB8 (copy of X STEP), pin 5 = PB9
  (copy of Y STEP), pin 10 = PB5 (frame / tick marker), pin 2 = GND.
  **Motor power (VM) off** (bench images never enable a driver).
- **Build** (from `fw/`; each command overwrites
  `target/thumbv6m-none-eabi/release/kiseki-fw-stm32`, copy it away):
  1. timed bench: `cargo build-fw btt-skr-mini-e3-v3.0 --board --config-node 'firmware { step-output "timed" }' --set step-mirror=PB5,PB8,PB9 --features bench-stream`
  2. burst bench, same pins: `cargo build-fw btt-skr-mini-e3-v3.0 --board --set step-mirror=PB5,PB8,PB9 --features bench-stream`
  3. normal image (unchanged behaviour): `cargo build-fw btt-skr-mini-e3-v3.0 --board`
  4. host: `cargo build --release -p kiseki-device` (repo root).
- **Do:** flash (1); check the boot log: `interrupt priorities read back
  (boot, ...): SysTick 1 (want 1), NVIC lines 0..31 min 0 max 2 (0 not at
  their level, step events line Some(15); ...)`, motion tick 10000 Hz
  (800 device ticks), no lock-out. Run `kiseki-device --serial DEV bench
  stream --profile all` with the analyser capturing; save the report.
  Flash (2), run the same profiles and capture. Flash (3): identify, `bench
  stream` refused (not a bench image), a short normal move with a driver
  enabled if convenient (burst at 20 kHz as before).
- **Expected (estimates, not evidence):**
  * timed report lines: `timed steps: N events in F frames` with F = the
    profile's ticks at 10 kHz; steps lost 0, clamped 0, seal waits 0,
    frames not sealed in time 0 after the first, frames late 0.
  * event entry lateness: almost every entry in the `<= 1 us` bin
    (entry latency about 16 cycles plus the counter read); a tail into
    `<= 2`/`<= 4 us` from PRIMASK critical sections (USB, embassy); max
    below 16 us. Handler run max about 3-5 us for an isolated event
    (about 200 cycles: entry, 130 instructions from SRAM, the 375 ns
    high time, exit), longer when several events lie within 2 us of each
    other (looped) or a frame starts.
  * placement cost (fill + seal, ticks with steps): one motor at about
    1 step/tick about 450 instructions, 80-120 device ticks (10-15 us);
    four motors (profile b) 1 200-1 600 instructions, 250-350 device
    ticks; over-budget ticks (profile c at 25 steps/tick on 4 motors)
    several thousand device ticks: profile c is expected to overrun the
    10 kHz tick (`Late` / guard) on the timed image and is a measurement
    of the over-budget path, not a pass criterion.
  * profile b (four motors, print replay) at 10 kHz: evaluation plus
    placement plus the events that preempt the tick about 60-80 % of the
    800-tick period: marginal against the proposal's 70 % gate; no guard
    trip expected (7/8). If it trips, record the tick and fill numbers:
    that is the ksk-3380 work list.
  * analyser, timed: X/Y mirror edges spread through the tick (no bursts
    at the marker); at constant speed the intervals uniform to one slot
    (8 device ticks) plus the lateness; high time >= 375 ns, low >= 375
    ns; the marker toggles every 100 us. Burst: pulses in a burst right
    after each marker edge (every 50 us). Step counts per motor equal on
    both images for the same profile (`final positions bit-exact` in both
    reports).
  Record measured cycles per event, per motor and per step here and in
  `docs/motion.md`.

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.
