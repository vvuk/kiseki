---
# ksk-pa3a
title: 'CAN bridge slice 3: host and config (bridge "can", -if01, bring-up ordering, sysfs check)'
status: completed
type: task
priority: normal
created_at: 2026-12-08T19:34:15Z
updated_at: 2026-12-08T20:23:24Z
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
- [x] config and build derivation
- [x] -if01 in the by-id mapping and kiseki-flash
- [x] bring-up order, wait, sysfs check by strings
- [x] simulator gate and tests
- [x] user docs and the 1209:0001 places
- [x] hotplug setup (networkd .link/.network) in the user guide
- [x] link lost on a vanished interface; failed bridging device named as the cause
- [x] the -if00 / endpoint places listed above, usbmon-summary.py endpoint filter
- [x] bridge "can" refused until ksk-dkgu has landed (if this lands first)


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


## Summary of Changes

Built on the simulator and in unit tests (branch `bridge-host`); nothing ran on hardware (hwtests 316, 317, 319, 320 cover the hardware claims).

- Config: `bridge "<board CAN link>" interface="<if>"` device child (`DeviceConfig::bridge`, `BridgeConfig`): needs the device on its USB link, a CAN link of that name on pins other than the USB link's, a Linux interface name, one bridge per interface, no `bitrate=`. `firmware_options::derive` sets `can-bridge "<link>"` (`OptionKey::CanBridge`, `KISEKI_CAN_BRIDGE`, in the build hash); STM32H7 and `hse-hz` only.
- Not built yet: `firmware_options::CAN_BRIDGE_FIRMWARE = false` and `refuse_unbuilt`, the one place slice 2 lifts; called by `cargo build-fw` (printer and board mode) and by the real bring-up (`open_links_with`); the simulator takes the node so the host side is tested.
- `kiseki_link::owner::usb_id_of` accepts `-if00` and `-if01`; `net_interface` / `kiseki_net_interfaces` read a network interface's state and its USB device's strings from sysfs.
- `kiseki_machine::bridge`: `NetProbe` seam (sysfs on a real host, the simulator's model), `wait_interface` (5 s, present and up, owner by manufacturer `Kiseki` and serial = id; a foreign owner refused at once), `diagnose_bridging` (identify, a short pump for a held lock-out, id and build hash; nothing cleared), `bridge_error` (the bridging device's failure named first). `open_links_with` opens the bridging device first, then waits and checks before discovery.
- Simulator: `SimOptions::bridge_net` (when the interface appears, up or down, its USB strings); host sockets on the bus are `MemCanBus::host_endpoint`s; `MemCanBus::remove_interface` fails them for good and wakes blocked readers; `SimPrinter::unplug_device` mutes a device and removes its bridge's interface.
- `kiseki-device devices` lists the CAN bridges of Kiseki devices by their USB strings.
- `scripts/usbmon-summary.py`: `--cdc-eps` / `--gs-eps` endpoint filters for a bridge image's one device address.
- Docs: user guide section "A mainboard as the CAN adapter" (config, host checks, systemd-networkd `.link`/`.network` setup with man-page facts, two interfaces, behaviour while the interface is gone); the `-if00` / `1209:0001` places in docs/user/05 and 10, fw/README.md, docs/config.md, protocol.md, host-architecture.md, hardware-test-queue.md, development.md; the bridge image's endpoint map in usb-traffic-proposal.md; status row in docs/dev/12-status.md.
- Tests: config (`tests/bridge.rs`), fwbuild refusal, owner sysfs and suffix, membus interface removal, hub link lost on a vanished interface, machine bring-up in virtual time (wait, foreign owner, absent/down with the bridging device's cause incl. a boot-check lock-out, toolhead link lost on unplug and a restart), daemon (`no-device` with the cause, fault and reconnect), kiseki-flash Katapult flow with a `-if01` image, kiseki-device bridge listing.

Review fix round (review ~/proj/kiseki-docs/reviews/ksk-pa3a-review.md): one bring-up gate `kiseki_machine::bridge::gate_bridged` shared by the real path (sysfs probe) and the simulator (which now gates per interface, as the real path does), tested over a fake sysfs tree; `kiseki-printer check` refuses a `bridge` node without `--sim`; both firmware build scripts refuse `KISEKI_CAN_BRIDGE` (`kiseki_fw_support::chip::can_bridge_refusal`, host-tested; the RP2040 permanently); `try_list_usb_in` skips dangling by-id links; the user guide's networkd setup gained `RequiredForOnline=no` and a complete two-interface recipe (link-file order, `.network` names, marked untested); `KISEKI_CAN_BRIDGE`'s value (the board's CAN link name) recorded in the proposal and ksk-dkgu, with slice 2's lifting of the refusals as todos there; hwtests 316 and 319 extended (wait-online, the 5 s wait measured, can0 downed mid-session); 320 on the status row; proposal "As built: slice 3".
