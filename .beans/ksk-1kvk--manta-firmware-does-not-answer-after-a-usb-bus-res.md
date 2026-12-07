---
# ksk-1kvk
title: Manta firmware does not answer after a USB bus reset (re-enumerates, then silent; fault LED)
status: completed
type: bug
priority: high
created_at: 2026-12-07T05:43:51Z
updated_at: 2026-12-07T06:20:14Z
---

Trident 2026-12-06: after the dwc2 hub reset (ksk-g0ot) the Manta re-enumerated (by-id node back, descriptors served) but never answered identify for 3+ minutes; status LED fast flash (fault). Only a power cycle recovered it, so the motors could not be released from the host. A bus reset must bring the link back (or leave the board safe and answering). Capture the RTT log over the J-Link (SWD works now: probe-rs attach --chip STM32H723ZETx <elf>, no reset) during a reproduction. Raw: ~/proj/kiseki-docs/bench-results/RESULTS-trident-sensorless-1.md (part 2).

## Reproduced 2026-12-06 21:51 with RTT (coordinator)

RTT (probe-rs over the J-Link, re-attached without reset after the hub reset): `1070.07 USB disconnected`, `1071.82 USB configured`, then the status lines read show `usb-handle 0` while the host's `identify` times out (correction in the fix round: `usb-handle` is the longest link-lock hold of the 10 s window, not a count, and a host port open after the re-enumeration records one through `new_session`; so 0 holds for idle windows only, and the lines read were probably those: RTT was re-attached with 50 lines dropped); motion tick, thermal, socket-bus chores keep running. Lead (unconfirmed): `rx_loop` (fw/kiseki-fw-stm32/src/usb_link.rs) waits for `motion::link_ready(UsbHandle)` before handling a request; both times the reset hit while a socket-line driver job was in flight (the homing current restore; `timeout waiting for kiseki/driver/reg`). `new_session` cancels the driver job; if the "previous request answered" state is not cleared with it, the loop spins on `link_ready` forever. Check that, and that a session end with an in-flight socket (DMA, ksk-exc3) job always leaves the link ready. SWD works for state reads (`probe-rs attach`, no reset). Raw: ~/proj/kiseki-docs/bench-results/RESULTS-trident-sensorless-1.md (part 3).


## Summary of Changes

Root cause: the USB driver, not the link logic. Confirmed on hardware 2026-12-06 (unfixed image, 6th `usbreset` port reset during `driver read` traffic, OTG_HS registers read over SWD without reset; RESULTS-trident-sensorless-1.md part 4): DIEPCTL2 = 0x808A8040 (EPENA = 1, EPDIS = 0, NAKSTS = 1, USBAEP = 1, bulk, TXFNUM 2, MPSIZ 64); DIEPTSIZ2 = 0x20080000 (PKTCNT 1, XFRSIZ 0: the zero-length packet that ends a `write_frame` of a multiple of 64 bytes); DIEPINT2 = 0x20D0 (NAK, TXFE, INEPNE: the NAK is effective, ITTXFE: the host is polling); DOEPCTL1 = 0x00088040 (bulk OUT not armed: `rx_loop` waits for transmit room). The endpoint is armed with NAK set and can never complete. embassy-usb-synopsys-otg 0.3.3 rewrites DIEPCTLx on a bus reset without EPDIS. An IN transfer the reset interrupts therefore keeps EPENA set: only the core clears it, on transfer complete or on disable (RM0468 Rev 3 p. 2730; the RM wants each IN endpoint disabled after a reset, p. 2807-2808). The driver's `write` waits for EPENA = 0 before every packet, so after the re-enumeration `tx_loop` waits forever. Requests are still taken until the transmit channel is full, then `rx_loop` waits for room forever, and nothing is ever answered. (Correction: the `clear tt` errors of the two hub resets do not show a transfer in flight. Linux encodes every non-control pipe as "bulk" in the clear-TT request; 0x9051 is the CDC notification endpoint 0x81, the data IN is EP 2 (0x9052, run 2 only), and a clear-TT on an IN pipe shows only that the host was polling. The evidence of an in-flight IN is the daemon's `driver/reg` reply timeout and the register read above.) Upstream embassy main now aborts such transfers in `configure_endpoints` ("EPENA stays set ... through each subsequent reset. The endpoint then does not operate again"); no release has the fix for embassy-stm32 0.6.

The `link_ready` lead is refuted: `LinkCtx::ready` depends only on forwarded commands and ring replies, not on the driver job. `cancel_driver_job` empties the slot, and a late finish of a cancelled job is a no-op. (The `usb-handle 0` figures do not refute it: they are idle windows, see the correction above.)

Fix:
- `kiseki_fw_support::otg_in_abort` (no_std, host-tested through an `OtgIn` register trait): the RM's IN endpoint disable (SNAK, INEPNE, EPDIS, EPENA = 0, flags cleared, AHBIDL, FIFO flush). It runs on every IN endpoint that still has EPENA set, EP 0 included (fix round, review finding 3: a control status packet the reset interrupted would block every later control transfer). Register writes and the flush run in critical sections (fix round, finding 4: the driver's interrupt handler writes GRSTCTL on a SETUP); the flush and its waits are bounded at `FLUSH_SPIN` (32 polls per wait, under 17 us masked per stopped endpoint, once per bus reset); the NAK and disable waits run with interrupts enabled, bounded at `SPIN_LIMIT` (20 000 polls, about 0.5-5 ms if one runs out, thread mode). Endpoints still enabled or with a late flush are reported.
- `chip::usb_bus_reset` on the H7 (OTG_HS registers, a warning line names the endpoints); a documented no-op on the G0, whose FS core clears CHEPnR on a reset in hardware (RM0444 Rev 6 p. 1280).
- `usb_link::BusReset`: an `embassy_usb::Handler` whose `reset()` calls it. It runs after the driver reconfigured the endpoints and before SetConfiguration.
- `usb_link::line_changed` logs a DTR session change at info, so a capture shows whether a host's port open reached the device.
- `tx_loop` polls the session end before the write, so a datagram of an ended session puts no packet on the new session's bus.
- Device safety is unchanged: `new_session` still stops the old motion, and the host-loss timer releases the motors.

Other links: the CAN path has the same session end through fw-core, and its transmit has a timeout and a cancel, so it cannot wedge this way. The RP2040 driver rewrites the IN buffer control on SetConfiguration, so it is not affected.

Tests: fw-support `otg_in_abort::tests` (9). They model the driver's reset: without the abort, the next write never starts; with it, it does. They also check the captured register state, the RM order, EP 0 stopped like the others, idle endpoints left alone, every write and the flush masked and the slow waits not (masked polls bounded by `FLUSH_SPIN`), a hung flush reported, a NAK flag the handler cleared, and bounded waits on a core that never disables. The model encodes the claimed core behaviour; the bit mapping of `OtgHsIn` was checked by hand against RM p. 2730-2731 and the captured registers. fw-core `tests_driver::a_session_end_during_a_socket_job_leaves_the_link_answering` is a regression guard for the lead; it passes without the fix.

Docs: `docs/protocol.md` (the transmit-queue section, with the residual: a reset during a control request mid-transfer on EP 0 is seen only after it ends).
Deferred: ksk-vcxh (stale OUT packet across a reset); ksk-uhx1 (upgrade to an embassy release with the upstream fix, remove the stopgap).
Hardware: hwtest 296 (ksk-glyz).
