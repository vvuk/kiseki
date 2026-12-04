---
# ksk-ywgi
title: "hwtest 120: H723: PA14 as MOTOR7 DIR (SWD lost)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-8oub
---

Hardware test 120 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 120" or "#120" mean this bean).

Implementation: ksk-kv0j, ksk-4jsr (named in the queue section "Octopus V1.1 H723 step output (116-121)"; the test itself names no bean)

- [ ] **Closes:** the deliberate SWCLK use (board file `shared`
  MOTOR7-DIR-SWCLK) and `unused-motors` in the `firmware` node.
- **Do:** (a) default image: connect an SWD probe, try to attach after
  boot; move MOTOR7 both ways. (b) `--config-node 'firmware { unused-motors "MOTOR7"; status-pin "<free pin>" }'`: attach SWD while running; identify;
  bring up a config with steppers on MOTOR0..MOTOR6 and move each, then
  one that puts a stepper on MOTOR7.
- **Expected:** (a) no attach after init (connect under reset still
  works), MOTOR7 DIR follows the move; (b) attach works, identify reports
  8 motors with motor 7 unavailable (`unavailable_motors` = 0x80),
  socket 7 EN stays 3.3 V, each of MOTOR0..MOTOR6 moves the socket the
  config names (indices unchanged), the MOTOR7 config is refused at
  bring-up naming MOTOR7 and `unused-motors`.
  The image of (b) is built with `--config-node 'firmware { unused-motors "MOTOR7" }'`, so a config that
  does not derive it (a `firmware { unused-motors "MOTOR7" }` node) is refused
  by the build-hash check before the host sees the unavailable motor: for the
  config that puts a stepper on MOTOR7, run `kiseki-printer --config ...
  --allow-firmware-mismatch exec M114` (a one-shot bring-up: WARNING with
  both hashes, then the `unused-motors` refusal naming MOTOR7, exit 3);
  the configs for MOTOR0..MOTOR6 carry
  the `unused-motors` in their `firmware` node and use the config's image.

Procedure rewritten 2026-12-03 for the current binaries (ksk-s4w3); not run since.
