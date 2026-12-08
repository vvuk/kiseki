# gs_usb device interface (facts for Kiseki)

The CAN bridge ([can-bridge-proposal.md](can-bridge-proposal.md)) makes a
Kiseki mainboard look like a gs_usb CAN adapter to Linux. Kiseki only needs
the external interface below: how the kernel driver binds, which requests a
device answers, and the frame layout on the bulk endpoints. Everything here
is in our own words; no code, structure or comments were copied.

Sources, read 2026-12-08 for interface facts only:

- **kernel**: Linux `drivers/net/can/usb/gs_usb.c` and `drivers/usb/class/cdc-acm.c` (GPL-2.0), mainline
  `master`, tags `v5.10`, `v5.15`, `v5.19`, `v6.0` (these three, and the
  frame sizing, echo slots and BITTIMING order, read again by the design
  review the same day), `v6.1`, `v6.6`, `v6.12`..`v6.18`, and the stable
  tree at `v6.12.1/10/15/20/25/60`, `v6.6.60/80/100`, `v6.1.150`,
  `v5.15.180`; `drivers/usb/core/driver.c` (`usb_store_new_id`);
  `Documentation/ABI/testing/sysfs-bus-usb` (`new_id`).
- **candleLight**: `github.com/candle-usb/candleLight_fw` (MIT), `master`:
  `src/usbd_gs_can.c`, `src/can_common.c`. Read only for what a device
  does where the kernel leaves it open (echo timing, error frames).

Legend: **k** = read in the kernel source; **cl** = read in candleLight;
**UNVERIFIED** = not confirmed by either, or not yet seen on hardware.

## Binding

| fact | basis |
|---|---|
| The static id table has six entries, every one `USB_DEVICE_INTERFACE_NUMBER(vid, pid, 0)`: 1d50:606f (the original USB2CAN / candleLight), 1209:2323 (candleLight), 1cd2:606f, 16d0:10b8, 16d0:0f30, 1209:ca01 (the last added after 6.12). So the static table binds **interface 0 only** of a listed VID:PID | k, every version read |
| Kiseki's placeholder 1209:0001 is not listed. Bridge images present **1d50:606f** instead (user decision 2026-12-08, can-bridge-proposal.md), so the static table binds gs_usb to their interface 0 | k |
| The only id-specific behaviour for 1d50:606f: a quirk (CANtact Pro data bit timing) applied when the manufacturer string is `LinkLayer Labs`, the product `CANtact Pro` and sw_version <= 2; IDENTIFY is used only with sw_version > 1 | k |
| `cdc_acm` binds by interface class and subclass (no entry for 1d50:606f), so CDC-ACM interfaces of a 1d50:606f device bind as on any id | k (`drivers/usb/class/cdc-acm.c`, master) |
| No other kernel driver lists 1d50:606f | **UNVERIFIED** (only gs_usb and cdc_acm read) |
| `new_id` (not used by Kiseki since the 1d50:606f decision) takes `vid pid [bInterfaceClass [refVid refPid]]`; with a non-zero class the dynamic id matches by VID:PID and interface class on any interface number | k (`driver.c`, ABI doc) |
| Endpoints: kernels before the fix use **fixed** endpoint numbers, bulk IN 1 (0x81) and bulk OUT 2 (0x02). From the fix on, the probe looks up the first bulk IN and bulk OUT of the interface (`usb_find_common_endpoints`). The fix is in mainline v6.13 and was backported: present in stable v6.12.10 (absent in v6.12.1), v6.6.80 (absent in v6.6.60), v6.1.150; absent in v5.15.180 | k |
| Consequence: a device that wants every kernel puts its gs_usb endpoints at **0x81 IN and 0x02 OUT** | derived |
| Which kernel the Raspberry Pi packages carry (bigfoot is pinned to `6.12.25+rpt`, ksk-q81f) | **UNVERIFIED**: the Pi tree follows stable, so 6.12.25 should have the fix; 0x81/0x02 makes it irrelevant |

## Control requests

All are vendor requests to an interface (`bmRequestType` 0x41 OUT, 0xC1 IN),
little-endian 32-bit fields (k, cl).

| bRequest | name | dir | wValue / wIndex | data | Kiseki answers |
|---|---|---|---|---|---|
| 0 | HOST_FORMAT | OUT | 1 / **own interface number** | `u32` 0x0000beef | accept (we are little-endian like candleLight; the value is ignored) |
| 5 | DEVICE_CONFIG | IN | 1 / own interface number | `reserved[3], icount (channels - 1), sw_version, hw_version` (12 B) | icount 0, versions ours |
| 4 | BT_CONST | IN | channel / **0** | `feature, fclk_can, tseg1 min/max, tseg2 min/max, sjw_max, brp min/max/inc` (40 B) | the FDCAN kernel clock and limits that keep the bit time in RM0468's 4..81 tq (Rev 3 FDCAN_NBTP, p. 2571): tseg1 2..64, tseg2 1..16, sjw 1..16, brp 1..512 (the register fields are wider: 1..256, 1..128, 1..128) |
| 1 | BITTIMING | OUT | channel / 0 | `prop_seg, phase_seg1, phase_seg2, sjw, brp` (20 B) | stored and applied at MODE start; ranges checked (sjw > tseg2 refused); refused while started (proposal, "Bit rate") |
| 2 | MODE | OUT | channel / 0 | `mode` (0 reset, 1 start), `flags` (8 B) | start/stop forwarding |
| 6 | TIMESTAMP | IN | 0 / 0 | `u32` µs counter | if HW_TIMESTAMP is offered |
| 14 | GET_STATE | IN | channel / 0 | `state, rxerr, txerr` (12 B) | if GET_STATE is offered (kernel 6.6 on) |
| 7 | IDENTIFY, 12/13 SET/GET_TERMINATION, 3 BERR, 8/9 GET/SET_USER_ID, 10 DATA_BITTIMING, 11 BT_CONST_EXT (FD) | | | | not offered: their feature bits stay clear and the kernel never sends them |

