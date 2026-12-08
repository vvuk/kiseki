---
# ksk-e7ln
title: Host reads CAN error frames and interface statistics (bridge and adapters)
status: todo
type: task
created_at: 2026-12-08T19:58:19Z
updated_at: 2026-12-08T19:58:19Z
parent: ksk-pg52
---

From the ksk-pg52 design review (finding 15). Frame loss (gs_usb OVERFLOW, hardware FIFO overruns) and bus state (warning, passive, bus-off, restarted) on a CAN bus reach the host only as kernel CAN error frames and interface statistics. kiseki_link::socketcan_io::SocketCanIo drops non-data frames and sets no CAN_RAW_ERR_FILTER, so the daemon learns of them only through protocol timeouts, today with a candleLight as later with the bridge (whose 128-frame RX ring under thread-mode holds makes loss more likely). Have the host subscribe to error frames (or read the interface statistics) and log them, and count them in telemetry. Not needed for the bridge's slices. Design: docs/can-bridge-proposal.md 'Still OPEN'.
