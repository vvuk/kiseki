---
# ksk-zlqm
title: "hwtest 187: X/Y motion and homing on the Ender 3 at 10 kHz (needs the user)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-0juz
---

Hardware test 187 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 187" or "#187" mean this bean).

Implementation: none named by a bean id (see "Closes" below)
Related beans named in the text: ksk-dphk

**Image:** the config's image, `cargo build-fw configs/printers/ender3-skr-mini-eddy.kdl --device main` (Common setup: any other image is refused when the config brings the machine up).

- [ ] **Closes:** that the 10 kHz G0 burst tick moves and homes the real
  printer as the 20 kHz build did (the hardware session of 2026-11-30 homed
  and moved X/Y at 20 kHz). Needs the user at the printer.
- **Equipment:** the Ender 3 with the SKR Mini E3 V3.0, VM on, the
  hardware-session config `configs/printers/ender3-skr-mini-eddy.kdl`.
- **Do:** the config's image (`cargo build-fw configs/printers/ender3-skr-mini-eddy.kdl --device main`, flash), then the
  same steps as the hardware session: `kiseki-device --serial $DEV
  identify` (no other program running; expect `motion_tick_ticks 800`,
  `max_steps_per_tick 12` since ksk-dphk), then the daemon
  `kiseki-printer --config configs/printers/ender3-skr-mini-eddy.kdl` and from a
  second terminal `kiseki-cli enable`, `kiseki-cli home x y`, then
  `kiseki-cli batch configs/printers/hwtest-xy-square.gcode --stats`.
- **Expected:** homing X/Y as at 20 kHz; the trigger is sampled every
  100 us (was 50 us), so the reported trigger position is quantised to
  one tick of travel: 5 um at the 50 mm/s first approach, 0.5 um at the
  5 mm/s second approach (was 2.5 um and 0.25 um), well below one
  microstep (12.5 um); repeated homing agrees within a microstep. The
  square closes on the start position; no fault; motor sound may differ
  (steps clumped per 100 us instead of 50 us). Record anything audible.

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.
