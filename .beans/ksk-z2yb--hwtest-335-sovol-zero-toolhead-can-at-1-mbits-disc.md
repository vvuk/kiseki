---
# ksk-z2yb
title: 'hwtest 335: Sovol Zero toolhead CAN at 1 Mbit/s: discovery, node traffic, bus-off, Katapult flashing'
status: todo
type: task
priority: normal
created_at: 2026-12-08T21:15:15Z
updated_at: 2026-12-08T21:15:16Z
parent: ksk-klkn
blocked_by:
    - ksk-1y6p
---

Closes: the bxCAN backend of ksk-ve3r (can_link/bxcan.rs: bit timing prescaler 3, 1+8+3 quanta, 75 %; filters by register; one mailbox in flight, TXOK polled; overrun and error counting) and flashing over CAN with Katapult.

Equipment: the toolhead on the printer's CAN bus (or a bench bus with 120 ohm at both ends), host CAN adapter as can0 at 1 Mbit/s sample-point 0.75, candump -e can0.

Blocked by: hwtest 334.

Do:
1. kiseki-device can discover: the toolhead answers with its UUID; assign a node id; identify and system info over CAN; the CAN boot log line shows the timing (3, 8, 3, 3), 750 per mille, 9803 ppm.
2. 10 minutes of status polling and clock sync: no error frames on candump, rx lost 0, tx timeouts 0 in the CAN counter log line. The overrun count is latched in the receive interrupts (FovrLatch, before embassy's drain clears FOVR), so it can fail: check it once with an image built with --features can-overrun-test (FIFO 0 interrupt held off for 100 ms every 10 s) under node traffic (status polling, or cangen -g 0.2 -I <node's host->device id> can0): 'can-overrun-test' and 'CAN receive FIFO overrun' lines follow each other and rx lost grows.
3. Unplug CAN_H for 5 s and plug it back: error passive or bus-off is logged, the node recovers on its own (ABOM), the host's link comes back.
4. Forget the node id from the host (or restart the daemon): the node drops it ('host session ended') and answers discovery again.
5. cargo build-fw ... --flash (method 'katapult over CAN'): the device reboots into Katapult, the new image is written from 0x0800_2000, it boots and reports the new build hash. Restore the stock firmware afterwards if the user wants it.
6. Discovery replies within 1 ms of the command on candump -t d.
7. DLC 9..15 (review finding 1: embassy's bxCAN frame panicked on them): with the host adapter's cc-len8-dlc on (ip link set can0 type can bitrate 1000000 sample-point 0.75 cc-len8-dlc on), send a discovery frame with DLC 9 and with DLC 15 (cansend can0 7E0#<8 bytes>_9 and _F): the node stays up (no reset in system info, the link keeps working) and treats them as 8-byte frames.
8. Stuck bus at boot (review note 8; only if the user agrees and a second node or a transceiver with TXD held low is at hand): hold the bus dominant and reset the toolhead: embassy's bxCAN init waits forever, the IWDG resets the chip about every 0.5 s (reset cause independent watchdog once the bus is released), and the heater gate, fans and driver enable stay inactive throughout (scope, as in hwtest 338); release the bus: the node boots normally. If not done, say so in the result.
9. The flash in step 5 writes past 0x0801_0000 (every image is larger than the 56 KiB that Katapult's fixed F103 FLASH_SIZE of 64 KiB covers): verify it reads back and boots; if Katapult refuses addresses there, stop and report (Katapult then needs a build for the part).

Expected: as described; no frame lost at 1 Mbit/s with the host's traffic.

Implementation: ksk-ve3r
