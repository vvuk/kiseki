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
