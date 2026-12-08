---
# ksk-g0ot
title: 'bigfoot: dwc2 hub reset (clear tt error -71) when two full-speed devices are polled every 10 ms'
status: completed
type: bug
priority: critical
created_at: 2026-12-06T18:23:00Z
updated_at: 2026-12-08T01:15:25Z
---

ksk-23tv diagnosis: sampling the Manta (cdc_acm) and the CAN adapter (gs_usb) at once every 10 ms gave 822 'clear tt ... error -71' kernel messages in 7 s, then the FE1.1S hub reset and all three full-speed devices re-enumerated. 100 ms with both, one device down to 2 ms, and the idle daemon were clean. Unknown whether streaming to both devices at print rates triggers it: measure under a realistic two-device stream (a print in air) before trusting long prints on the Trident. Raw: ~/proj/kiseki-docs/bench-results/RESULTS-ksk-23tv.md

## Seen in normal use, 2026-12-06 (Trident session, main 81afe167)

At the start of a `home y` (daemon running, both links open, after 10 X stall/tune cycles with 10 ms SG reads): `clear tt 1 (1032) / (1051) / (9051) error -71` (bulk OUT CAN adapter ep 2; bulk OUT and IN Manta ep 1), `gs_usb: failed to xmit URB 0: -EPROTO`, hub reset, every device re-enumerated. The daemon faulted (tool stopped answering), the homing current restore failed (links gone), and the Manta never answered again until a power cycle (ksk-1kvk). The previous firmware stack ran this host and hub at high print speeds without it. A 120 s reproduction without the daemon (10 ms open/read/close loops on both devices) did not trigger it. Raised to critical: it would end a print the same way. Raw: ~/proj/kiseki-docs/bench-results/RESULTS-trident-sensorless-1.md (part 2).

## Second occurrence 2026-12-06 21:51 (coordinator, probe-rs logging)

During the 8th Y stall of a repeatability run (X 10 stalls and Y 7 before it fine): 8 s of `clear tt ... -71` (21:51:01-09) on EVERY full-speed device: 1032/9031 CAN adapter, 1051/9051/9052 Manta, **1042 the J-Link** (probe-rs: "USB transport error ... protocol violation" at the same instant), `gs_usb failed to xmit URB: -EPROTO`, then the hub reset at 21:51:09. The J-Link runs none of our protocol, so the failure is in the hub's TT / dwc2 for all full-speed devices; our traffic may still be the load. Both occurrences were during sensorless stall moves; 10 min idle daemon, 120 s of 10 ms polling and 20+ X stalls did not trigger it. The kernel logged `hwmon hwmon2: Undervoltage detected!` for the CM5 at boot (21:32:32): check the CM5/hub 5 V supply (the Manta's 5 V regulator) and noise at the stall (motor slamming into the end) before blaming traffic. probe-rs attach adds a third device's traffic on the TT. Raw: ~/proj/kiseki-docs/bench-results/RESULTS-trident-sensorless-1.md (part 3).

## 2026-12-07: 5 V ruled out (user)

The user checked the CM5 supply under heavy load (hwmon): stable; the boot `Undervoltage detected` is a brief inrush dip. Not the cause. The CM5's USB 2.0 port is dwc2 only (no xhci mode on the CM5, unlike the CM4), so the fix has to come from the traffic pattern. The Manta no longer goes deaf after a hub reset (ksk-1kvk, hwtest 296), but a reset still faults the machine mid-motion.

## Design pass 2026-12-07 (docs/usb-traffic-proposal.md, PROPOSED)

