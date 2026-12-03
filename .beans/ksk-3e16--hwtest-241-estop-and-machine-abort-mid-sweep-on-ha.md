---
# ksk-3e16
title: "hwtest 241: `estop` and `machine.abort` mid-sweep on hardware (ksk-ffhm) (needs the user)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-jnvq
---

Hardware test 241 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 241" or "#241" mean this bean).

Implementation: ksk-ffhm

- **Energised:** as 239.
- [ ] **Closes:** the sweep ends within one point (under 0.5 s in virtual
  time on the simulator); no file written; Z unhomed; the session closed
  with the reason in the state.
- **Do:** run 239 up to accept; during the sweep `kiseki-cli --daemon
  abort` (once), repeat the procedure and `estop`; time from the command
  to motion stopping (by eye or a log).
- **Expected:** motion stops within about 0.5 s; `eddy status` shows the
  session closed (`eddy.accept failed` / `emergency stop`); no new
  calibration file.
