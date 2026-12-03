---
# ksk-lx7m
title: "hwtest 030: Set current and microsteps, read back, check status"
status: completed
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-2l99
---

Hardware test 30 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 30" or "#30" mean this bean).

Implementation: blt-7gto

**Image:** the config's image, `cargo build-fw configs/printers/ender3-hwtest.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

**Result 2026-11-30 (hardware session, SKR in the Ender 3, main b365443f, normal image, `configs/printers/ender3-hwtest.kdl`):** (without enable) `driver setup --current 0.58` gives run 0.552 A, hold 0.276 A, vsense 0, IHOLD_IRUN 0x00080904, CHOPCONF 0x14010045 (0.58 A is just below the 0.581 A step: correct rounding down); 0.65 A gives 0.643 A, vsense 1, 0x00081409. GCONF/CHOPCONF read back equal; status ok, no flags. After enable at standstill CS_ACTUAL = IHOLD (4) at once (the drivers had been at standstill before enable). `--hold 1.0` gives IHOLD = IRUN, CS_ACTUAL 9.

- [ ] **Closes:** blt-7gto (configuration), current formula check.
- **Equipment:** motor supply on; X motor connected; optional clamp meter
  or bench supply current reading.
- **Do:**

  ```sh
  $CLI --serial $DEV driver setup 0 --current 0.6 --microsteps 16
  $CLI --serial $DEV driver read 0 gconf
  $CLI --serial $DEV driver read 0 chopconf
  $CLI --serial $DEV motor enable 0
  $CLI --serial $DEV driver status 0     # right away: CS_ACTUAL = IRUN
  sleep 3
  $CLI --serial $DEV driver status 0     # after the ramp: CS_ACTUAL = IHOLD
  $CLI --serial $DEV driver read 0 ioin
  $CLI --serial $DEV driver setup 0 --current 1.2   # refused: motor enabled
  $CLI --serial $DEV motor disable 0
  ```

- **Expected:** `driver setup` prints `run 0.581 A, hold 0.275 A rms (sense
  0.11 ohm), 16 microsteps (interpolated), StealthChop; GCONF 0x000001c0
  CHOPCONF 0x14030045 IHOLD_IRUN 0x00081208; IFCNT N; was reset true`
  (vsense 1, IRUN 18, IHOLD 8; the current is rounded down) and N = previous
  IFCNT + 6; `gconf` and `chopconf` read back the same values. After enable:
  `status ok`, `stealth true`, `standstill true`; `CS_ACTUAL` 18 (IRUN)
  right after enabling, 8 (IHOLD) after the standstill ramp: TPOWERDOWN
  (20 x 2^18 clocks = 0.44 s at 12 MHz, p. 28) plus IHOLDDELAY 8 x 2^18
  clocks per current step for 10 steps (18 -> 8, about 1.75 s, pp. 28 and
  53-54), about 2.2 s in total, so after `sleep 3`; `ioin` bit 0 = 0 (ENN
  low). The motor holds (hard to turn by hand). The second `driver setup`
  fails with "motor 0 is enabled: release it first". Then, released,
  repeat with `--current 1.2` (expect `run 1.160 A`, CHOPCONF
  0x14010045 = vsense 0, IHOLD_IRUN 0x00081409) and with `--spreadcycle`
  (GCONF 0x000001c4, CHOPCONF 0x14030005, `stealth false`). If measuring
  supply current, record it against the computed RMS. Note: `IHOLD_IRUN` is
  write-only (datasheet p. 28); only IFCNT and CS_ACTUAL confirm it.

## Summary of Changes

Run on hardware; the results are recorded above (migrated from the queue file 2026-12-02). Parts the results say were not done are noted there.
