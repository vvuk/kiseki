---
# ksk-zpqc
title: 'Manta on the toolhead CAN bus as a plain node: direct stop and keepalive, no bridging'
status: todo
type: feature
created_at: 2026-12-06T07:10:32Z
updated_at: 2026-12-06T07:10:32Z
parent: ksk-ppoi
blocked_by:
    - ksk-no9u
    - blt-q5qq
---

User 2026-12-05: to be implemented after the initial Trident bring-up.

The Manta M8P V2.0 has an onboard CAN transceiver on FDCAN1 (PD0/PD1, connector
J11; board file `link "can"`). Wire it onto the same bus as the USB-CAN adapter
and the EBB36. Nothing else about the layout changes: the host keeps talking to
the toolhead through the adapter (`can0`) and to the Manta over USB serial. The
Manta is a third node that only receives (and, for its own triggers, sends) the
stop and keepalive broadcasts. No frame forwarding, no multiplexing, no new
host link type.

This is the "CAN broadcast, received directly" path of
docs/triggered-stops.md, without the bridge. No message inspection is needed:
the stop is a broadcast, the Manta is one of its receivers.

What it gives:
- stop latency about 0.15 to 0.4 ms (doc estimate) and bounded, instead of
  1 to 3 ms with no upper bound through Linux; matters most for nozzle-contact
  probing and faster approaches
- the keepalive for the Manta's motors no longer crosses the host, so its
  timeout (PROPOSED 50 ms) could tighten
- fail-safe: a spurious frame can only stop an armed (group, seq); the host
  relay stays as the parallel path (all paths active, first wins) and for
  bookkeeping

Needs:
- H723 FDCAN driver (ksk-no9u)
- the CAN stop broadcast below the message protocol (blt-q5qq): single frame,
  high-priority identifier; a wire change
- a way to say it in the printer config: a device with a USB link that is also
  present on a CAN bus for group broadcasts only (vocabulary to design), and
  the arm logic knowing which motor devices hear the sensor's bus directly
- the reverse direction: a trigger on the Manta broadcast to the toolhead
- termination with three nodes on the bus (exactly two terminators; check the
  Manta's and the adapter's jumpers)
- hwtest beans: direct stop latency against the relayed one on the Trident
  (every triggered move already records it); keepalive loss with the host
  relay path cut

Before building, read the relay latency the Trident's triggered moves record:
it says how much this buys.

Related: ksk-pg52 (bridge; this bean does not need it), the timestamping idea
in its own bean.
