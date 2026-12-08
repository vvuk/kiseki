---
# ksk-pa3a
title: 'CAN bridge slice 3: host and config (bridge "can", -if01, bring-up ordering, sysfs check)'
status: in-progress
type: task
priority: normal
created_at: 2026-12-08T19:34:15Z
updated_at: 2026-12-08T19:59:38Z
parent: ksk-pg52
---

docs/can-bridge-proposal.md, slice 3 (design decided 2026-12-08). No blockers; can land before or after ksk-dkgu, but if it lands first the config refuses bridge "can" ("not built yet") until ksk-dkgu lands, so nobody gets an image without the bridge and a host waiting for it.

- Printer config: bridge "can" interface=... on a USB device (no bitrate=: the OS sets the bridge's rate); cargo build-fw derives KISEKI_CAN_BRIDGE.
- kiseki_link::owner::usb_id_of accepts -if00 and -if01 (bridge images' tty is -if01); kiseki-flash's reboot and re-enumeration waits find the application by that name. Nothing matches the Kiseki application by VID:PID (bridge images are 1d50:606f, others 1209:0001).
- Bring-up opens the bridging device first, waits up to 5 s for the interface, checks in sysfs (/sys/class/net/<if>/device/..) that its USB device has manufacturer Kiseki and serial = the bridging device's id (a real candleLight or another firmware's bridge with 1d50:606f is refused, naming what was found).
- Simulator: the simulated CAN bus present only while the bridging device's link is.
- kiseki-device devices shows a bridge's interface by those strings.
- Docs: user guide (bridge setup, interface naming with two adapters, ip link / networkd at the bus rate; no udev binding rule needed), and every place naming 1209:0001: docs/user/05-flashing.md, fw/README.md (USB ids, the lsusb check).

Not safety-critical.

## Todo
- [ ] config and build derivation
- [ ] -if01 in the by-id mapping and kiseki-flash
- [ ] bring-up order, wait, sysfs check by strings
- [ ] simulator gate and tests
- [ ] user docs and the 1209:0001 places
- [ ] hotplug setup (networkd .link/.network) in the user guide
- [ ] link lost on a vanished interface; failed bridging device named as the cause
- [ ] the -if00 / endpoint places listed above, usbmon-summary.py endpoint filter
- [ ] bridge "can" refused until ksk-dkgu has landed (if this lands first)


## From the design review (2026-12-08, findings 2, 8, 18, 20)

- Hotplug setup for the bridge's interface (proposal "`can0` across re-enumeration"): user guide documents a systemd-networkd `.link` (match on the Kiseki gs_usb netdev, TransmitQueueLength=128) and `.network` ([CAN] BitRate=) pair that applies at every re-enumeration (Manta reset, reflash, Katapult, hub reset); the one-shot `ip link set` lines in docs/development.md and docs/user/05-flashing.md replaced or qualified for bridge setups; udev-rule / ifupdown `allow-hotplug` alternatives named as untested.
- Daemon while the interface is down or absent: a socket error on a vanished or downed interface is the toolhead's link lost (unit test with a fake), recovery by the existing machine restart; when the bridging device's own bring-up failed, the error names that cause rather than a missing interface (simulator test).
- Places that spell `-if00` or the CDC endpoints, not in the list above (fix or qualify for bridge images):
  - docs/hardware-test-queue.md:123, the common setup's `DEV=$(ls /dev/serial/by-id/usb-Kiseki_Kiseki_device_*-if00)` (finds nothing on a bridge image);
  - docs/config.md:128, docs/protocol.md:207, docs/host-architecture.md:202, docs/user/10-talking-to-a-device.md:18, docs/user/05-flashing.md:308,325, fw/README.md:1952,2240,2297,2311;
  - user-visible text: crates/kiseki-config/src/lib.rs:2000 (error hint); doc comments kiseki-proto/src/identity.rs:31, kiseki-device/src/devices_cmd.rs:12, fw/kiseki-fw-stm32/src/usb_link.rs:43;
  - scripts/usbmon-summary.py `--cdc DEV` decodes every bulk transfer of the device address as Kiseki COBS: on a bridge image gs_usb frames on EP 1/2 share the address; add an endpoint filter (needed by hwtest 321);
  - docs/usb-traffic-proposal.md lines 63-81 give the Manta's CDC endpoints as 0x81/0x01/0x82; on a bridge image they are 0x82/0x01/0x83: add the bridge image's map.
  (Line numbers as of the review, branch can-bridge 33839d05.)
