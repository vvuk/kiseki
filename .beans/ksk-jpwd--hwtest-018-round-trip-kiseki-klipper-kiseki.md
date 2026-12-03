---
# ksk-jpwd
title: "hwtest 018: Round trip Kiseki -> Klipper -> Kiseki"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-wfyf
---

Hardware test 18 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 18" or "#18" mean this bean).

Implementation: blt-0fv4

- [ ] **Closes:** blt-0fv4.
- **Do:** touch Kiseki into Katapult (test 16), flash `klipper.bin` with
  flashtool; then from Klipper: `python3 flashtool.py -d <klipper dev> -f
  fw/kiseki.bin` (flashtool reboots Klipper into Katapult by itself).
- **Expected:** Klipper runs after the first flash (its USB device appears);
  Kiseki runs after the second, `identify` works.
