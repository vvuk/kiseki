---
# ksk-184d
title: 'EBB36-class boards (128 KiB flash): get the firmware image well under the limit and keep it there'
status: completed
type: task
priority: high
created_at: 2026-11-29T04:07:11Z
updated_at: 2026-12-02T12:00:00Z
---

User concern 2026-11-28: many toolhead boards use the STM32G0B1CB or similar 128 KiB parts and carry an extruder, thermistors, heater outputs, a probe and often an LDC1612 on I2C. With Katapult's 8 KiB the application has 120 KiB. At opt-level 2 the EBB36 CAN image was 104 KiB (15 % margin) before the contexts split; during the split one EBB36 image overflowed by 64 bytes before being trimmed. The eddy probe on the EBB36 is not in the image yet.

Options to evaluate, with measured sizes and tick cost for each:
- [x] Per-package optimisation: speed (2) only for the hot path (kiseki-motion-eval, the fast path of kiseki-fw-core, step output), size (s or z) for everything else (link, decode, serialisation, drivers, boot). Check that per-package levels behave as expected under fat LTO.
- [x] Per-board profile switch (size build for 128 KiB boards) only if the above is not enough; measure its tick cost on the G0.
- [x] Compile out what a board cannot use (socket driver bus, other link types, probe code when the board file has no probe bus, test features).
- [x] Find the large items: cargo-bloat style report per crate and function; serde/postcard monomorphisation, formatting, panics, duplicated generic code from the three-core split.
- [x] A size budget in the build: fail (or warn loudly) when an image exceeds a set fraction of its flash region, so growth is seen when it happens; record sizes per image in fw/README.md.
- [x] Target: every 128 KiB image at or below about 75 % of its region with the eddy probe included.

Do after ksk-dhie step 2 lands (code size is moving).

## Notes (round 1, 2026-11-28)

- Per-package opt-level under fat LTO, codegen-units 1: only non-generic
  code keeps its crate's level (kiseki-motion-eval: `validate`/`end_state`
  identical at every image level). fw-core is generic over the HAL and
  embassy is generic or inlined, so their code is monomorphised in, and
  optimised at the level of, the firmware crate: root 2 with everything
  else at `s` saves 200 B. The image level is the root crate's level.
- EBB36 CAN with the eddy probe (`KISEKI_EDDY_PROBE=I2C.3,I2C.4`) overflows at
  level 2 by 2716 B.
- Largest items at level 2: the main task future (12.3 KiB), the CAN
  link Join3 (10.8 KiB), the main Join (9.9 KiB), motion/house
  `absorb_news`, SysTick (5.2 KiB), core::fmt (about 4.9 KiB, from
  Display2Format(panic info) and Debug2Format in logs).
- Candidate ELFs: fw/target-{O2,A,C,D,S,Z}/out/ (sizing script in the
  builder's scratchpad).

## Summary of Changes

- Size profile for 128 KiB boards (user decision 2026-11-28): `release-small`
  (`cargo build-small`/`clippy-small`/`run-small`), firmware crate and
  dependencies at `s`, `kiseki-motion-eval` at 2; build.rs checks
  `OPT_LEVEL` against the board's `flash-kib` (override `KISEKI_OPT_LEVEL`),
  prints the level, boot log shows it.
- Size budget: linker `ASSERT` (generated `size_budget.x`), 85 % of the
  FLASH region, exception EBB36 + probe at 90 % (ksk-01vg);
  `KISEKI_SIZE_BUDGET_PCT` for experiments; EBB36 + probe build and
  `clippy-small` added to the check block.
- 128 KiB boards: device static in `.bss` via StaticCell (`small_flash`
  cfg; 6 KiB of `.data` gone). All boards: panic and logs through defmt
  (optional `defmt` features on kiseki-proto, kiseki-link,
  kiseki-fw-support), `sites::leave` out of line.
- Sizes (flash used): EBB36 CAN 96 268 (78 %), + probe 107 628 (88 %),
  USB 94 484 (77 %), USB + probe 106 024 (86 %); SKR 154 660 (was
  157 732), H723 161 072 (was 164 668); SKR/H723 tick functions
  disassemble the same as before.
- Not reached: 75 % with the probe (remaining items in ksk-01vg). Step 3
  was already in place (link type, socket bus, probe bus are build cfgs).



## Landed 2026-11-28

EBB36 CAN 96,268 B (78 %), CAN + probe 107,636 B (88 %, listed exception at 90 %, follow-up ksk-01vg), USB 94,484 B, USB + probe 106,024 B; SKR 154,660 B; H723 161,072 B. SKR image on hardware after the change: boots, 'opt-level 2' in the boot log, idle tick typical 54, fast path 25. The 128 KiB code shape (device static in zero-initialised memory, level s) has not run on hardware: test #162.

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 160 (ksk-3jz7, todo)
- hwtest 161 (ksk-silu, todo)
- hwtest 162 (ksk-e9cz, todo)