- Correction: the 120 s 'repro without the daemon' (part 3, file 38) was not 10 ms polling. One process per call (port open with DTR edge, identify, one read answered NoBus at once, close): about 28 calls/s on the Manta, a CAN discovery walk per call. It ruled out less than stated. ksk-23tv's storm (both boards at 100 exchanges/s, ports held open, no motion, no daemon) shows that traffic alone can do it.
- The clear-TT requests to the hub itself failed for 8 s: the hub's HS side stopped answering, so the fault is at hub level, whatever starts it. The 5 V check covered the CM5's supply, not the hub's own rail (HUB_3.3V on the Manta) at a stall.
- From the code: the stall cycle has request bursts no clean run had. Setup and restore retune run about 15-20 synchronous socket-line exchanges per motor back to back (about 400/s for 40-60 ms); clock re-sync is 8 exchanges about 2 ms apart; the triggered move is queued at the round trip. The tune sampler adds a steady 200 exchanges/s (TSTEP + SG_RESULT every 10 ms). Storm 1 began at the start of a homing (setup), storm 2 at a stall followed by the restore.
- Hypotheses ranked: H2 bursts on one device while another has steady traffic; H1 steady two-device concurrency through the single TT; H3 electrical at the stall; H4 dwc2 split handling under interrupt load; H5 device-side malformed IN.
- Measurement: hwtest 301 (ksk-noih), scripts/usb-capture.sh + scripts/usbmon-summary.py; experiments E0-E6 separate the hypotheses.
- Fix side: feature ksk-hfcm (slice 1 ksk-mhxp: host burst spreading and a lighter tune sampler; slice 2 coalescing without a wire change; 3 wire batching; 4 topology), gated on hwtest 301.

## 2026-12-07: hwtest 301 run 1, J-Link unplugged: no storm

About an hour of captured load (idle, both devices polled at once as in 23tv, 32 free tune moves, 40 homings, 29 tune stalls) gave no transaction error, no clear tt and no hub reset. Every earlier storm had the J-Link as a third full-speed device on the FE1.1S (and in run 2 probe-rs RTT polling it). Leading hypothesis now: the J-Link's traffic on the single TT (H6, not in the proposal). To confirm: repeat E1-both and E5 with the J-Link plugged and RTT attached. The user plans to move the J-Link to the development machine anyway. Details: ksk-noih.

## Resolved 2026-12-07 (user): the J-Link on the hub

