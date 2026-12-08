---
# ksk-h7mn
title: 'hwtest 316: CAN bridge: enumeration and gs_usb binding'
status: todo
type: task
priority: normal
created_at: 2026-12-08T19:33:55Z
updated_at: 2026-12-08T19:59:53Z
parent: ksk-r7oy
---

Composite device enumerates as 1d50:606f with the Kiseki strings; the kernel's gs_usb binds interface 0 with no udev rule on bigfoot (6.12.25) and on a desktop kernel; the CDC tty is usb-Kiseki_Kiseki_device_<id>-if01; can0 appears; the FDCAN stays off the bus until ip link up; ip link set can0 up type can bitrate 1000000 applies the kernel's timing (MODE start); MODE stop takes it off the bus. Frame size: on a kernel that sets HW_TIMESTAMP (6.1 on) frames are 24 B with timestamps; with the flag not set (a 5.15 to 6.0 kernel if one is at hand, else a test build that does not offer the feature) frames are 20 B and reception keeps working past 30 frames. Record the udev properties of the gs_usb netdev (udevadm info /sys/class/net/can0) that the networkd .link matches on. The host's sysfs ownership check on the real tree: /sys/class/net/can0/device/.. shows manufacturer Kiseki and serial = the Manta's id and is accepted; a real candleLight on another interface is refused by name. kiseki-device devices lists the bridge interface next to the Manta. (BITTIMING while up is a slice 1 unit test: ip cannot produce it.) The common setup's DEV line uses -if01 on this image.

Implementation: ksk-dkgu (firmware), ksk-pa3a (host). Design: docs/can-bridge-proposal.md "Testing". Equipment: the Trident (Manta M8P V2.0 with the bridge image, EBB36 on the Manta's CAN connector J11, termination checked), bigfoot.
