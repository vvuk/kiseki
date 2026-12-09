---
# ksk-r02h
title: 'hwtest 324: Sovol Zero main board: first boot, Katapult starts the Kiseki image at 0x0802_0000'
status: todo
type: task
priority: normal
created_at: 2026-12-08T19:44:24Z
updated_at: 2026-12-09T01:20:16Z
parent: ksk-uxtd
blocked_by:
    - ksk-47c4
---

Hardware test 324 (Sovol Zero main board). Implementation: ksk-dobv. Blocked by hwtest 323.

Closes: Katapult starts an image linked at 0x0802_0000 (128 KiB offset) on the H750; the image comes up (boot checks pass, no lock-out); its RAM in the AXI SRAM at 0x2400_0000 (the stock firmware used the DTCM).

- [ ] **Firmware:** `cargo build-fw sovol-zero-main --board --flash` (USB link, Katapult). Image size about 129 KB when written; 134 868 bytes since ksk-on50 (2026-12-09), larger than 131 072 bytes: linked at 0x0802_0000, it ends past 0x0804_0000, so this first boot is now the first to write the flash hwtest 327 is about. On a write or verify failure past 0x0804_0000, record the address and stop.
- [ ] **Before:** hwtest 323's "recovery path (user)" is filled in with a path confirmed at the bench (worked at least once). Without a confirmed path, do not flash a Kiseki image.
- [ ] **Do (bed line in Katapult):** while the board waits in Katapult (before the flash) and across the reset into the image: measure PD12 (the "Hot bed control line") to GND with a meter or scope, or watch the bed (its own switch, a hand on the plate, the stock display) for a few minutes. Record whether an undriven PD12 turns the bed on; write the result into the board file's PD12 comment.
- [ ] **Do:** flash through Katapult from the stock firmware (323's path). Watch LED1 (PD13): the status pattern (fw/README.md "Status LED"), not the boot-check lock-out pattern (five flashes) and not a reset loop. Note whether the aux and exhaust fans (PE11, PB0) run during Katapult's wait and after the image starts (the image drives every pwm-output off from boot).
- [ ] **Expected:** the image runs: LED pattern for "no host" or "link up", fans off once it runs, the bed control line PD12 low. Record what the fans and PD12 / the bed did while Katapult waited. If the bed heats while Katapult waits: stop and open a bug bean (Katapult's startup pins, or a pull-down on PD12).
