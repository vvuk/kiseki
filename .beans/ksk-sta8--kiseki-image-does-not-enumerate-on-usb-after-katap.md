---
# ksk-sta8
title: Kiseki image does not enumerate on USB after Katapult flash (SKR Mini E3 V3.0)
status: completed
type: bug
priority: normal
created_at: 2026-11-28T22:20:45Z
updated_at: 2026-12-02T12:00:00Z
---

Hardware test 17, 2026-11-28, firmware from main e560642 (default katapult build, IWDG off).

Command: python3 ~/proj/katapult/scripts/flashtool.py -d /dev/serial/by-id/usb-katapult_stm32g0b1xx_4500170009504B5735313920-if00 -f fw/target/thumbv6m-none-eabi/release/kiseki-fw-stm32.bin (106664 B, objcopy of the release ELF).

Observed: flash reported done; kernel log shows only 'usb 7-1: USB disconnect' for Katapult, then nothing: no new device, no descriptor read errors (pull-up never asserted). No output active that should not be. LED not visible (board enclosed).

Checked: ELF loads at 0x08002000, vector table SP 0x20023ff8 (RAM minus 8-byte BOOTREQ), reset 0x080020c1: layout is right.

Hypotheses: (a) panic/hang before USB init (clocks, pin init, post-init checks); (b) HSI48/CRS or USB peripheral bring-up failing; (c) state left by Katapult's jump (if it jumps instead of resetting).

Next: SWD attach, read defmt log / PC.

- [ ] Attach SWD, get boot log or halt PC
- [ ] Diagnose
- [ ] Fix and re-run test 17

## SWD findings (J-Link, 2026-11-28, cold power-on)

- Status LED solid on. `probe-rs verify` of the ELF: successful (flash is right).
- defmt RTT buffer (read raw, decoded with defmt-print) ends after the
  `motors [X, Y, Z, E] ... max 25 steps/tick` line (main.rs:181). Nothing after:
  no USB lines. Reset cause flags power+pin+software.
- Thread mode is frozen: in every halt over minutes the interrupted thread
  frame is identical: `__aeabi_memcpy` called from
  `embassy_usb::descriptor::DescriptorWriter::write` <- `iad` <-
  `CdcAcmClass::new` (usb_link.rs:66), gdb shows count=536884449 (may be
  an optimised-out artefact).
- `status::SUPERVISOR_BEAT` = 0 (thread-mode supervisor never beat);
  `status::MOTION_TICKS` advances ~18-20 k/s (SysTick runs at 20 kHz,
  SYST_RVR 0xc7f). TIM2 ~8.05 MHz. Every halt lands in the SysTick handler
  (IPSR 0xf), ICSR 0x0040000f.
- Clocks: RCC_CFGR SWS=PLL, PLLCFGR 0x30002013 (HSE/2*32/2 = 64 MHz),
  FLASH_ACR 0x00040602: LATENCY 2, PRFTEN 0, ICEN 1 (cache on), ICRST (bit 11) 0, DBG_SWEN 1; bit 10 reserved (bit positions from stm32-metapac flash_g0x1; RM0444 download from st.com failed). The cache is NOT held in reset (earlier reading was wrong). Prefetch off is a possible cheap speed-up, unmeasured.
- hal.tick_cost_max 420087254 and tick_late_max 1022077335: implausible,
  probably a wrap in the first tick (clock not yet in step), not a measurement.

Earlier hypothesis (now confirmed, see below): the SysTick motion interrupt takes (nearly) its whole
50 us period, so thread mode (USB init, supervisor) is starved; possibly
worsened by flash wait states with the I-cache held in reset / prefetch off.
Alternative: thread mode is stuck in that memcpy for another reason.
Next experiment (needs the user's yes): halt, clear SYST_CSR.TICKINT,
resume; if USB then enumerates, starvation is confirmed.

## Confirmed: SysTick body longer than its period (user-approved SWD experiment)

- At a halt: NVIC ISER 0x00010f00 (IRQ 8-11, 16 = TIM3 embassy time driver),
  ISPR 0x00010000 (TIM3 pending, never served), ICSR 0x0440f00f: PENDSTSET
  set while SysTick is active, i.e. the next SysTick is already due inside
  the handler. SysTick has no peripheral flag to clear: this is "body too
  slow", not re-entry from an uncleared flag.
- `probe-rs write b32 0xE000E010 0x5` (TICKINT off): the board enumerated at
  once (`usb-Kiseki_Kiseki_device_jv4d97r6md1r-if00`, 1209:0001), `identify`
  works (protocol 12, queue_depth 64, inputs 23, groups 2,
  max_steps_per_tick 25, bootloader Katapult). Log: `motion tick stalled:
  heaters, fans and drivers forced off` (supervisor stall path works),
  `USB configured`.
- SysTick then re-enabled at 2 kHz (RVR 31999): firmware log `motion tick
  max cost 443 device ticks (period 400)` with no motor configured, no host
  traffic: the idle body is 55.4 us against a 50 us period (estimate in the
  queue was 40..80 ticks). Lateness figures are meaningless at the altered
  period.

Root cause: idle motion-tick cost about 11x the documented estimate on the
G0 at 64 MHz. Likely contributors (unprofiled): everything added since the
SKR image was sized and only run on the simulator (multi-port step slots,
23 inputs polled every tick, 2 stop groups, probe path, outbox, supervisor
check). Fix touches the motion interrupt (stepping/stop path): needs a
design choice (profile and cut the body, and/or lower MOTION_HZ for the G0,
and enable PRFTEN) and review. Also worth a fw-core/fw guard: a boot-time
self-check that fails loudly if the first ticks exceed the period, instead
of starving USB silently (today the overrun fault only triggers while moving).



## Resolved (2026-11-28/29)

Fixed by ksk-2823 (idle tick cost, overrun guard), ksk-2v2n (tick split) and ksk-dhie step 2: the SKR Mini enumerates about 0.4 s after reset; idle tick 53 of 400 device ticks. Cost with motors moving is tracked separately in ksk-t9n3.

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 148 (ksk-9zdi, todo)
