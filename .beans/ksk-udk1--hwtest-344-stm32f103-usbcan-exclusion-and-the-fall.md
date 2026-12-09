---
# ksk-udk1
title: 'hwtest 344: STM32F103 USB/CAN exclusion and the fallback clock on hardware'
status: todo
type: task
priority: normal
created_at: 2026-12-09T04:24:35Z
updated_at: 2026-12-09T04:24:44Z
parent: ksk-klkn
blocked_by:
    - ksk-uwvy
---

Closes: what ksk-pirk claims for an F1 image on hardware: one link per image (the USB device and the bxCAN share the packet SRAM; refused by the config, build.rs and a compile_error, which are build-time and tested on the host), and the USB link on the 64 MHz crystal-free fallback tree: not started (no 48 MHz there), device locked out (BootCheck), link down, D+ floating (with a fixed pull-up the host logs enumeration errors, no device or tty).

THERE IS NO BOARD FOR THIS YET: needs an STM32F103 board with USB wired (as hwtest 343), ideally one with a CAN transceiver too.

Do:
1. Build with --features boot-crystal-test (the crystal check faked as failed): the device runs locked out, the status LED shows the lock-out, the IWDG does not reset it (watch 1 minute). What the host sees, recorded: D+ is left floating, so with the fixed D+ pull-up the hub sees an attach and the kernel logs enumeration errors (e.g. "device descriptor read error"), and no device or tty appears: the diagnostic clue for a device stuck on the fallback clock; note the exact messages for the docs.
2. Katapult is still reachable by double reset from that state.
3. On a board with both: a CAN image does not enumerate on USB (no USB device appears), and a USB image does not answer on CAN.

Expected: as described; correct fw/README.md "USB link (ksk-pirk)" where the host's view differs.

Implementation: ksk-pirk
