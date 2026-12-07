---
# ksk-qbrh
title: "hwtest 017: Katapult's flashtool flashes Kiseki"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-wfyf
---

Hardware test 17 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 17" or "#17" mean this bean).

Implementation: blt-0fv4

- [ ] **Closes:** blt-0fv4.
- **Do:** with the board in Katapult (test 16):
  `python3 flashtool.py -d <katapult dev> -f fw/kiseki.bin`.
- **Expected:** flashtool reports success, the board restarts into Kiseki
  (`usb-Kiseki_Kiseki_device_*` appears, `$DEVICE --serial $DEV identify` works,
  status LED shows 2 flashes).
