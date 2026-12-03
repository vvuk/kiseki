---
# ksk-bs0s
title: 'User guide: update for the host binaries, shorten, RP2040, one hardware status page'
status: completed
type: task
priority: normal
created_at: 2026-12-03T21:32:56Z
updated_at: 2026-12-03T21:41:44Z
---

Docs-only: bring docs/user/ up to date with the host binaries restructure (kiseki-printer, kiseki-cli client, kiseki-device), add RP2040 Eddy USB coverage, consolidate hardware status into one page, cut length roughly in half.


## Summary of Changes

- docs/user rewritten for the host binaries: kiseki-printer (daemon, one-shot check/run/exec/exec --file, options, exit codes, signals), kiseki-cli as the daemon client (commands, console, exit codes), kiseki-device as the device tool. No page teaches the hidden `kiseki-cli --config` path.
- RP2040 / BTT Eddy USB: build (page 2), flash through the ROM bootloader with udev rule, BOOTSEL, --usb-path, --uf2-dir, kiseki-device bootloader (page 3), second device with from="eddy:LDC" and i2c-bus overrides (page 5).
- New page 10-hardware-status.md, from AGENTS.md, docs/dev/12-status.md and the completed hwtest beans (incl. the 2026-12-02 third session); per-page status notes removed.
- 3327 -> about 1840 lines. Page 6 is now kiseki-printer one-shot runs; page 9 the daemon and kiseki-cli. File names kept. AGENTS.md docs-index row updated.
- Found: kiseki-monitor broken-pipe panic (bug bean).
