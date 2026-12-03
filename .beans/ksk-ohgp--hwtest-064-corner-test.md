---
# ksk-ohgp
title: "hwtest 064: Corner test"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-0juz
blocked_by:
    - ksk-f7w0
---

Hardware test 64 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 64" or "#64" mean this bean).

Implementation: none named by a bean id (see "Closes" below)

- [ ] **Closes:** cornering model and the default `square-corner-velocity`.
- **Needs:** test 62, toolhead off the bed.
- **Do:** a square of 50 mm sides at F12000 (200 mm/s) ten times in a
  row, then the same with `--stop-at-corners`; then with
  `square-corner-velocity 10` and 2 in a temporary config.
- **Expected:** no lost steps (home again afterwards: the homing
  reference must agree within one full step), audibly faster with
  lookahead; corners sharper and louder with higher values. Record the
  highest value without visible frame shake; it is a machine fact for the
  config.
