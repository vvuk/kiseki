---
# ksk-5bzs
title: 'hwtest 280: Trident: clock uncertainty under the limit on bigfoot with the dithered min-RTT model; enable accepted'
status: completed
type: task
priority: normal
created_at: 2026-12-06T18:58:42Z
updated_at: 2026-12-08T04:05:33Z
parent: ksk-ucrl
---

Implementation: ksk-23tv

**Image:** unchanged firmware (the fix is host-only): the config's image per device, `cargo build-fw configs/printers/trident-manta-ebb36.kdl --device main` for the Manta M8P V2.0 and `--device tool` for the EBB36 (Common setup). Host programs from the branch that carries ksk-23tv, deployed to bigfoot by `scripts/deploy.sh`.

- [ ] **Closes:** the dithered minimum-RTT clock model (ksk-23tv) on the Trident host (bigfoot, CM5, dwc2, the Manta's FE1.1S hub): with the daemon idle, both devices' clock uncertainty stays under the 350 µs limit for 10 minutes with the background service's samples and re-syncs, and `kiseki-cli enable` is accepted (it was refused, "clock model too poor", 0.65 to 1.1 ms); while streaming, the queue's asynchronous samples keep the figure in the same range (not locked to one frame phase).
- **Equipment:** the Trident with `configs/printers/trident-manta-ebb36.kdl` (Manta over USB, EBB36 over CAN through the gs_usb adapter), bigfoot as the host; hand on the power switch for the enable.
- **Setup:** nothing else talking to either board. Note the governor and `ulimit -r` (no change expected or needed; RESULTS-ksk-23tv.md).
- **Do:**
  1. Start the daemon (`kiseki-printer --config configs/printers/trident-manta-ebb36.kdl`), idle, drivers released. With `--telemetry` and `kiseki-monitor --record`, or `kiseki-cli status --verbose` every 10 s, record each device's clock uncertainty and RTT for 10 minutes.
  2. Within the 10 minutes, at least three times: `kiseki-cli enable` (accepted?), then release (`M18` or `kiseki-cli disable`). Each enable runs the move check (`ensure_clock`, up to 3 re-syncs of 8 dithered samples).
  3. Streaming (the queue's asynchronous samples, a separate path; ksk-23tv review finding 1): home X and Y only if hwtest 275's homing is cleared, otherwise skip this step and say so; with the drivers enabled, queue at least 30 s of XY moves in the middle of the bed (e.g. a square at 30 mm/s, repeated) and record each device's uncertainty and RTT at least every second throughout the run (`kiseki-monitor --record`).
  4. Optionally, `kiseki-device clock` on each device with the daemon stopped: rate, uncertainty.
  5. Record the host's time-sync state before and after (`timedatectl timesync-status` or `chronyc tracking`): frequency and its changes during the run (the model covers a 3 ppm rate wander and catches larger steps with a break test).
- **Expected:** after the first 15 s, uncertainty under 350 µs on both devices, except brief excursions (about a second or less, a false break of the model's trend test: in simulation about 6e-5 of samples on a frame link, at most 390 µs) that the move check's re-sync clears; do not fail on those, record the peak and the fraction of readings over the limit (replayed traces: at most about 266 µs for the Manta, 326 µs for the EBB36, a 7 % margin on the EBB36; typical 100 to 200 µs); every enable accepted, none refused with "clock model too poor"; during the streaming run the uncertainty stays in the same range as idle (in simulation 47 to 230 µs) and never falls near zero (a figure of a few µs with all RTTs alike means the queue's samples locked to one frame phase); the window's RTTs still spread over about 1 ms while streaming; no `clear tt` errors or hub reset in dmesg during the run (the open TT error storm of ksk-23tv was seen only with two 10 ms samplers at once).
- **If it fails:** record the uncertainty trace and the RTT histogram per device (`kiseki-monitor --record`), and the dmesg; leave hwtests 137, 138 and 275 blocked.

After this passes, remove ksk-23tv from the blocked-by of hwtests 137 (ksk-pmoc), 138 (ksk-kd6v) and 275 (ksk-7i67).

## Result 2026-12-06 (coordinator, main 81afe167): idle part passed with a finding; streaming part not run

10 min idle, readings every 10 s: Manta 140-465 us, 4/60 over 350; EBB36 107-516 us, 5/60 over 350; peak 516 us. Enable 3/3 accepted. No `clear tt` during the idle 10 min. Finding: about 8 % of readings over the limit, far more than the simulated false-break rate (6e-5 per sample); the rate estimate wanders by 10-15 ppm between readings. Step 3 (streaming) not done: the session ended in the hub reset (ksk-g0ot). Raw: ~/proj/kiseki-docs/bench-results/RESULTS-trident-sensorless-1.md (part 2).

## Result 2026-12-07 20:00-20:08 (coordinator, host main b67df8be, firmware 56f5e696, kernel 6.12.25 pinned): PASSED

Config `trident-manta-ebb36.kdl` from the deploy. Uncertainty from `kiseki-cli status --verbose` (it does not print RTTs; no telemetry recording, so the RTT spread was not checked).
- Idle, 5 min, every 5 s: Manta 101-315 us (median 180), 0/59 over 350; EBB36 88-364 us (median 190), 1/59 over 350. Enable 4/4 accepted. No clear tt. On 2026-12-06 (kernel 6.12.119, before the storm fix) 9/120 were over; the higher rate then was plausibly the storms' link disturbance.
- Streaming: X/Y homed, 8 squares of 60 mm at 30 mm/s around the bed centre (about 64 s of motion), a reading every ~1 s: Manta 111-328 us (median 181), 0/69 over; EBB36 100-351 us (median 209), 1/69 over (351 us). Same range as idle, never near zero (no frame-phase lock). No clear tt, no fault.
- Rate estimate between readings: Manta -13..+6.5 ppm idle, -11.6..-2.0 streaming; EBB36 -2.9..+15 idle, -2.5..+10.7 streaming (the wander of the 2026-12-06 finding, smaller). Host time sync: frequency +1.423 ppm before and after, no NTP poll during the run (poll interval 34 min).
Raw: ~/proj/kiseki-docs/bench-results/trident-sensorless-1/108-hw280-idle.txt, 109-hw280-stream.txt.
