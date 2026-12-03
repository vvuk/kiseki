---
# ksk-9ht0
title: "hwtest 003: USB enumeration and device name"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-aj08
---

Hardware test 3 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 3" or "#3" mean this bean).

Implementation: blt-afx2

- [ ] **Closes:** blt-afx2 (part of "identify works on hardware").
- **Equipment:** USB data cable.
- **Do:** plug in; `dmesg | tail`; `lsusb | grep 1209:0001`;
  `ls -l /dev/serial/by-id/`.
- **Expected:** `cdc_acm ...: ttyACM0: USB ACM device`; `ID 1209:0001`;
  `usb-Kiseki_Kiseki_device_<device id>-if00 -> ../../ttyACM0`. The device
  id (12 base-32 characters from the UID, or the `id=` of a `--config-node 'link "usb" id=...'`) equals the
  `device id` in the boot log (see test 44). Log shows `USB configured`.
