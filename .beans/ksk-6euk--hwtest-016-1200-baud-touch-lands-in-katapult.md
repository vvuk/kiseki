---
# ksk-6euk
title: "hwtest 016: 1200-baud touch lands in Katapult"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-wfyf
---

Hardware test 16 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 16" or "#16" mean this bean).

Implementation: blt-0fv4

- [ ] **Closes:** blt-0fv4 ("Tested on the SKR Mini E3").
- **Setup:** Katapult installed on the board (STM32G0B1, USB, 8 KiB offset);
  Kiseki built with `--config-node 'bootloader "katapult" offset=0x2000'` and flashed (by
  Katapult's flashtool, the SD card or the probe). Commands: `fw/README.md`,
  "Flash with Katapult".
- **Do:** start a motor stream or toggle a pin first if possible (so outputs
  are active), then `stty -F $DEV 1200`; `sleep 2; lsusb; ls /dev/serial/by-id/`.
- **Expected:** the Kiseki device disappears and a 1d50:6177 (Katapult)
  device appears; driver enables released and pins off before the reset (logic
  analyser on ENABLE/STEP and the toggled pin). Write down Katapult's
  `/dev/serial/by-id` name in `docs/katapult-interface.md` (currently
  uncertain). A Kiseki image built for `sd-card` must log "bootloader request
  ignored" and stay enumerated.
