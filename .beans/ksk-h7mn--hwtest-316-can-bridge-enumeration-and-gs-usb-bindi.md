---
# ksk-h7mn
title: 'hwtest 316: CAN bridge: enumeration and gs_usb binding'
status: todo
type: task
priority: normal
created_at: 2026-12-08T19:33:55Z
updated_at: 2026-12-08T22:11:29Z
parent: ksk-r7oy
---

Composite device enumerates as 1d50:606f with the Kiseki strings; the kernel's gs_usb binds interface 0 with no udev rule on bigfoot (6.12.25) and on a desktop kernel; the CDC tty is usb-Kiseki_Kiseki_device_<id>-if01; can0 appears; the FDCAN stays off the bus until ip link up; ip link set can0 up type can bitrate 1000000 applies the kernel's timing (MODE start); MODE stop takes it off the bus. Frame size: on a kernel that sets HW_TIMESTAMP (6.1 on) frames are 24 B with timestamps; with the flag not set (a 5.15 to 6.0 kernel if one is at hand, else a test build that does not offer the feature) frames are 20 B and reception keeps working past 30 frames. Record the udev properties of the gs_usb netdev (udevadm info /sys/class/net/can0) that the networkd .link matches on. The host's sysfs ownership check on the real tree: /sys/class/net/can0/device/.. shows manufacturer Kiseki and serial = the Manta's id and is accepted; a real candleLight on another interface is refused by name. kiseki-device devices lists the bridge interface next to the Manta. (BITTIMING while up is a slice 1 unit test: ip cannot produce it.) The common setup's DEV line uses -if01 on this image. The user guide's networkd setup (docs/user/03-printer-configuration.md "A mainboard as the CAN adapter"), UNVERIFIED there: with systemd-networkd-wait-online.service enabled, boot with the Manta off (can0 absent) and with the Manta on and the toolhead unpowered (can0 present, no carrier): network-online.target is reached without waiting for the wait-online timeout (systemctl show -p ActiveEnterTimestamp, journal), with RequiredForOnline=no in the .network; the two-interface recipe (a per-serial .link with Name=canmanta sorting before 10-kiseki-can.link, ID_SERIAL_SHORT match, the .network matching the new name) names the Manta's interface canmanta UP at the rate after a reset, and a candleLight keeps its own name.

Implementation: ksk-dkgu (firmware), ksk-pa3a (host). Design: docs/can-bridge-proposal.md "Testing". Equipment: the Trident (Manta M8P V2.0 with the bridge image, EBB36 on the Manta's CAN connector J11, termination checked), bigfoot.


As built (ksk-dkgu): `lsusb -v -d 1d50:606f` should show interface 0 class 0xFF with bulk IN 0x81 / OUT 0x02 (64 B) and an IAD, then CDC (IAD, interfaces 1 and 2) with interrupt IN 0x82, bulk OUT 0x01, bulk IN 0x83 (the CDC endpoint numbers are the driver's first-free allocation after the fixed ones, UNVERIFIED until this test). DEVICE_CONFIG reports sw_version 1, hw_version 1. The firmware has no build option to leave HW_TIMESTAMP unoffered: for the 20-byte case on a 6.1+ kernel, build once with `hw_timestamp: false` in `can_bridge::Bridge::new` (fw/kiseki-fw-stm32/src/can_bridge.rs). Before the first MODE start the FDCAN is in INIT+CCE (TX recessive): no frame on the analyser until `ip link set up`.
