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
2. 10 minutes of status polling and clock sync: no error frames on candump, rx lost 0, tx timeouts 0 in the CAN counter log line (logging image).
3. Unplug CAN_H for 5 s and plug it back: error passive or bus-off is logged, the node recovers on its own (ABOM), the host's link comes back.
4. Forget the node id from the host (or restart the daemon): the node drops it ('host session ended') and answers discovery again.
5. cargo build-fw ... --flash (method 'katapult over CAN'): the device reboots into Katapult, the new image is written from 0x0800_2000, it boots and reports the new build hash. Restore the stock firmware afterwards if the user wants it.
6. Discovery replies within 1 ms of the command on candump -t d.

Expected: as described; no frame lost at 1 Mbit/s with the host's traffic.

Implementation: ksk-ve3r
