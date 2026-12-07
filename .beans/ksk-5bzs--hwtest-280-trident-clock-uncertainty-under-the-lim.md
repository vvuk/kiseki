---
# ksk-5bzs
title: 'hwtest 280: Trident: clock uncertainty under the limit on bigfoot with the dithered min-RTT model; enable accepted'
status: todo
type: task
priority: normal
created_at: 2026-12-06T18:58:42Z
updated_at: 2026-12-06T20:07:03Z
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
