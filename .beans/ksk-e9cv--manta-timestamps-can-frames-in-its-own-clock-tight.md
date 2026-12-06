---
# ksk-e9cv
title: 'Manta timestamps CAN frames in its own clock: tighter toolhead clock sync'
status: todo
type: feature
created_at: 2026-12-06T07:10:32Z
updated_at: 2026-12-06T07:10:32Z
parent: blt-ekw6
blocked_by:
    - ksk-no9u
---

User 2026-12-05: idea has merit; recorded for later design.

Today the toolhead's clock sync runs host -> USB-CAN adapter -> CAN, with 1 ms
USB frame scheduling in the path and a link-delay asymmetry the round trip
cannot see (blt-yumy). The Manta (H723, FDCAN1 with the onboard transceiver)
can timestamp every CAN frame it receives or sends at the hardware level, in a
clock the host already models (FDCAN timestamp counter, TX event FIFO: to be
checked against the reference manual).

That would relate the toolhead's clock to the Manta's directly, which is the
relation that matters for coordinated motion and for the triggered-stop
reference, and could bring the uncertainty well under the 350 us default
limit for triggered moves.

Two forms, to be decided at design time:
1. Manta as a listener (the plain-bus-node bean): it timestamps the frames it
   overhears between the adapter and the toolhead and reports them to the host
   over USB. No bridging.
2. Manta as the bridge over a private channel (ksk-pg52): every forwarded
   frame carries its timestamp. Prefer a separate USB endpoint pair for the
   bridged traffic over multiplexing on the Manta's own stream: USB is faster
   than CAN, so host -> bus needs flow control, and a full CAN queue must not
   block the Manta's own motion traffic. Forwarding runs below the motion tick.

Open: which frames serve as sync points (existing clock-sync exchanges, or a
dedicated one), how the host clock model takes a device-to-device relation,
what the toolhead must timestamp on its side (G0B1 bxCAN/FDCAN timestamps).
Hardware test to add when built: pin toggles at a host-scheduled tick on both
devices compared on the logic analyser, as in blt-yumy.
