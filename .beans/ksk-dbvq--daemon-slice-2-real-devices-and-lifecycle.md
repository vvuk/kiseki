---
# ksk-dbvq
title: 'Daemon slice 2: real devices and lifecycle'
status: todo
type: feature
created_at: 2026-11-30T22:18:01Z
updated_at: 2026-11-30T22:18:01Z
parent: ksk-a7ay
---

docs/daemon-proposal.md section 9 slice 2 and 'Slice 1 as built'. Real link source (open_links_with) and the binary without --sim; bring-up retry in no-device (every 2 s); session.reconnect; config.reload and SIGHUP; signals by the CLI rule of 2026-11-27 (first signal in a job cancels it, else Machine::halt with motors kept enabled); real-time priority as the CLI; telemetry tap bound once and pointed at each new Machine (kiseki-machine/src/telemetry.rs); longest machine-lock hold counter in front of Machine::halt; estop latency measured on hardware (the 100 ms target is PROPOSED, the worst case OPEN); machine.abort, queue.clear, log.get; systemd unit example; hardware test entries (bring-up, estop latency, unplug and reconnect, daemon kill).
