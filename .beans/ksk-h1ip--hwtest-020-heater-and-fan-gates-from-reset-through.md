---
# ksk-h1ip
title: "hwtest 020: Heater and fan gates from reset through boot; ENN before init"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-aj08
---

Hardware test 20 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 20" or "#20" mean this bean).

Implementation: blt-p0ew

- [ ] **Closes:** review finding "power outputs float" (PROPOSED decision
  "heaters/fans held inactive from boot", docs/decisions.md); blt-p0ew note on
  ENN.
- **Equipment:** logic analyser or scope on the MCU side of the gate buffers:
  HB PC9, HE0 PC8, FAN0 PC6, FAN1 PC7, FAN2 PB15, plus X/Y/Z/E ENABLE (PB14,
  PB11, PB1, PD1). **No heater or fan connected**; 12/24 V on so the MOSFET
  indicator LEDs show the gate state too.
- **Do:** trigger on NRST rising (or power-on); capture 2 s through the
  bootloader and Kiseki's init. Repeat with an SD-card-less power cycle and
  with a probe reset.
- **Observe:** each pin's level from reset until the boot log's
  `held inactive ...` line, and after.
- **Expected:** after Kiseki's init every heater/fan pin is driven low
  (inactive; a high MCU pin turns the load on). Before it (bootloader, reset
  state: analog/hi-Z) the level is set by the board: record whether the
  gate buffers' inputs float, read low (pull-down) or glitch, and whether
  any indicator LED flashes. ENABLE lines: record whether they read high
  (drivers off) while the MCU pins are hi-Z, i.e. whether the board or the
  TMC2209 pulls ENN up. If anything floats or glitches high, open a
  hardware-safety bean.
