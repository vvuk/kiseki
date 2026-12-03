---
# ksk-iu3z
title: "hwtest 249: Probe unplugged mid continuous move (ksk-k3gr) (needs the user)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-jnvq
---

Hardware test 249 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 249" or "#249" mean this bean).

Implementation: ksk-k3gr

- **Energised:** X, Y, Z.
- [ ] **Closes:** ksk-k3gr: the motor device stops Z when the probe
  device is lost during the far move (simulated:
  `probe_device_lost_mid_far_move_stops_the_motor_device`, Z stopped
  0.22 mm after the cut at 5 mm/s).
- **Config:** as 248.
- **Do:** Z unhomed at about 100 mm (as 248), `home z`; while Z is
  moving down above 50 mm, pull the Eddy USB's USB cable. Then, separately
  (a second run, after `recover` and reconnecting), unplug the coil's
  cable at the coil board end during the far move if the coil board has
  a connector (the chip keeps answering? report what it does).
- **Expected:** USB pulled: Z stops within about 50 ms of the cut (the
  mainboard's relay keepalive), the machine faults naming the lost
  device or `KeepaliveLost`; Z stays energised. Coil unplugged: if the
  chip reports errors or stops sampling, the device stops Z
  (`EddyProbeError`/`EddyProbeStale`) and the machine faults; if it keeps
  reading "far", Z is NOT stopped by distance (accepted trade-off): stop
  it by hand before the bed and report it.
