# Handoff: ksk-g0ot design pass (USB traffic on the single-TT hub)

Designer, 2026-12-07. Workspace `g0ot-design`, bookmark `g0ot-design`
(change vmkyytyk; docs, scripts and beans only, no
implementation code). Proposal: `docs/usb-traffic-proposal.md` (PROPOSED).

Beans: ksk-g0ot (bug, updated: design summary, correction of the "120 s
of 10 ms polling" claim, blocked by hwtest 301); hwtest 301 ksk-noih (the
measurement, under ksk-ucrl); feature ksk-hfcm (traffic shaping, under
ksk-ppoi, blocked by ksk-noih); slice 1 ksk-mhxp (child of ksk-hfcm).

Scripts: `scripts/usb-capture.sh` (start / mark / stop on the host; needs
sudo; loads usbmon; leaves nothing running after `stop`, which lists
leftovers) and `scripts/usbmon-summary.py` (stdlib; tested on a synthetic
capture only, never on a real one).

bigfoot inspection (read-only, 2026-12-07): kernel 6.12.119+rpt-rpi-2712;
usbmon is a module (not loaded); dwc2 built in, debugfs at
`/sys/kernel/debug/usb/1000480000.usb/` (8 host channels, buffer DMA);
no dynamic debug; function tracer and kprobe events available; sudo -n
works; hub 1a40:0101 single TT; endpoint table in the proposal. No daemon
was running; nothing was changed on the host.

Not done: nothing measured on hardware; the scripts never ran on bigfoot;
the FE1.1S datasheet is not on file; whether the Manta routes another CM5
USB port is open.

## Hypotheses, ranked

