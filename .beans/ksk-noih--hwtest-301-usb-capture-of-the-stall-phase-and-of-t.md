---
# ksk-noih
title: 'hwtest 301: USB capture of the stall phase and of traffic-only reproducers on bigfoot (ksk-g0ot)'
status: todo
type: task
priority: critical
created_at: 2026-12-07T18:17:56Z
updated_at: 2026-12-07T18:17:56Z
parent: ksk-ucrl
---

Closes nothing by itself: the measurement that decides the fix for ksk-g0ot (docs/usb-traffic-proposal.md "Measurement procedure").

Equipment: Trident, Manta M8P V2.0 on bigfoot behind the on-board FE1.1S hub, candleLight + EBB36 on can0. J-Link unplugged (or probe-rs detached). User present for the motion phases and to consent to E1-both (expected hub reset).

Setup: `scp scripts/usb-capture.sh bigfoot:kiseki/`; `ssh bigfoot 'bash ~/kiseki/usb-capture.sh start'` (loads usbmon, records usbmon 1u, dmesg, the function tracer on dwc2 channel interrupts and the hub's TT/reset paths, /proc/interrupts and dwc2 `state` once a second). `mark <phase>` before each phase, `stop` at the end (it lists anything left running: must be empty).

Do (mark each): E0-idle (daemon idle, 5 min); E1b-manta and E1b-can (one device alone, 120 runs of `kiseki-device ... clock`, daemon stopped); E1-both (both loops at once); E3-tune-free (30 STALLGUARD_TUNE moves ending in free space, homed); E4-home (20 x home x and home y); E5-tune-end (chained tune moves into the end, up to 30 stalls); E6-print-air optional. On a storm: identify both boards, recover, next phase.

Analyse: `python3 -I scripts/usbmon-summary.py <run>/usbmon.txt --marks <run>/marks.txt --ftrace <run>/ftrace.txt --names 5=manta,3=can,4=jlink,2=hub --cdc 5 --gs 3` (device numbers from devices.txt). Raw to ~/proj/kiseki-docs/bench-results/g0ot-usb-1/.

Expected / record: per phase and endpoint the transfer rates, sizes, ZLPs, densest 10 ms, two-device 1 ms frames; whether E1-both, E3, E4, E5 storm; for each storm the 300 ms timeline before the first error and the tracer counts (nak/nyet/xacterr/frmovrun) before it. Read it with the table "Reading the result" in the proposal (H1 concurrency, H2 bursts, H3 electrical, H4 dwc2 load, H5 device).

Implementation: ksk-g0ot (diagnosis; the analysis script is checked on synthetic data only).

## Run 1, 2026-12-07 10:28-11:00 (coordinator, main 8ad30bfc images, J-Link unplugged): nothing reproduced

Capture over the whole run (usbmon 544k events, 2861 lost by the text reader; ftrace about 2000-2700 dwc2 ack/s, 2000-2350 nak/s, 550-2300 nyet/s per phase; **no xacterr, no frmovrun, no clear tt, no hub reset in any phase**).

| phase | load | result |
|---|---|---|
| E0-idle 312 s | Manta 14/s, CAN IN 53/s | clean |
| E1b-manta / E1b-can | 120 clock runs each: Manta IN 202/s; CAN IN 535/s | clean, 0 failed runs |
| E1-both 67 s | both loops at once: Manta IN 122/s, CAN IN 490/s, 6.2 % of 1 ms frames with both | clean, 0 failed runs (23tv's storm recipe) |
| E3-tune-free 66 s | 32 STALLGUARD_TUNE moves (X and Y, -40/+35 from the end, no stall): Manta 155/s each way | clean |
| E4-home 172 s | 40 homings (20 x, 20 y): 40 stalls | clean |
| E5-tune-end 183 s | 30 tune moves into the end (+80/-70), 29 stalls: Manta 157/s, up to 19 IN completions in 10 ms | clean |

Only errors: -32 on the Manta's CDC notification endpoint at each port close (normal). E5 X stalls at 70.80 mm every time (one 71.13 first); Y: #1 ran its full 80 mm (start position or a missed stall: open), #2-#7 70.99-72.74, then 70.80.

Reading: H1 (two devices) and H2 (our bursts) did not reproduce with the J-Link off the hub. All three earlier storms had the J-Link on the hub (23tv: all three FS devices re-enumerated; g0ot run 2: probe-rs RTT polling it, transport error at the same instant). Next: A/B with the J-Link plugged and RTT attached, same E1-both and E5. Raw: ~/proj/kiseki-docs/bench-results/g0ot-usb-1/ (capture usbcap-20261207-102803, summary-full.txt) and RESULTS-trident-sensorless-1.md part 6.

Run 1 settles ksk-g0ot (user 2026-12-07: the J-Link was the cause; the J-Link-plugged A/B is skipped). Still to do here: E6, a print in air under capture, before the first real Trident print.
