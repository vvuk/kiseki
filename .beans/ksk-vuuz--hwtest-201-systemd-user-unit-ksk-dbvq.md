---
# ksk-vuuz
title: 'hwtest 201: systemd user unit (ksk-dbvq)'
status: completed
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-04T00:14:42Z
parent: ksk-esyi
---

Hardware test 201 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 201" or "#201" mean this bean).

Implementation: ksk-dbvq

- [ ] **Closes:** `docs/user/examples/kiseki-printer.service` starts the
  daemon at login and stops it cleanly.
- **Equipment:** the host machine of the printer.
- **Do:** install the unit as its header says; `systemctl --user start
  kiseki-printer`; `$C status`; `systemctl --user stop kiseki-printer`.
- **Pass:** `idle` after start; stop takes under 15 s, drivers released,
  socket removed; `journalctl --user -u kiseki-printer` shows the daemon's
  stderr.


**Result 2026-12-03.** Session 2026-12-03 (bench agent; main ff17e3ec; config configs/printers/ender3-eddy-usb-hwtest.kdl, both devices; images from main flashed today by cargo build-fw --flash: main build hash 0x28833682797d6127 (Katapult USB), eddy 0x4a7fb55de4809938 (RP2040 ROM); daemon kiseki-printer release build with --no-listen --data in a scratch dir; raw logs kept in the session's scratch results directory) The example unit installed as ~/.config/systemd/user/kiseki-printer.service with only WorkingDirectory and ExecStart changed (the worktree, ender3-eddy-usb-hwtest.kdl); systemctl --user enable --now: status idle 0.64 s after the command, both devices connected. Motors enabled, then systemctl --user stop: 0.15 s, /run/user/1000/kiseki.sock gone, board motors enabled:false. journalctl --user -u kiseki-printer showed the daemon's stderr lines (devices, socket, ws, RT note, 'signal: shutting down'). LimitRTPRIO=50 did not help: RT priority still refused (user limit). Unit disabled and removed afterwards; the daemon's default data directory ~/.local/share/kiseki/ender3-eddy-usb-hwtest is left as it was.

## Summary of Changes
The systemd user unit ran on the printer's host on 2026-12-03: idle after start, stop 0.15 s with drivers released and the socket removed, stderr in the journal.