| # | hypothesis | for | against | the experiment that separates it |
|---|---|---|---|---|
| H2 | Back-to-back request bursts on one FS device, while another FS device has steady traffic, overrun the hub's single TT or dwc2's split handling | both storms began in a burst region; no clean run had bursts | not observed directly; nothing is captured at the transaction level | E3 storms without a stall; the usbmon timeline before the first error shows a burst (>= 3 Manta completions in a 1 ms frame, or > 20 in 10 ms) |
| H1 | Steady traffic on two FS devices at once through the single TT | 23tv: two devices at 100/s each stormed in under 1 s with no motion; one device alone, up to 500/s, never did | the idle daemon (10/s per device) and run 38 (about 28 cycles/s) were clean: needs rate and concurrency together | E1 (concurrent loops) storms, E1b (each alone) clean |
| H3 | Electrical: the stall disturbs the hub (its 3.3 V rail, ground, the D+/D- pair to the CM socket on the same PCB) | only stall moves stormed with the daemon; every FS device and the HS hub failed at once; the 5 V check was not of the hub rail at the stall | 23tv stormed without any motion | E4 (plain homing: stalls, light traffic) storms while E3 (no stall, full traffic) is clean; the usbmon timeline shows quiet traffic at the error; a scope on `HUB_3.3V` at a stall (bench) |
| H4 | Host side: dwc2 (8 host channels, buffer DMA, split phases handled in its interrupt, no FIQ) misses split timing under interrupt load; the daemon's wait loop polls every 0.5 ms without RT priority | dwc2 is known to be weak on splits through a TT (general knowledge, not measured here) | load average 0.00-0.03; an interrupt preempts user threads | dwc2 interrupt rate (`/proc/interrupts`), NAK/NYET/frame-overrun counts per second from the tracer, rising before the first error |
| H5 | Device side: the Manta sends a malformed IN packet under motion load (the OTG core's TX FIFO, the motion interrupt) | run 2's errors were mostly on 9052 (Manta data IN) | run 1 began on the CAN adapter's OUT; whether the OTG core can start an IN packet before it is whole in the FIFO depends on its threshold setting (not checked) | the first error in usbmon is on the Manta's bulk IN while nothing else is in flight; xacterr only on its channel |

H1 and H2 are both "our traffic". Slice 1 below acts on both and costs
little. H3 needs a hardware remedy, not ours. H4 and H5 are mechanisms the
capture can show inside H1/H2.

Not candidates: the CDC notification endpoint is polled every 255 ms
whatever runs (constant, also at idle), and DTR churn does not occur
under the daemon. The capture still counts both, to confirm.


## Staged build plan

| slice | what | crates | size | gate |
|---|---|---|---|---|
| 0 | measurement (hwtest 301) with `scripts/usb-capture.sh` and `scripts/usbmon-summary.py` (in this commit) | none | done (scripts) | run by the coordinator with the user |
| 1 | C1 + C2, sim traffic budgets | kiseki-host, kiseki-machine, test support in kiseki-sim | about 250 lines with tests | slice 0 points at traffic (E1 or E3 storms) |
| 2 | C3 (packer, padded end instead of ZLP, gathered host writes); ksk-vcxh first | fw/kiseki-fw-stm32, fw/kiseki-fw-support, kiseki-link, kiseki-host relay writer | about 200 lines with tests | slice 0 shows multi-transfer bursts or ZLPs; or ahead of the first Trident print |
| 3 | C4 (wire batching) | kiseki-proto, kiseki-fw-core, firmware, kiseki-host, kiseki-sim | medium | user decision, after slices 1-2 are measured |
| 4 | C5 (topology) | depends on the option | small to large | user decision, if H1 is confirmed and slices 1-2 are not enough |

After each slice: a hwtest re-running E3 and E5 (and E6) with the capture.
The comparison is the storm count and the per-phase rates.


## Decisions needed from the user

1. **Reproduce on purpose (E1-both)?** Options: (a) yes, with the daemon
   stopped and motors released, accepting one or more hub resets; (b) no,
   only the motion runs. Recommendation: (a). It is the fastest way to tell
   H1 from the rest, and 23tv did it once without harm. The Manta now comes
   back after a reset (hwtest 296).
2. **J-Link off the hub for the capture and for printing?** (a) unplugged
   unless debugging; (b) left in. Recommendation: (a). It is a third FS
   device on the single TT, and RTT polling is continuous.
3. **When to build slice 1 (host pacing and a lighter tune sampler)?** (a)
   after slice 0; (b) now, in parallel. Recommendation: (a). The pacing
   rate and the budgets should come from measured numbers, and one capture
   session is enough to get them.
4. **Slice 2 (coalescing, ZLP pad; no wire change)?** (a) build it after
   slice 1 if the capture shows multi-transfer bursts; (b) build it before
   the first Trident print regardless; (c) not now. Recommendation: (b). A
   print streams to both devices and is the heaviest two-device load; C3 is
   cheap and changes no wire type.
5. **Wire batching (C4: multi-register reads, segment batches, device-side
   SG sampling)?** (a) defer until slices 1-2 are measured; (b) plan it now.
   Recommendation: (a). It costs a schema change and every image, for a gain
   slices 1-2 may already give.
6. **Topology (C5) if H1 is confirmed and slices 1-2 are not enough:** (a)
   another host port, if the board has one; (b) a USB-CAN gateway in the
   Manta firmware; (c) SPI CAN on the CM5; (d) accept the risk. Recommendation:
   decide after slice 0 and the board check. (a) costs nothing if it
   exists; (b) is a large feature that reverses ksk-zpqc's "no bridging".
7. **If the capture points at H3 (electrical): a scope session** on the
   hub's 3.3 V and 5 V at a stall (bench agent, the user's scope). Options:
   (a) yes, when E4 storms with E3 clean; (b) no. Recommendation: (a).
   Traffic changes cannot fix a supply or ground problem.
8. **Trident printing before this is closed?** (a) no real print until E6
   (a print in air under capture) runs clean; (b) print and watch.
   Recommendation: (a). A storm ends a print the same way, and E6 is short.
