---
# ksk-wbzh
title: "hwtest 110: H723: IWDG with Katapult (before any load)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-8oub
---

Hardware test 110 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 110" or "#110" mean this bean).

Implementation: ksk-rm47 (named in the queue section "Octopus V1.1 H723 first power-up (106-115)"; the test itself names no bean)

- [ ] **Closes:** test 45's question on the H7 (does the reset into
  Katapult stop a running IWDG1?), the IWDG1 start/feed, the DBGMCU
  freeze while halted.
- **Do:** (the watchdog is on by default since 2026-12-03) (a) with `--features
  watchdog-test` (`cargo build-fw btt-octopus-v1.1-h723 --board --config-node
  'firmware { watchdog #true }' --features watchdog-test`): the
  executor hangs 10 s after boot; (b) the normal image under the debug
  probe (`--config-node 'firmware { status-pin "<free pin>" }'`): halt the core in probe-rs for
  2 s, resume; (c) the normal image: `kiseki-device bootloader`, then wait
  5 s in Katapult and flash.
- **Expected:** (a) reset about 0.5 s after the hang, `system/info`
  shows `independent_watchdog`; (b) no reset after the resume (the IWDG
  is frozen while halted), the link carries on; (c) Katapult stays and
  flashes (if it resets after 0.5 s: the IWDG survives the system reset
  on the H7 too; that reopens the user's decision of 2026-12-03 (watchdog on in every image): report to the user, and build this board with
  `--config-node 'firmware { watchdog #false }'` meanwhile; recovery as in
  docs/katapult-interface.md: power cycle and enter Katapult before
  Kiseki starts). Run this before any Katapult re-flash of an H723 image: the default image now has the IWDG on and RM0468 Rev 3 does not settle whether the reset stops it.