- **wIndex**: only HOST_FORMAT and DEVICE_CONFIG carry the interface
  number; every per-channel request carries wIndex **0** (k, all versions;
  cl reads the channel from wValue and ignores wIndex). A device whose
  gs_usb interface is not interface 0 still receives them addressed to
  interface 0.
- Probe order (k): HOST_FORMAT, DEVICE_CONFIG, then BT_CONST per channel.
  The netdev is registered after that. MODE start at `ip link set up`,
  MODE reset at down. When BITTIMING comes depends on the version: up to
  v6.18 the driver sends it when user space sets the bit rate (the
  interface is down then); on `master` (the 7.x line) it sends it in
  the open path right before MODE start. A device that stores BITTIMING
  and applies it at MODE start works with both. The CAN core refuses a
  rate change on an interface that is up before the driver sees it, so
  "BITTIMING while started" cannot be produced with `ip`.
- MODE flags the kernel sets (k, every version read): LISTEN_ONLY,
  LOOP_BACK, TRIPLE_SAMPLE, ONE_SHOT, BERR_REPORTING, FD, HW_TIMESTAMP,
  each only if the device offered its feature bit (PAD_PKTS_TO_MAX_PKT_SIZE
  is defined but no version read sets it). From v6.1 the kernel sets
  HW_TIMESTAMP whenever the device offers it; 5.15 to 6.0 never set it.
- Feature bits (k): 0 listen-only, 1 loop-back, 2 triple-sample,
  3 one-shot, 4 hw-timestamp, 5 identify, 6 user-id, 7 pad, 8 FD,
  9 LPC546xx quirk, 10 bt-const-ext, 11 termination, 12 berr-reporting,
  13 get-state.

## Bulk frames

`gs_host_frame` (k): `echo_id: u32, can_id: u32, can_dlc: u8, channel: u8,
flags: u8, reserved: u8, data[8]` = 20 bytes, then `timestamp_us: u32`
(24 bytes) when HW_TIMESTAMP is on, i.e. when the MODE start of this
session carried the HW_TIMESTAMP flag (not merely when the device offers
the feature). `can_id` uses the Linux `can_id` encoding (bit 31
extended, bit 30 RTR, bit 29 error frame).

The kernel sizes its receive buffers to match: v5.15 has no timestamp
field at all (20 bytes); v5.19 and v6.0 use 20 bytes and never set the
flag; from v6.1 24 bytes only when the device offered HW_TIMESTAMP (and
then the flag is set). A device-to-host transfer longer than the posted
buffer completes with an overflow status, and the receive callback does
not resubmit a buffer that completed with an error: each such transfer
removes one of the 30 posted buffers, and after 30 the interface
receives nothing until it is taken down and up (k).

| fact | basis |
|---|---|
| Host to device: one frame per bulk OUT transfer, `echo_id` 0..9 | k |
| The kernel keeps at most **10** frames per channel unechoed (`GS_MAX_TX_URBS`); at 10 it stops the netdev queue until an echo arrives, so writers see `ENOBUFS` (or block) | k |
| Device to host: one frame per bulk IN transfer. `echo_id` 0xffffffff = a received frame; any other value = the echo of the host frame with that id, which releases its slot and is delivered to local sockets as the sent frame | k |
| The kernel keeps 30 IN transfers posted (`GS_MAX_RX_URBS`): it polls the IN endpoint all the time | k |
| An echo id the kernel does not have outstanding is logged and dropped | k |
| Slots are released only by an echo, by a failed OUT transfer, or at interface down; there is no TX timeout in the driver (no netdev watchdog), so a frame the device never echoes holds its slot until the interface goes down | k |
| At interface down the kernel kills its posted IN transfers before sending MODE reset; a transfer the device had already armed on its IN endpoint stays there and is delivered after the next MODE start | k |
| A frame or echo to the host whose `channel` is not below the channel count makes the kernel detach the netdev: echoes must carry channel 0 | k |
| `flags` bit 0 (OVERFLOW) on a frame to the host: the kernel adds an error frame "RX overflow" and counts it | k |
| Error frames: `echo_id` 0xffffffff, `can_id` with the error flag; the kernel updates the interface state from `CAN_ERR_RESTARTED`, `CAN_ERR_BUSOFF`, and `CAN_ERR_CRTL` warning/passive bits in data[1]. Bus-off does not take the carrier down; the device recovers and reports RESTARTED | k |
| candleLight echoes a frame when it hands it to the controller, not when it was sent on the bus, and stamps the echo with that time | cl |
| candleLight reports state changes, bus errors and bus-off recovery as error frames; it holds error frames back while received frames are pending | cl |
| HW timestamps: a 32-bit 1 MHz counter; the kernel extends it (overflow work every 30 min) and attaches it to every frame and echo as a hardware timestamp; used from kernel 6.1 on (5.x defines the bit but ignores it) | k |
| Short IN transfers: newer kernels check a minimum length per frame kind; 6.12 and older read the fixed size. Sending the full 20/24 bytes is valid everywhere | k |
