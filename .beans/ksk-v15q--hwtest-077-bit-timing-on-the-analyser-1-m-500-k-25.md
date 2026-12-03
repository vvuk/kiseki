---
# ksk-v15q
title: "hwtest 077: Bit timing on the analyser (1 M, 500 k, 250 k)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-r7oy
---

Hardware test 77 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 77" or "#77" mean this bean).

Implementation: blt-1x5e, ksk-11xe (named in the queue section "CAN toolhead: EBB36 CAN V1.2 (75-89)"; the test itself names no bean)

- [ ] **Closes:** the bit-timing claims (`kiseki_fw_support::can_timing`).
- **Equipment:** logic analyser on the transceiver RXD/TXD (PB0/PB1) or a
  scope on CANH/CANL.
- **Do:** builds with `--config-node 'link "can" interface="can0" id="<id>" bitrate=1000000'`, `500000`, `250000`
  (interface set to match: `ip link set can0 type can bitrate 1000000
  sample-point 0.75`, `0.875` for 500 k and 250 k), a passive scan each.
  Record the adapter's actual timing from `ip -details link show can0`
  (`sample-point`, `tq`, `prop-seg`, `phase-seg1/2`, `sjw`) next to the
  firmware's boot log line.
- **Expected:** the firmware samples at 75 % (1 M) / 87.5 % (500 k,
  250 k), the adapter at the same point (within one quantum; a mismatch:
  record it, set the adapter explicitly); bit time 1.000 / 2.000 / 4.000 us within the crystal
  tolerance; the analyser's CAN decoder decodes every frame with no
  errors; a mismatched interface rate gives error frames and no answers
  (the firmware does not autobaud).
