---
# ksk-2np0
title: "hwtest 152: Split tick: four motors streaming, heater PWM edges (ksk-2v2n)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-e56h
---

Hardware test 152 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 152" or "#152" mean this bean).

Implementation: ksk-2v2n

- [ ] **Closes:** ksk-2v2n (cost under motion, PWM resolution).
- **Equipment:** as #150 (VM on, four drivers configured) for (a); for
  (b) a logic analyser on a fan output with **VM and the heater supply
  off** (only the fan pin's logic level is observed, no load).
- **Build:** the profile image of #151. For (b), which runs a config,
  build it from the config: `cargo build-fw configs/printers/ender3-skr-mini-test-fixture.kdl
  --device main --features tick-profile`, and run (b) with
  `--allow-firmware-mismatch` (a cargo feature is part of the build hash).
- **Do:** (a) #150's stream at the step limit for 30 s with the host
  polling. (b) after (a), VM and the heater supply off, **no fan
  connected** unless the fan rail is off too (as #149): start a 3 s
  capture on FAN0 with the daemon
  `kiseki-printer --config configs/printers/ender3-skr-mini-test-fixture.kdl --allow-firmware-mismatch`
  already up (idle) and run `printf 'SET_FAN FAN=part SPEED=0.5\nsleep 2\nSET_FAN FAN=part SPEED=0\n' | kiseki-cli console`
  (`part` = `main:FAN0`, fan 0; bring-up configures the heaters but
  nothing heats them); stop the daemon with Ctrl-C afterwards.
- **Expected:** (a) no `TickOverrun`; `motion tick cost max` at most
  about 200 (50 % target; #150's limit 320) and the fast-path max from
  the `tick split` line: record both in ksk-2v2n. (b) 100 Hz with every
  edge on a 200 us grid (thermal slot every 4th motion tick; was 50 us);
  single periods may differ by one 200 us step, but the mean duty over
  the capture (100 periods) is 50 % within 0.1 % (the remainder is carried
  across periods, `thermal::Pwm`; it holds by construction, the capture
  checks the firmware does it).

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.
