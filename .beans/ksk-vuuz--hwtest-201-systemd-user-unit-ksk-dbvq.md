---
# ksk-vuuz
title: "hwtest 201: systemd user unit (ksk-dbvq)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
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
