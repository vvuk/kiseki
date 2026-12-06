---
# ksk-4ww1
title: 'hwtest 109: H723: USB enumerate and identify'
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-06T03:03:05Z
parent: ksk-8oub
---

Hardware test 109 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 109" or "#109" mean this bean).

Implementation: ksk-rm47 (named in the queue section "Octopus V1.1 H723 first power-up (106-115)"; the test itself names no bean)

- [ ] **Closes:** OTG_HS with the internal FS PHY on PA11/PA12, HSI48 +
  CRS for 48 MHz, CDC-ACM link, the reset cause on the H7.
- **Do:** plug USB-C; `lsusb`, `ls /dev/serial/by-id/`,
  `kiseki-device --serial <dev> identify`, then `kiseki-device --serial <dev>
  call kiseki/system/info`. Unplug and replug 5 times. If it never
  enumerates and the log stops after the `app at ...` line with no
  `refusing to run`, the USB supply wait is the suspect (test 106).
- **Expected:** a full-speed device `1209:0001` "Kiseki device" with the
  UID-derived serial; identify shows board `btt-octopus-v1.1-h723`, 0
  motors, 4 heaters, 4 fans, 4 ADC channels, max_message 512; system/info
  shows the reset cause: `software` after Katapult (`pin` alone only for
  the reset button: the image reports `pin` only when no other flag is
  set, because the H7 drives NRST on every internal reset, unverified;
  after pressing reset, `pin` must appear); every replug re-enumerates.


## Observation 2026-12-05 (hwtest 268)
Not reached: the H723 image could not be flashed (ksk-b7tb). (Correction, user 2026-12-05: the board was the Trident's Manta M8P V2.0, not an Octopus; it is still on its previous firmware.)
