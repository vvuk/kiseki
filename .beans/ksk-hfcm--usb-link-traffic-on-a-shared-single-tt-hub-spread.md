---
# ksk-hfcm
title: 'USB link traffic on a shared single-TT hub: spread bursts, lighter tune sampler, fewer transfers per message (ksk-g0ot)'
status: todo
type: feature
priority: high
created_at: 2026-12-07T18:18:06Z
updated_at: 2026-12-07T18:18:06Z
parent: ksk-ppoi
blocked_by:
    - ksk-noih
---

Design: docs/usb-traffic-proposal.md (PROPOSED, decisions open). Fix side of ksk-g0ot (hub reset on the Trident's FE1.1S single TT during stall moves).

Slices (each gated as in the proposal's 'Staged build plan'):
- [ ] 0: measurement, hwtest 301 (ksk-noih); scripts/usb-capture.sh and scripts/usbmon-summary.py exist
- [ ] 1: host: clock re-sync spread, per-link spacing of synchronous request bursts (priority path, alives, halt exempt), lighter STALLGUARD_TUNE sampler; sim traffic budgets (child bean)
- [ ] 2: no wire change: device packs queued frames per transfer and pads instead of a ZLP; host gathers queued datagrams into one write; ksk-vcxh first (user decision 4)
- [ ] 3: wire batching (multi-register reads, segment batches, device-side SG sampling): user decision 5
- [ ] 4: topology (CAN adapter off the TT): user decision 6
- [ ] after each slice: E3/E5 (and E6) re-run under capture
