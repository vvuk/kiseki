---
# ksk-gkhm
title: "hwtest 117: H723: step pulse width and spacing per port on the analyser"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-8oub
---

Hardware test 117 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 117" or "#117" mean this bean).

Implementation: ksk-kv0j, ksk-4jsr (named in the queue section "Octopus V1.1 H723 step output (116-121)"; the test itself names no bean)

- [ ] **Closes:** multi-port slots (`step::emit`), the settle read-back
  (`chip::settle_gpio`), widths by construction on every port.
- **Equipment:** logic analyser >= 24 MS/s (100 MS/s better) on the 8 STEP
  pins (PF13, PG0, PF11, PG4, PF9, PC13, PE2, PE6) and 2 DIR pins on
  different ports (PF12 MOTOR0, PE3 MOTOR6 or as the board file says),
  empty sockets.
- **Do:** enable all 8 motors; stream a constant-velocity move at 16 steps
  per tick on all 8 (320 000 steps/s) and one with one motor at 16 and the
  others at 1; reverse once.
- **Expected:** every STEP high >= 250 ns and low >= 250 ns on every port
  (expected about 0.4..0.6 us each); pins on one port switch together,
  ports at most a few hundred ns apart within an edge; each motor's pulse
  count per tick equals the sample; the first STEP edge after a DIR
  change >= 250 ns after the DIR edge on every port (DIR setup); DIR
  changes >= 250 ns after the last STEP edge (DIR hold).
