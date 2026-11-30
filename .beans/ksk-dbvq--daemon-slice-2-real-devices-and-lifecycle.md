---
# ksk-dbvq
title: 'Daemon slice 2: real devices and lifecycle'
status: todo
type: feature
priority: normal
created_at: 2026-11-30T22:18:01Z
updated_at: 2026-11-30T23:04:22Z
parent: ksk-a7ay
---

docs/daemon-proposal.md section 9 slice 2 and 'Slice 1 as built'. Real link source (open_links_with) and the binary without --sim; bring-up retry in no-device (every 2 s); session.reconnect; config.reload and SIGHUP; signals by the CLI rule of 2026-11-27 (first signal in a job cancels it, else Machine::halt with motors kept enabled); real-time priority as the CLI; telemetry tap bound once and pointed at each new Machine (kiseki-machine/src/telemetry.rs); longest machine-lock hold counter in front of Machine::halt; estop latency measured on hardware (the 100 ms target is PROPOSED, the worst case OPEN); machine.abort, queue.clear, log.get; systemd unit example; hardware test entries (bring-up, estop latency, unplug and reconnect, daemon kill).

From the slice 1 fix round (2026-11-30): files.list reads the directory on the intake thread in front of an estop (move it off that thread or bound it); an estop during machine.recover waits for the recover (make the recover's device waits end on the abort flag, or measure and document the bound with real links); Machine::start still reports and clears faults latched on the devices at bring-up (state the rule under decision 6 for real devices); automated tests for SIGINT/SIGTERM and for kiseki-cli --daemon against a daemon; join server threads at shutdown; decide whether a stop that leaves the reason 'aborted' (it interrupted enable or a recover's alignment move) should show the stop's reason instead.
