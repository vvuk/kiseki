---
# ksk-u50a
title: "hwtest 200: Daemon shutdown and kill on hardware (ksk-dbvq) (needs the user)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-esyi
---

Hardware test 200 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 200" or "#200" mean this bean).

Implementation: ksk-dbvq

- **Energised:** X and Y drivers enabled and homed; the hotend heater to
  50 °C only in the optional heater part, once #45 (IWDG) has passed.
  No Z, no E.

- [ ] **Closes:** SIGTERM leaves heaters off and drivers released; a
  SIGKILL is covered by the device (host-loss timeout).
- **Equipment:** as #197; for the heater part a hotend target of 50 °C
  only once #45 (IWDG) has passed, otherwise without a heater.
- **Do:**

  ```sh
  $C enable; $C home x y
  kill -TERM $(pidof kiseki-printer)     # (a) idle
  # restart the daemon, enable and home again, then:
  kill -KILL $(pidof kiseki-printer)     # (b)
  # restart, then (c): $C estop; kill -TERM ...; restart again
  ```

- **Pass:** (a) the daemon exits within 2 s, drivers released at once
  (shafts turn), the socket file is gone; (b) drivers released by the
  board within about 5 s of the kill (host-loss timeout), board LED as for
  a lost host; a new `kiseki-printer` comes up `idle` with the
  `HostLost` fault reported and cleared as a warning in its event log;
  (c) after the estop the restarted daemon comes up `faulted` (emergency
  stop latched before the daemon restarted), refuses `enable` and is
  `idle` only after `recover`.
- **Output to keep:** daemon stderr of both runs, the restart's events.