The user judged the J-Link (a third full-speed device on the FE1.1S's single TT, polled by probe-rs) the cause, on hwtest 301 run 1; the reproduction with it plugged in is skipped for now. The J-Link moves off bigfoot (to the development machine). Kept open elsewhere: E6 (a print in air under capture) before real Trident prints (usb-traffic-proposal decision 8); the traffic slices (ksk-hfcm, ksk-mhxp) are not needed for this bug and stay as todo for later judgement.

## Reopened 2026-12-07 15:10: storm without the J-Link; the capture seems to suppress it

Main 56f5e696 (ksk-k5sd) on all three boards, J-Link unplugged, no capture: repeatability run (+80 into the end, -70 back), X 15 stalls clean, then at Y #11 (26th stall) 8 s of `clear tt 1 (...) error -71` (14:58:33.6-41.3; 1032, 1041, 9031, 9041 and 720 x 9042 = the Manta's bulk IN), `gs_usb failed to xmit URB: -EPROTO`, hub reset; both devices re-enumerated and the Manta answered (ksk-1kvk holds). The machine faulted mid-move. So the J-Link is not the cause (at most a contributor).

With `scripts/usb-capture.sh` running (usbmon, function tracer on dwc2 channel interrupts and hub TT paths, dwc2 debugfs `state` read once a second): this morning 69 stalls (hwtest 301 run 1) and now 3 x 30 = 90 stalls, no storm. 159 clean under capture versus storms after 10-18, 10-18 and 26 stalls without: the capture very likely changes the timing enough to hide it. Points at a timing race in the host's dwc2 split-transaction handling (proposal H4), not traffic volume. Side effect: after a hub reset, each read of dwc2 debugfs `state` logs `Mode Mismatch Interrupt: currently in Host mode` (several per read; none before a reset).

Next: find which part of the capture suppresses it (usbmon only; tracer only; neither), and look at dwc2 host-side settings on the CM5 kernel. Raw: ~/proj/kiseki-docs/bench-results/trident-sensorless-1/72-75, capture usbcap-20261207-145905 on bigfoot.

## 2026-12-07 15:10-15:17: the CAN adapter unplugged: 90 stalls clean

User's idea: the candleLight (gs_usb) may glitch and take the hub down. A Manta-only config (no `tool` device, no extruder, hotend or fans; Z endstop a placeholder on M6-STOP, Z not homed), the candleLight unplugged after a power cycle, no capture: 3 x 15 stalls per axis (+80/-70), 90 stalls, no clear tt, no hub reset. With the adapter plugged and no capture the storm came at the 26th stall (and at 10-18 before). Chance alone would give 90 clean stalls about 1 % of the time at that rate. Leading suspect now: the candleLight (or gs_usb on the host); a storm hits every device on the hub, so it looks like the Manta's. Stall positions in this run: X 70.00 or 70.39-70.43 (it alternates between runs), Y 70.80 with a few 70.6/71.0; no knocks (ksk-k5sd, user). Raw: ~/proj/kiseki-docs/bench-results/trident-sensorless-1/77-manta-only-rep.txt.

Note: a config copied to bigfoot just before a power cycle came back all zeros (not flushed): `sync` after copying files to the printer host.

## 2026-12-07 15:19-15:24: adapter plugged back in: storm at the 58th stall

Same run, full config (Manta + toolhead 0 over the candleLight), no capture: X 15, Y 15, X 15 clean, then during the return move of Y #13 (after the 58th stall) 8 s of `clear tt 1 (...) error -71` (15:23:34.97-42.52; Manta dev 3: 1031, 9031, 720 x 9032 = its bulk IN; candleLight dev 4: 1042, 9041), `gs_usb failed to xmit URB 0: -EPROTO`, hub reset, both re-enumerated, machine faulted. Not at a stall but in the move after one.

Tally without capture: adapter plugged: storms after 10-18, 10-18, 26 and 58 stalls; unplugged: 90 stalls clean. Under capture with the adapter: 159 clean. The candleLight on the hub is necessary for the storm (as far as these runs show); the capture's timing change hides it. Raw: ~/proj/kiseki-docs/bench-results/trident-sensorless-1/79-can-back-rep.txt.

## 2026-12-07 15:25-15:32: adapter plugged in and up, no CAN traffic: 90 stalls clean

Manta-only config, candleLight plugged in with can0 up, toolheads powered but no session (can0 rx: 0 frames in 418 s), no capture: 90 stalls, no clear tt. Tally without capture: Manta + toolhead session over the candleLight: storms after 26 and 58 stalls (and 10-18 twice before); Manta alone, adapter unplugged: 90 clean; Manta alone, adapter idle on the hub: 90 clean. The storm needs our CAN traffic through the candleLight, not just the adapter on the hub. The previous firmware stack ran a toolhead over this adapter and hub without storms, so the difference is in what our CAN traffic makes the adapter and gs_usb do (frame rate, bursts, the adapter's IN endpoint, TX echo handling). Next: usbmon on the candleLight's endpoints only (no function tracer, which seems to hide the storm) during the stall run, to see its traffic at the first error; compare our CAN frame rate and burst shape with what a toolhead needs. Raw: ~/proj/kiseki-docs/bench-results/trident-sensorless-1/81-manta-only-can-up-rep.txt.

## 2026-12-07 15:33-15:39: usbmon-only capture of a storm; the storm needs motion AND CAN traffic

1. Full config, usbmon text only (no function tracer, no debugfs reads): storm at X #15 (15:35:07.10), 0 events lost. The first failure is the Manta's 8-byte bulk OUT (wValue 0x1061) 0.14 ms after submission; from then on the kernel's CLEAR_TT_BUFFER control requests to the hub itself (high speed) also fail -71 for 8 s until the hub reset: the whole hub stops answering, not only its TT. Traffic before it is the normal mix with no burst; a 20 ms quiet gap precedes it, but 547 gaps >= 8 ms occur in the capture, so the gap is not a marker. Capture: ~/proj/kiseki-docs/bench-results/g0ot-usb-2/.
2. Manta-only config (toolhead unconfigured: extruder driver and fans off) plus a `kiseki-device --can can0 clock` loop (about 400 CAN frames/s): storm 1 s after homing X and Y (15:37:32), about 11 s of traffic. Both devices came back.
3. No motion, daemon stopped, Manta and CAN clock loops at once (E1-both) without capture: 61 s clean.

| no capture | motion | CAN traffic | result |
|---|---|---|---|
| E1-both | no | heavy | clean 61 s |
| Manta only, adapter unplugged | 90 stalls | none | clean |
| Manta only, adapter idle on the hub | 90 stalls | none | clean |
| full config | stalls | daemon (light) | storms after 10-18, 10-18, 26, 58, 15 stalls |
| Manta only + CAN loop | 2 homings | heavy | storm within seconds |

The toolhead's energised state is not needed. Motion on the Manta plus traffic through the candleLight is. Candidates: electrical (motor activity coupling into the candleLight's USB through the CAN wiring/ground, harmless while the adapter is idle) or a host/hub interaction specific to motion-time Manta traffic plus CAN traffic. Against pure noise: the previous stack ran the Manta over USB and both toolheads over can0 on this hub without storms (user; the old config confirms the topology).

## 2026-12-07 15:42-15:44: newer candleLight firmware (user flashed it): still storms

Same test as the one that stormed within seconds (Manta-only config, `kiseki-device --can can0 clock` loop, about 520 CAN frames/s, homing then the stall runs, no capture). Storm at 15:44:15 during Y #3 (about 18 stalls, 90 s of CAN traffic; before: about 11 s), hub reset 15:44:22, both devices back. One run each, so the later onset may be chance. The adapter firmware update does not fix it. Raw: ~/proj/kiseki-docs/bench-results/trident-sensorless-1/88-newcandle-cantraffic-rep.txt.

## 2026-12-07 15:48-15:50: new, shorter USB cable on the adapter: still storms

The user replaced the adapter's USB cable (the old one long and coiled under the Manta) with a shorter one routed away from everything. Same test (Manta-only, CAN clock loop about 520 frames/s, homing, stall runs, no capture): storm during Y #6 (about 21 stalls, 103 s). The cable and its routing are not the cause. Storm points so far: X #15, Y #11, Y return #13, Y #3, Y #6, and once right after homing. Raw: ~/proj/kiseki-docs/bench-results/trident-sensorless-1/90-newcable-rep1.txt.

## 2026-12-07 15:51-15:57: plain moves (no homing switch, no stall) with CAN traffic: storms too

Manta-only config, X/Y homed before the CAN loop started, then G0 moves across the bed at 150 mm/s in SpreadCycle at run current (9 moves + M400 per batch), with the `kiseki-device --can` clock loop (about 540 CAN frames/s): storm during batch 27 at 15:57:14, after 320 s (with stall runs: 90-103 s). The homing current switch, StealthChop and the stall impact are not needed; motion plus traffic through the candleLight is. Not the J-Link, the adapter's firmware, nor its cable and routing. Raw: ~/proj/kiseki-docs/bench-results/trident-sensorless-1/92-freemoves-cantraffic.txt.

## 2026-12-07 16:14-16:17: adapter GND wired to common ground: still storms

The user wired the UCAN's CAN-side GND to the common (24 V negative) ground the toolheads use; before, the adapter's only ground was through USB. Termination checked correct. Same test (Manta-only, CAN clock loop, homing, stall runs, no capture), after a power cycle: storm at 16:17:23 during the return move of X #8 in the second run (about 38 stalls, about 3 min). The missing CAN ground was not the cause (the wire stays). Raw: ~/proj/kiseki-docs/bench-results/trident-sensorless-1/94-gnd-rep1.txt.

## 2026-12-07 16:18-16:28: no motion, 10 min of both devices polled: storms

Daemon stopped, motors off, `kiseki-device clock` loops on the Manta (USB) and the toolhead (CAN) at once for 600 s, no capture (adapter ground wired): one storm at 16:24:11 (5 min 40 s in), hub reset 16:24:18, both devices back; the failed runs (605 Manta, 720 CAN) are those during and after the storm's 8 s plus re-enumeration. Motion is not needed: it only shortens the time to a storm. The earlier 61 s E1-both runs were too short (this one took 340 s). So the trigger is traffic on both full-speed devices behind the hub's single TT; the mean time to a storm falls with more traffic and with motion (which adds Manta traffic). Back to the proposal's H1/H4 (dwc2 split handling under two-device load) and the traffic changes (ksk-hfcm). The previous stack ran the same topology without storms, so its traffic pattern (rates, transfer sizes, polling of the IN endpoints) is the thing to compare against. Raw: ~/proj/kiseki-docs/bench-results/trident-sensorless-1/95-nomotion-10min.txt.

## 2026-12-07: kernel history on bigfoot (apt history)

6.12.20 from 2025-04-12 (the previous stack's era); 6.12.119 installed 2026-12-05 (every storm until today's afternoon); `apt full-upgrade` 2026-12-07 14:39 installed 6.18.65, running since the 15:06 power cycle (every storm after that). 6.12.20 is no longer installed. Storms on both 6.12.119 and 6.18.65; the user recalls at least one storm with the previous stack on its kernel, so a kernel regression alone is unlikely. Next (user): put the previous stack back on and load both devices for comparison.

## 2026-12-07 16:49-16:59: kernel 6.12.25: the 10-minute no-motion test is clean

The user installed linux-image-6.12.25+rpt-rpi-2712 (close to the previous stack's 6.12.20); booted via `kernel=kernel-6.12.25.img` and `initramfs initramfs-6.12.25 followkernel` in config.txt's [cm5] section (backup config.txt.bak-20261207). Still dwc2 (the bus number is 5 now, probe order only). Same test that stormed after 340 s on 6.18.65: Manta and CAN clock loops at once for 600 s, no motion, no capture: 1884 + 1167 runs, 0 failed, no clear tt. One run: points at a dwc2/hub regression between 6.12.25 and 6.12.119 (storms on 6.12.119 and 6.18.65), not yet proven. Next: the motion tests that stormed fastest (Manta-only + CAN loop + stall runs; full config stall runs). Raw: ~/proj/kiseki-docs/bench-results/trident-sensorless-1/96-nomotion-10min-6.12.25.txt.

## Resolved 2026-12-07 17:15: host kernel regression; bigfoot pinned to 6.12.25

On 6.12.25, all three tests that stormed on 6.12.119/6.18.65 are clean, no capture:
- 10 min of two-device polling without motion (stormed at 340 s on 6.18.65): 3051 runs, 0 failed.
- Manta-only + CAN clock loop (about 540 frames/s) + 90 stalls, 418 s (stormed in 11 s to 3 min): 0 failed, no clear tt.
- Full config (toolhead session over the candleLight) + 90 stalls (stormed after 15-58 stalls): no clear tt.

Cause: a regression in the host's dwc2/hub split-transaction handling between 6.12.25 and 6.12.119 (the previous stack ran 6.12.20). Our traffic only sets the rate. The J-Link, the adapter's firmware, cable and ground were coincidental (each change landed on runs that stormed anyway); the adapter's ground wire stays, as correct wiring.

Pin: config.txt [cm5] `kernel=kernel-6.12.25.img` + `initramfs initramfs-6.12.25 followkernel` (copies in /boot/firmware, untouched by kernel package updates; backup config.txt.bak-20261207); linux-image-6.12.25+rpt-rpi-2712 is marked manually installed, so autoremove keeps its modules. Later kernels keep installing but do not boot. Follow-up: ksk bean for bisecting and reporting upstream. The traffic slices (ksk-hfcm) are not needed for this bug. Raw: ~/proj/kiseki-docs/bench-results/trident-sensorless-1/96, 98, 100.
