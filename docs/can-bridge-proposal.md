# CAN bridge: a USB mainboard as the host's CAN interface (proposal)

Bean ksk-pg52. Status: **design decided 2026-12-08; slices 1 (gs_usb
protocol core) and 3 (host and config) built and tested on the host and
the simulator, slice 2 (the H723 bridge firmware) and the H750 port
(ksk-px0s) built, not run on hardware** (hwtests 316 to 322, 346 to 348;
"As built" sections at the end). Marks:
DECIDED (with the date of the user's decision), PROPOSED (the designer's
choice within a decision, open to review), OPEN (unresolved), UNVERIFIED
(a fact not confirmed by a cited source or by hardware). Interface facts
and their sources: [gs-usb-interface.md](gs-usb-interface.md).

## What it is

A Kiseki mainboard on USB (first the BTT Manta M8P V2.0, STM32H723,
FDCAN1 on PD0/PD1 through its on-board transceiver; later other H7 boards
such as the Sovol Zero's H750) carries a second USB interface that Linux's
`gs_usb` driver sees as a CAN adapter. The host reaches the toolhead
(EBB36) on that bus through SocketCAN exactly as it does through a
candleLight today.

DECIDED (user, 2026-12-08), the transport:

- A gs_usb interface on the **same composite USB device**, next to the
  CDC-ACM interface, which keeps carrying the mainboard's own Kiseki stream
  unchanged.
- The host reaches the bridged bus through SocketCAN with the existing
  `link "can" interface=...`; no new host link type.
- Rejected: forwarding inside the Kiseki protocol (may come separately
  later); gs_usb only, with the mainboard as a node on its own bus.
- Standing (2026-11-25): bridges forward CAN frames; the host frames and
  talks to every device itself.

The design decisions of the same day are recorded in "Decided 2026-12-08"
at the end.

What it is not:

- Not a Kiseki CAN node: the mainboard has no node id, does no discovery,
  and none of its own messages cross CAN (they stay on CDC). The H723 as a
  CAN-linked Kiseki device is a separate, later piece (ksk-no9u), not a
  prerequisite.
- Not a router: no message inspection, no filtering of host traffic.
- Not the local stop listener. Receiving and sending the stop/keepalive
  broadcast on the bridged bus is blt-q5qq and ksk-zpqc; this design
  reserves what they need (below) and builds none of it.
- Not CAN FD (decisions.md: classic CAN at 1 Mbit/s).

## Facts it rests on (verified, with sources)

1. **Binding** (gs-usb-interface.md "Binding"). The kernel's static table
   binds interface 0 of six listed VID:PIDs, among them **1d50:606f**,
   which bridge images present (decision 2), so the kernel binds gs_usb to
   our interface 0 with no udev rule. Kernels before the endpoint fix
   (mainline v6.13; stable v6.12.10, v6.6.80, v6.1.150; not v5.15) use
   fixed endpoints 0x81 IN and 0x02 OUT, so the gs_usb interface takes
   exactly those. Per-channel requests arrive with wIndex 0. The kernel's
   only id-specific behaviour for 1d50:606f is a quirk for a device whose
   manufacturer string is "LinkLayer Labs" and product "CANtact Pro"; ours
   never matches it. `cdc_acm` binds by interface class (no id entry for
   1d50:606f), so the CDC interfaces bind as today.
2. **Device interface** (gs-usb-interface.md "Control requests", "Bulk
   frames"): HOST_FORMAT, DEVICE_CONFIG, BT_CONST, BITTIMING, MODE,
   optionally TIMESTAMP and GET_STATE; one frame per bulk transfer,
   20 bytes, or 24 (with a timestamp) **only when the MODE start request
   carried the HW_TIMESTAMP flag**: the kernel sizes its receive buffers
   from that, and a longer transfer into its 20-byte buffer kills that
   buffer for good (see "Frame size" below); the kernel holds at most 10
   unechoed frames per channel and releases a slot only on an echo, a
   failed OUT transfer or at interface down; there is no TX timeout;
   error frames carry state and bus-off.
3. **embassy-usb 0.6.0** (read in `~/.cargo/registry`): a vendor
   interface is `builder.function(0xFF, 0, 0)` plus an alt setting with
   `endpoint_bulk_in/out(Some(addr), 64)`; explicit endpoint addresses are
   honoured by both the synopsys-otg driver (H723) and the G0 driver.
   Vendor and class control requests go to every `Handler` in turn whether
   or not wIndex names an existing interface; `CdcAcmClass` answers only
   class requests with its own interface number, so a gs_usb handler and
   CDC-ACM never compete. Endpoint budget: H723 OTG_HS 9 per direction
   (EP0 + 8) and 1024 FIFO words; G0B1 USB 8 endpoint registers. The
   bridge uses EP0 + 3 IN (CDC notification, CDC data, gs_usb) + 2 OUT.
4. **H7 FDCAN** (RM0468 Rev 3): a 10 KiB message RAM shared by FDCAN1..3,
   up to 2560 words (61.4.2, p. 2516). The TX section can be split into
   dedicated TX buffers (`TXBC.NDTB`) plus a TX FIFO or queue (`TFQS`),
   at most 32 together, dedicated first (61.5.34, p. 2595). In the mixed
   dedicated + FIFO mode the controller arbitrates the dedicated buffers
   against the **oldest** pending FIFO element by identifier (pp. 2525-2526),
   so a dedicated buffer holding id 0x000 goes out after at most the frame
   already on the wire, whatever the FIFO holds; the FIFO keeps the host's
   order. Cancellation "is not intended for Tx FIFO operation" (p. 2527).
   A TX event FIFO (up to 32) records each sent frame with an 8-bit
   message marker copied from the TX buffer and a 16-bit timestamp
   (61.4.19-20, pp. 2558-2560). Timestamps (TSCC.TSS, 61.5.8 p. 2572):
   bit-time counter, or **TIM3's counter**, which on our H723 images is the
   embassy time driver at 1 MHz (`fw/README.md`), so frames can be stamped
   in microseconds of a clock the firmware already runs. Nominal bit timing
   (FDCAN_NBTP, 61.5.7 p. 2571): NBRP 0..511, NTSEG1 0..255, NTSEG2
   0..127, NSJW 0..127, each used plus one; NSJW "should be smaller than
   NTSEG2" (programmed values); and "The CAN bit time may be programed in
   the range of 4 to 81 tq", so the field widths are not the usable range
   (see "Bit rate"). Initialisation (61.4.1, pp. 2507-2508): setting INIT
   stops transfer and "does not change any configuration register";
   setting CCE (only possible in INIT) resets, among others, `TXFQS`,
   `TXBRP`, `TXBTO`, `TXBCF`, `TXEFS`, `RXF0S` and `RXF1S`, i.e. every
   pending TX request, the TX FIFO indices, the TX event FIFO and the RX
   FIFOs; `TXBCR` and `TXBAR` are writable only with CCE clear. Bus-off
   sets INIT by itself (p. 2507). Clock calibration unit (p. 2533;
   FDCAN_CCFG p. 2628): "Clock calibration active" needs `fdcan_ker_ck`
   above 80 MHz; CCFG.BCC = 1 bypasses it and is called the "default
   configuration", while the register map gives CCFG a reset value of 0
   (calibration active): the RM contradicts itself, so the firmware
   writes BCC = 1 explicitly (CCFG is writable only with FDCAN1's INIT
   and CCE set). embassy-stm32 0.6.0's H7 layout gives 3 TX FIFO elements,
   3 TX events, no dedicated buffers, and runs its interrupt in a critical
   section (ksk-03gf).
5. **Pins** (DS13313 Rev 5, Table 8 "STM32H723 pin alternate functions",
   Port D, p. 79): PD0 FDCAN1_RX and PD1 FDCAN1_TX are both **AF9** (read from
   the table's column order in a text extraction; embassy's typed pin
   traits check it again at compile time). The Manta wires them to its
   SN65HVD1050 transceiver (board file, `link "can"`).

## Structure

```
host                          Manta (H723)                               bus
cdc_acm  ttyACM  <-- if01/02 CDC-ACM --> usb_link (unchanged) -> fw-core
gs_usb   can0    <-- if00 vendor 0x81/0x02 --> gs_out task --> TX FIFO ----> EBB36
                                          gs_in task <-- rings <-- FDCAN ISR <-
                                  EP0 vendor requests -> GsUsb (fw-support)
                                  dedicated TX buffers 0..1: reserved (q5qq)
```

### USB descriptor and identity (DECIDED 2026-12-08, decisions 1 and 2)

| interface | class | endpoints |
|---|---|---|
| 0 gs_usb | 0xFF/0/0 | bulk IN 0x81, bulk OUT 0x02, 64 B |
| 1 CDC comm, 2 CDC data | as today (IAD) | interrupt IN 0x82, bulk OUT 0x01, bulk IN 0x83 |

| | bridge image | every other image |
|---|---|---|
| VID:PID | **1d50:606f** (in the kernel's gs_usb table) | 1209:0001 (placeholder; an own id is blt-pq1s) |
| manufacturer / product / serial | `Kiseki` / `Kiseki device` / the device id | the same |
| by-id name of the tty | `usb-Kiseki_Kiseki_device_<id>-if01` | `...-if00` |

Consequences of 1d50:606f, worked through:

- **The by-id name and the host's lookup do not depend on the id.** udev
  builds the by-id name from the manufacturer, product and serial
  strings and the interface number; the host maps a name to a device id
  by the `usb-Kiseki_Kiseki_device_` prefix and the interface suffix
  (`kiseki_link::owner::usb_id_of`), and its sysfs fallback reads the
  same three strings (`sysfs_usb_name`). Nothing in the host matches the
  Kiseki application by VID:PID (checked: `kiseki-link`, `kiseki-machine`,
  `kiseki-flash`, `kiseki-device`). Only the `-if01` suffix is new
  (slice 3). Docs, hints and scripts that spell `-if00` or the CDC
  endpoint numbers (the common hwtest setup's `DEV=...-if00` line in
  `docs/hardware-test-queue.md`, config, protocol, host-architecture,
  user guide and `fw/README.md` passages, the config error hint, doc
  comments, `scripts/usbmon-summary.py --cdc`, the endpoint table in
  `docs/usb-traffic-proposal.md`) are listed in ksk-pa3a.
- **Flashing.** `kiseki-flash` matches by VID:PID only to recognise
  Katapult (1d50:6177, `KATAPULT_USB_ID`), a different PID. The reboot
  to the bootloader goes through the application's CDC port, found by
  its by-id name; the wait for the re-enumerated application looks for
  the by-id name again. Both work for the bridge once `-if01` is
  accepted. `TtyDevice::usb_id` shows the VID:PID in messages only.
- **Telling a Kiseki bridge from a real candleLight or another
  firmware's bridge with the same id**: by the strings. The host's check
  (decision 6) reads, for the configured interface,
  `/sys/class/net/<if>/device/..` (the USB device) and requires
  `manufacturer` = `Kiseki` and `serial` = the bridging device's id. A
  real candleLight or a foreign bridge shows other strings and is
  reported by name; the VID:PID is never consulted. `kiseki-device
  devices` lists gs_usb interfaces by the same strings.
- **Docs that name 1209:0001** and need the bridge's id next to it
  (slice 3): `docs/user/05-flashing.md` ("What a healthy boot looks
  like"), `fw/README.md` (USB ids; the `lsusb | grep 1209:0001` check),
  `docs/decisions.md` (open: a real VID/PID, which stays for the
  non-bridge id). Firmware: `usb_link.rs`'s `USB_VID`/`USB_PID` become a
  choice by `cfg(can_bridge)`. The RP2040 image is unaffected.
- **Other software that knows 1d50:606f** (tools of other gs_usb
  firmwares, DFU scripts for candleLight) may take our device for one of
  theirs. Our device has no DFU interface; such a tool fails on it.
  UNVERIFIED: no other kernel driver lists 1d50:606f (only gs_usb and
  cdc_acm were read).

### Firmware (H723)

Build option `KISEKI_CAN_BRIDGE=<board CAN link name>` (for example
`can`; `can-bridge "can"` in `cargo build-fw --print`) next to
`KISEKI_LINK=usb` (cfg `can_bridge`). As built in slice 3 the value is the
name of the board file's CAN link, like `KISEKI_LINK`'s, not the FDCAN
instance: `build.rs` takes the peripheral (FDCAN1 on the Manta), pins and
transceiver from that link of the board file. The build scripts refuse
the option where no bridge is built (`kiseki_fw_support::chip`
`can_bridge_refusal`: the RP2040 always, no CAN; the G0 for now), and
`build.rs` refuses it (`can_bridge_link`) with a CAN host link, a link
name that is not a CAN link of the board, an FDCAN other than FDCAN1, on
a board whose `link "can"` pins overlap the chosen USB link (the SKR Mini
E3's PA11/PA12), and without a crystal (`hse-hz`, the FDCAN kernel
clock). Before slice 2 every chip refused it, because it is in the build
hash and an image built with it would have claimed a bridge it lacked. A
bridge image takes no build-time bit rate (decision 3): `KISEKI_CAN_BITRATE`
is not used by it.

What the bridge brings up itself (it does not wait for ksk-no9u): the
FDCAN kernel clock (`rcc.mux.fdcansel` = HSE: 25 MHz on the Manta), the
FDCAN1 interrupt names on the H7 (`FDCAN1_IT0`/`FDCAN1_IT1`, today only
the G0's shared lines in `build.rs`), PD0/PD1 at AF9 (fact 5), the
peripheral clock enable and reset, the clock calibration unit bypassed
explicitly (CCU `CCFG.BCC` = 1, `CDIV` = 0, written once at boot while
FDCAN1 is in INIT+CCE, because the RM gives two reset states for it and
calibration needs a kernel clock above 80 MHz: fact 4), and its own
message RAM layout. Its first hardware test (hwtest 322) proves pins,
clock, the calibration bypass and transceiver.
ksk-no9u can reuse these pieces later.

**FDCAN driver** (DECIDED 2026-12-08, decision 5): our own
register-level driver for the bridge (`fw/kiseki-fw-stm32/src/can_bridge.rs`),
not embassy's. Message RAM layout for FDCAN1 (words; 2560 available,
FDCAN2/3 unused on the Manta):

| section | elements | words |
|---|---|---|
| standard filters | 2 (reserved for q5qq: `0x000` and the keepalive ids into RX FIFO 1) | 2 |
| RX FIFO 0 (everything else: all standard and extended frames, remote frames) | 32 x 8-byte | 128 |
| RX FIFO 1 (local listener, q5qq) | 4 | 16 |
| TX event FIFO | 16 | 32 |
| TX buffers: 2 dedicated (reserved: own broadcasts) + 12 FIFO (forwarded) | 14 | 56 |

Global filter: accept non-matching standard and extended frames into
FIFO 0. Timestamps from TIM3 (TSS = 10), extended to 32 bits with the
embassy time read in the interrupt (frames are stamped within one TIM3
wrap, 65 ms, of being drained). Classic CAN, automatic retransmission,
automatic bus-off recovery as in `can_link.rs`: the bus-off interrupt
clears INIT only, never sets CCE (so the pending TX FIFO survives and is
sent, and echoed, after recovery), and does not clear INIT while the host
has the channel in reset.

Message RAM access needs volatile word reads and writes at a fixed
address: if `stm32-metapac` exposes no typed block for it (UNVERIFIED),
that is one small `unsafe` item (bounds-checked word accessor) for the
`unsafe` register.

**Interrupt** (FDCAN1_IT0, HAL level 2, below the motion tick): moves RX
FIFO 0 elements and TX events into two SPSC rings
(`kiseki_fw_support::spsc`, Miri-tested) and wakes the USB tasks. Its
only critical section is the waker's: embassy-sync 0.8.0's `AtomicWaker`
/ `Signal` wake under a `CriticalSectionRawMutex` (PRIMASK on this
single-core chip), a few dozen cycles, during which the tick waits. Unlike
the node link (ksk-03gf), whose interrupt runs its whole body in a
critical section, it holds the tick off only for that wake, the same kind
of short hold `fw/README.md` "Interrupt priorities" already counts as the
remaining source of tick lateness; otherwise it is only delayed by the
tick. Its cost per frame is a few 32-bit copies (UNMEASURED; hwtest 318
checks the tick-lateness log).

**Tasks** (thread-mode executor, next to `usb_link`):

- `gs_out`: reads a bulk OUT packet, decodes the host frame
  (`GsUsb::host_frame`), writes it into the TX FIFO at the put index with
  the echo id as message marker. A frame it cannot send (channel not 0,
  `can_dlc` > 8, the FD flag, the error flag in `can_id`, a bad length) is
  echoed at once without being sent and counted (echo rule below); a
  packet arriving while the channel is in reset is discarded. TX FIFO
  depth 12 >= the kernel's 10
  unechoed frames, so with a healthy bus the OUT endpoint is never held.
  When the FIFO is full (bus with no ACK, bus-off) the task stops reading:
  the endpoint NAKs, the kernel's 10 slots fill, writers get `ENOBUFS`
  (what `socketcan_io` already treats as a full queue).
- `gs_in`: drains the TX-event ring (echo: the stored host frame with the
  transmit timestamp), the RX ring (received frames, `echo_id`
  0xffffffff), and pending state changes (error frames), one IN transfer
  each (20 or 24 bytes, see "Frame size"), echoes and errors first.
- EP0: `GsUsb` (an `embassy_usb::Handler`) answers the requests in
  gs-usb-interface.md; MODE start/reset switch the controller on and off.

**Echo** (DECIDED 2026-12-08, decision 7): on the TX event, i.e. when the
frame was really sent, with its start-of-frame timestamp (candleLight
echoes on hand-off). The kernel's 10-frame window then tracks the bus,
and the echo timestamps measure the bridge's queueing. Frames nobody
acknowledges stay in the FIFO and retransmit, as on any adapter; the
host's own timeouts handle the silence.

**Echo rule** (PROPOSED, within decision 7). The kernel frees a TX slot
only on an echo, a failed OUT transfer or interface down, and has no TX
timeout (gs-usb-interface.md), so a frame that is never echoed holds one
of its 10 slots until the interface goes down. Rule: **every host frame
accepted on the OUT endpoint while the channel is started is echoed
exactly once, and nothing else is echoed.** Case by case:

| case | what the bridge does |
|---|---|
| frame sent on the bus | echo on its TX event, with its timestamp (decision 7) |
| frame the bridge cannot send (channel not 0, `can_dlc` > 8, FD flag, error flag in `can_id`, short packet; an echo id that is not 0..9 or already outstanding is dropped without echo) | echo at once, not sent, counted in the device log (candleLight drops such frames without an echo: a leaked slot) |
| bus with no ACK, error passive | the frame stays pending and retransmits; echoed when it finally goes out, or never if the host takes the interface down first (then the slot is freed by the kernel's close) |
| bus-off | recovery clears INIT only (never CCE), so pending frames survive and are echoed when sent after recovery |
| OUT packet arriving while the channel is in reset (stopped) | discarded, no echo: the kernel has no slot for it (its close freed them all) |
| interface down (MODE reset) | see "MODE reset" below: everything pending is dropped and nothing of the old session is echoed |

The rule is a state-machine property of slice 1 (`GsUsb` tracks which
echo ids are outstanding and refuses to emit an echo for an id that is
not), tested there case by case.

**MODE reset** (interface down, PROPOSED; closes the former OPEN item on
emptying the FIFO): the firmware sets INIT, then CCE. By RM0468 Rev 3
p. 2508 setting CCE resets `TXBRP`, `TXFQS`, `TXEFS` and the RX FIFO
status: every pending TX request, the TX FIFO indices and the TX event
FIFO are gone, so no frame of the closed session can reach the bus
afterwards (INIT alone stops transfer but keeps the requests, p. 2507;
`TXBCR` is not used: "not intended for Tx FIFO operation", p. 2527, and
not writable with CCE set, p. 2508). The controller stays in INIT+CCE
until the next MODE start, which writes NBTP there and clears INIT. Then,
in this order: the RX and TX-event rings and the stored echo frames are
dropped; OUT packets read from now on are discarded until MODE start;
the gs_usb IN endpoint (EP 1 only) is flushed, so an echo or RX frame the
USB core already armed for the old session is not delivered after the
next MODE start, where its echo id could match a reused slot (the kernel
kills its RX URBs at close, so such a transfer would otherwise sit in the
endpoint). The flush uses the OTG driver's IN-endpoint abort for EP 1
(the machinery `usb_bus_reset` already uses for all endpoints); if
embassy-usb-synopsys-otg 0.3.3 exposes no per-endpoint abort, slice 2
adds the smallest one, or as fallback the first IN transfer after MODE
start carries a session generation the firmware checks before arming
(no stale transfer is ever armed). hwtest 318 confirms on hardware that
interface down empties the FIFO; it no longer decides the method.

**Frame size** (fact 2). The bridge offers HW_TIMESTAMP, but a frame to
the host is 24 bytes only when the MODE start that opened the session
carried `GS_CAN_MODE_HW_TIMESTAMP`; otherwise every frame (RX, echo,
error) is 20 bytes. The choice follows the MODE flags, never the feature
offered: kernels 5.15 to 6.0 (no timestamp support; 5.15 has no
timestamp field at all, 5.19 and 6.0 size their buffers at 20 bytes and
never set the flag) post 20-byte buffers, and a 24-byte transfer into
one completes with an overflow status that the kernel does not resubmit,
so after 30 such frames the interface receives nothing until it is
taken down. From 6.1 the kernel sets the flag whenever the device offers
it. Host-to-device frames are read the same way (20 bytes, 24 accepted
and the timestamp ignored).

**Buffers and loss.** RX ring 128 frames (17 ms of 8-byte frames at
1 Mbit/s, 6 ms of the shortest), sized for thread-mode holds: a TMC socket
transaction holds thread mode up to 0.81 ms (triggered-stops.md) and a
host that stops polling the IN endpoint (it normally keeps 30 reads
posted). The driver SPI bus (TMC5160, when a config declares
`spi-bus`) also runs in thread mode: a job holds it about 0.1 ms on a
hardware bus and up to about 0.2 ms bit-banged (the Manta's MOT-SPI;
`driver_spi.rs`), well inside the ring. A full ring drops the newest frame and sets the OVERFLOW flag on
the next frame delivered (the kernel counts it as an RX overflow);
hardware FIFO overruns (IR.RF0L) are counted the same way. TX-event ring
16 (the FIFO holds 12).

**Error reporting.** State changes from PSR/ECR polled every 10 ms and on
the error interrupts: error warning, error passive, bus-off and recovery
become gs_usb error frames (`CAN_ERR_CRTL` bits, `CAN_ERR_BUSOFF`,
`CAN_ERR_RESTARTED`); GET_STATE returns state and counters
(`ip -details -statistics link show can0`). Counters also go to the
device log every 10 s, as the node link does.

**Hardware timestamps** (DECIDED 2026-12-08, decision 8): HW_TIMESTAMP is
offered from slice 2 on (TIM3, 1 µs; TIMESTAMP returns the extended
32-bit counter).

### Bit rate (DECIDED 2026-12-08, decision 3: the OS wins)

- BT_CONST advertises the FDCAN kernel clock (`fclk_can`, the crystal:
  25 MHz on the Manta) and limits that keep every timing the kernel can
  choose inside RM0468's usable range, not the raw field widths (fact 4:
  "The CAN bit time may be programed in the range of 4 to 81 tq", Rev 3
  p. 2571): **tseg1 2..64, tseg2 1..16, sjw 1..16, brp 1..512**,
  increment 1. A bit is then 1 + tseg1 + tseg2 = 4..81 tq. With the
  field widths the kernel's search (largest total tseg first) would pick
  brp 1 and 100 tq at 250 kbit/s or 200 tq at 125 kbit/s from 25 MHz,
  outside the range; with these limits it raises brp itself (25 MHz:
  1 Mbit/s = 25 tq brp 1, 500 kbit/s = 50 tq brp 1, 250 kbit/s and
  125 kbit/s at brp 2 and 4 or more), so no rate the OS asks for is
  refused (decision 3 holds). PROPOSED.
- The firmware applies the BITTIMING values it received at MODE start:
  INIT, write NBTP (tseg1 = prop_seg + phase_seg1), leave INIT. **The
  controller stays in INIT (off the bus) from boot until the first MODE
  start**, and returns to INIT at every MODE reset (interface down).
- Still validated: each value within the advertised ranges or the
  request is refused with a STALL (a refusal fails `ip link set up`, so
  the advertised limits are what keeps it from happening). sjw: RM0468
  says NSJW "should be smaller than NTSEG2" (programmed values, i.e.
  sjw < tseg2), advice rather than a stated limit; PROPOSED: sjw <= tseg2
  is applied as given (the kernel's default sjw is small, and a user who
  sets `sjw` equal to `phase-seg2` gets what they asked for), sjw >
  tseg2 is refused. BITTIMING while started is refused (a slice 1 unit
  test; with `ip` it cannot be produced, since the CAN core refuses a
  rate change on an interface that is up before the driver sees it); MODE
  start without a timing
  received since boot is refused; MODE start in a boot-check lockout is
  refused (the FDCAN clock is the crystal; decision 4's table).
- Not validated: the rate itself. Any rate the kernel computes within the
  advertised limits is applied. As with an adapter today, the toolhead's built
  `KISEKI_CAN_BITRATE` and the config's `link "can" ... bitrate=` must
  agree with what the OS sets (`ip link` / networkd); a mismatch shows as
  a silent or erroring bus, not as a refusal.
- Consequence for later work: with the controller off until the host
  brings the interface up, a local listener (blt-q5qq, ksk-zpqc) on the
  bridge hears the bus only while the interface is up. Triggered moves
  only run while the host drives the toolhead through that interface, so
  this costs them nothing; OPEN for those beans whether anything needs
  the bus without the host.

### Sessions, faults, restart (DECIDED 2026-12-08, decision 4)

| event | bridge |
|---|---|
| Kiseki session on CDC ends (port closed, DTR edge) | unaffected: `usb_link::new_session` stops the Manta's own motion; forwarding goes on |
| Manta faulted (StopMotion, latched faults, heater faults) | unaffected |
| Boot check lockout (crystal) | MODE start refused: the FDCAN clock is the crystal |
| Interface down (MODE reset) | controller to INIT+CCE (off the bus, pending TX dropped), rings and stored echoes dropped, IN endpoint flushed ("MODE reset" above) |
| USB bus reset (including an FE1.1S hub reset), unplug, host suspend | as interface down; gs_usb has no reset hooks, so the kernel unbinds and rebinds it: the old `can0` is removed and a new netdev appears |
| Manta reset, watchdog, reflash, Katapult | `can0` disappears; the toolhead's host-loss timer safes it (as when a candleLight is unplugged); on re-enumeration a new `can0` appears and the hotplug setup below brings it up |
| Host process dies | the kernel keeps `can0`; nothing changes for the bridge; the toolhead times out on host loss |

Why forward through the Manta's own faults: the bridge is a wire with no
actuator. The toolhead's safety does not depend on it (its own host-loss
timer and heater deadlines act on a dead link), but the host can only
read the toolhead's state, turn its heaters off early and diagnose while
the wire works.

Emptying the TX FIFO at MODE reset: INIT then CCE, by RM0468 Rev 3
p. 2508 ("MODE reset" above); no `TXBCR`.

**`can0` across re-enumeration** (PROPOSED). Each re-enumeration makes a
new netdev with no bit timing and the kernel's default `txqueuelen` of 10
(`docs/development.md` sets 128: bursts hit ENOBUFS at 10). With a
candleLight that happened rarely; with the bridge it happens at every
Manta reset, reflash, Katapult entry and hub reset (ksk-g0ot's FE1.1S
storms are on this printer). The one-shot `ip link set` lines in
`docs/development.md` and `docs/user/05-flashing.md` do not survive it.
The documented setup (slice 3, user guide) is systemd-networkd, which
applies at every hotplug:

```ini
# /etc/systemd/network/10-kiseki-can.link   (applied by udev at every add)
[Match]
Property=ID_VENDOR=Kiseki
Type=can
[Link]
TransmitQueueLength=128

# /etc/systemd/network/80-kiseki-can.network
[Match]
Name=can0
[CAN]
BitRate=1M
[Link]
RequiredForOnline=no
```

(As built in slice 3, the user guide's "A mainboard as the CAN adapter"
is the reference: the `.link` prefix is below 70 as `systemd.link(5)`
recommends; `RequiredForOnline=no` because a CAN link otherwise counts as
required for "online" at `carrier` (`systemd.network(5)`, systemd 259,
`RequiredForOnline=`, the CAN case since 256), so a `can0` present
without carrier would hold `systemd-networkd-wait-online.service` until
its timeout; with two interfaces each `.link` sets `Name=`, sorts before
the generic one, and the `.network` matches the new names.)

Sources, systemd 259 man pages: `systemd.link(5)`: `TransmitQueueLength=`
(since 248), `Property=` match on udev properties (since 243), the first
matching `.link` file wins, applied when the device is added;
`systemd.network(5)` "[CAN] Section Options": `BitRate=` (since 239),
`SamplePoint=`, `RestartSec=`, `Termination=`, `BusErrorReporting=`,
`ListenOnly=`; with no `ActivationPolicy=` networkd brings a matched link
up. The `Property=` and `Type=` match values above (which udev properties
a gs_usb netdev of our device carries) are UNVERIFIED until hwtest 316;
a `.link` with `Driver=gs_usb` is the fallback, and with two adapters the
`.link` also carries `Name=` per serial instead of a separate udev rule.
Hosts without networkd: a udev rule on the same match running
`ip link set ... txqueuelen 128 type can bitrate 1000000 up`, or ifupdown's
`allow-hotplug`; documented as alternatives, not tested. `RestartSec=` is
not set: the bridge recovers from bus-off itself. hwtest 319 checks that
after a Manta reset `can0` is UP at the rate with `txqueuelen` 128 with
nobody touching the host.

**The daemon while `can0` is down or absent.** It does not change the
interface (no `CAP_NET_ADMIN`) and does not reopen sockets on its own.
Its raw CAN socket is bound to the old ifindex; when that netdev goes down
or is removed, reads and writes fail (`SocketCanIo` returns the error as
`Io`; ENOBUFS alone counts as a full queue), and the machine layer
reports the toolhead's link lost and faults, exactly as for an unplugged
candleLight today. Since a Manta reset also loses the main device's CDC
link, the machine is down either way; recovery is the existing "restart
the machine" (the fault says so), whose bring-up waits up to 5 s for
the interface to exist and be up ("Config, build and host"). If the
interface is not there (the Manta's own bring-up failed: identity
mismatch, boot-check lockout, where MODE start is refused and `can0`
never comes up), the error names that cause: the bridging device's
bring-up result comes first, so the message says "bridging device `main`
failed bring-up: <reason>; `can0` not available" rather than a bare
missing interface. The exact ENETDOWN/ENODEV errno a bound raw socket
returns is UNVERIFIED (slice 3 tests the mapping with a fake, hwtest 319
on hardware).

### Mainboard as a local listener (not in this proposal)

Reserved for blt-q5qq / ksk-zpqc and not built here: the two dedicated
TX buffers (own stop and keepalive broadcasts beat any forwarded frame
after at most the frame on the wire: 135 µs at 1 Mbit/s), the two
standard filters into RX FIFO 1 (broadcast ids reach a separate path
before the forwarding ring; such frames still go to the host too), and a
rule for later: frames the bridge sends itself are handed to the host as
received frames so the host sees the whole bus. ksk-e9cv: every RX frame
and every echo carries a 1 µs TIM3 timestamp; TIM2 (device tick, 8 MHz)
and TIM3 run from the same APB1 timer clock, so a later Kiseki message can
give the host the TIM3-to-tick relation. Nothing here changes the Kiseki
wire.

### Config, build and host (DECIDED 2026-12-08, decision 6)

Printer config, on the USB device (syntax PROPOSED):

```kdl
device "main" board="btt-manta-m8p-v2.0" {
    link "usb" id="trident-manta"
    bridge "can" interface="can0"
}
device "tool" board="btt-ebb36-v1.2" {
    link "can" interface="can0" id="trident-ebb36-7572" id-suffix="chip"
}
```

- `bridge "can"` takes the board's `link "can"` (pins, transceiver);
  `cargo build-fw --device main` derives `KISEKI_CAN_BRIDGE`. It has no
  `bitrate=`: the OS sets the bridge's rate. No board-file change:
  board-definition.md "Deferred" expected a link-to-link `bridge` node in
  the board file; bridging is a device-instance choice instead (allowed
  when both links exist on disjoint pins), with a pointer added there.
- Host bring-up: devices whose `link "can"` interface is a `bridge`'s are
  opened after the bridging device. The host waits up to 5 s (PROPOSED)
  for the interface to exist and be up, then checks in sysfs that its USB
  device has manufacturer `Kiseki` and serial = the bridging device's id
  (a swapped name, a real candleLight or a foreign bridge is an error
  naming what was found), then runs discovery as today.
- Naming and bring-up of the interface stay with the OS, as for a
  candleLight: no udev binding rule is needed (decision 2). One adapter
  keeps `can0`; with two, a udev `NAME=` rule on the Manta's serial
  (documented). The interface is brought up at the bus rate and with
  `txqueuelen` 128 by a setup that applies at every hotplug (the
  systemd-networkd `.link`/`.network` pair in "`can0` across
  re-enumeration"; the daemon has no `CAP_NET_ADMIN`). The one-shot
  `ip link` lines in `docs/development.md` and the user guide are
  replaced by it for bridge setups (slice 3).
- A bridging device that fails its own bring-up is reported as the cause
  when its interface is missing ("The daemon while `can0` is down or
  absent").
- `kiseki-device devices` shows a bridge's interface next to its USB
  device.

### Flashing

- Toolhead: Katapult over CAN through `can0` works as through a
  candleLight (Katapult's ids are standard frames; the bridge forwards
  everything at the OS's rate, which Katapult's built rate must match).
- Manta: Katapult over USB unchanged (Katapult is its own USB device,
  1d50:6177); `kiseki-flash` finds the application by its by-id name with
  `-if01`, before the reboot and after re-enumeration (see "USB
  descriptor and identity").
- Changing a board between a bridge image and a plain image changes its
  VID:PID and tty suffix; both are found by the strings, so nothing
  host-side is told.
- While the Manta is in Katapult or resetting, `can0` does not exist and
  the transceiver's TXD floats to recessive (SN65HVD1050 internal pull-up:
  UNVERIFIED, datasheet not in `~/proj/kiseki-docs/`): the bus stays
  usable by others but the host has no way onto it.

### ksk-g0ot

The Trident's hub storms need CAN traffic through the candleLight on the
same FE1.1S hub (usb-traffic-proposal.md). The bridge removes the
candleLight from the hub and puts that traffic on the Manta's own
full-speed device. The Manta's MCU sits behind the same on-board FE1.1S
(board file, `link "usb"` comment), so the CAN traffic still crosses that
hub, now inside the Manta's device rather than as a second device.
Whether that avoids the storm is unknown: hwtest 321, not a design
claim. On a bridge image the CDC endpoints move (0x82 notification, 0x01
OUT, 0x83 IN instead of 0x81/0x01/0x82) and gs_usb frames share the
device address on EP 1/2, so `scripts/usbmon-summary.py --cdc` needs an
endpoint filter for that capture (slice 3, ksk-pa3a).

## Testing

| what | where |
|---|---|
| `GsUsb`: every request (accepted, refused, wrong length, wrong channel), BT_CONST with the 4..81 tq limits (every bit time the advertised limits allow is in range), BITTIMING range checks (sjw > tseg2 refused) and refusal while started, MODE state machine (no start without timing, none in lockout), host-frame codec at 20 and 24 bytes with the size chosen by the MODE start flags (never by the feature offered), the echo rule case by case (sent, refused-and-echoed, pending across bus-off, OUT while stopped discarded, MODE reset drops everything pending and no old-session echo after the next start, each echo id echoed once), error-frame construction, ring overflow flag | `kiseki-fw-support` host tests (`--target x86_64-unknown-linux-gnu`); Miri only if the module grows `unsafe` (it should not) |
| `cargo build-fw` derivation and refusals, `bridge "can"` validation, `usb_id_of` with `-if01`, sysfs interface ownership by manufacturer and serial (fake sysfs tree, as `owner.rs` tests do), a socket error on a vanished interface mapped to link lost | host unit tests |
| Bring-up ordering, wait, wrong-interface error, the bridging device's failed bring-up named as the cause, the bridge's interface vanishing with the main device | simulator, virtual time: a simulated `main` with `bridge "can"` gates the simulated CAN bus's presence on its own link |
| Kernel binding, enumeration, endpoints, bit timing applied, echo flow control, ENOBUFS, bus-off reporting, timestamps, latency, the tick, USB hub behaviour | hardware only (hwtests below) |

What the simulator cannot cover: anything between the kernel's gs_usb and
the FDCAN pins. A simulated bridge is worth only the small host-side
piece above (ordering and loss); simulating gs_usb itself would test our
model of the kernel, not the kernel.

Hardware tests (beans under ksk-r7oy). The numbers 316 to 321 collide
with the in-flight `h750` branch's hwtests; whichever branch lands second
is renumbered by the integrator, and this table and the bean titles
follow.

| hwtest | bean | what |
|---|---|---|
| 322 | ksk-0x03 | first: FDCAN1 on PD0/PD1 through the transceiver: bit timing on the analyser at 1 Mbit/s (and 500 k) as the OS set it, ACK from the EBB36; the CCU bypass (CCFG.BCC reads 1, the bus runs at 25 MHz kernel clock) |
| 316 | ksk-h7mn | enumeration as 1d50:606f, gs_usb bound by the kernel with no rule, `-if01` tty, `can0`, bit timing applied at `ip link up`, MODE start/stop, controller off before start; 20-byte frames with the HW_TIMESTAMP flag not set (an older kernel, 5.15 to 6.0, or a test build that leaves the feature unoffered) and 24-byte frames with it; the udev properties the `.link` match uses; the host's sysfs ownership check on the real tree (accepts the Manta, refuses a real candleLight by name); `kiseki-device devices` shows the bridge interface; `systemd-networkd-wait-online` with `can0` absent or without carrier, and the two-interface networkd recipe |
| 317 | ksk-zwcc | EBB36 through the bridge: bring-up, discovery, a print in air; counters, echo and RX timestamps, toolhead clock uncertainty against the candleLight figures (the bridge's thread-mode hop is a new jitter source); sustained host-to-toolhead frames/s through the bridge against the candleLight (echo on transmit with 10 slots) |
| 318 | ksk-2opu | faults and flow: toolhead unpowered (no ACK: FIFO full, ENOBUFS, interface down with INIT+CCE empties it: nothing of the old session on the bus or echoed after the next up), bus shorted (bus-off, recovery, pending frames sent and echoed after it, error frames), host stops reading; Manta tick lateness and RX losses under a saturated bus; relayed stop latency (toolhead sensor, Manta motors) through the bridge |
| 319 | ksk-t6af | Manta session end, fault and reset while the toolhead is live; after a Manta reset and a hub reset `can0` comes back UP at the rate with `txqueuelen` 128 with nobody touching the host (networkd setup), the daemon reports link lost and a machine restart brings the toolhead back; the time from the `-if01` tty to `can0` UP against the 5 s bring-up wait, a restart right after the tty appears; `can0` downed mid-session is link lost |
| 320 | ksk-1a5u | flashing: EBB36 Katapult over CAN through the bridge; Manta Katapult over USB with the bridge image |
| 321 | ksk-vuze | ksk-g0ot: the stall repetition run with the candleLight removed and CAN through the bridge |

## Costs

| | estimate |
|---|---|
| Flash (H723 image) | +10 to 14 KiB (UNMEASURED) of the Manta's 384 KiB application window behind Katapult (0x08020000..0x08080000 of the STM32H723ZE's 512 KiB, 85 % budget); the Trident main image is about 137 KB today |
| RAM | RX ring 128 x 24 B = 3 KiB (stored at 24 B, sent at 20 or 24), TX-event ring and echo store about 0.7 KiB, buffers and descriptors about 1 KiB: about 5 KiB of 564 KiB |
| Message RAM | 234 of 2560 words |
| USB | per frame sent: 20 B OUT + 20 or 24 B echo IN; per frame received: 20 or 24 B IN (24 only with HW_TIMESTAMP set at MODE start); the same transfer count as a candleLight, now on the Manta's device |
| CPU | per frame an interrupt and a task wake; at most about 7 frames/ms of 8-byte traffic plus echoes; UNMEASURED (hwtest 318) |
| Kiseki wire | none (`SCHEMA_HASH` unchanged) |

## Build plan

| slice | bean | content | crates | size | blocked by | safety-critical |
|---|---|---|---|---|---|---|
| 1 | ksk-hy0x | `kiseki_fw_support::gs_usb`: requests, codec (20/24 B by MODE flags), BITTIMING ranges and MODE state machine, the echo rule, error frames; host tests | `fw/kiseki-fw-support` | about 600 lines with tests | nothing | no |
| 2 | ksk-dkgu | the bridge firmware: build option (`KISEKI_CAN_BRIDGE=<board CAN link name>`; lift the refusals slice 3 left: `CAN_BRIDGE_FIRMWARE`, the STM32 branch of `can_bridge_refusal`), FDCAN1 clock, CCU bypass, pins, interrupt names, composite USB with the bridge's VID:PID, `can_bridge.rs` driver and interrupt (MODE reset by INIT+CCE, IN-endpoint flush), tasks; images and size budget; the bridge image in the AGENTS.md firmware block and a `cargo build-fw ... --print` line; hwtests 322, 316-321 | `fw/kiseki-fw-stm32`, `fw/kiseki-fw-support` (build) | about 1000 lines | ksk-hy0x | no by the rule (it can keep nothing energised), but it adds an interrupt beside the tick: review with the strongest model and check the tick-lateness log |
| 3 | ksk-pa3a | host and config: `bridge "can"`, `cargo build-fw` derivation, `-if01`, sysfs check by manufacturer and serial, bring-up ordering and wait, simulator gate, `kiseki-device devices`, user docs and the docs naming 1209:0001 | `kiseki-config`, `kiseki-board`, `kiseki-fwbuild`, `kiseki-link`, `kiseki-machine`, `kiseki-device`, `kiseki-flash`, `docs/user`, `fw/README.md` | about 500 lines | nothing to build; if it lands before slice 2, `bridge "can"` is refused by the config ("not built yet") until slice 2 lands, so no one gets an image without the bridge and a host waiting for it | no |
| later | blt-q5qq, ksk-zpqc, ksk-e9cv | local listener and own broadcasts on the reserved buffers; timestamps reported to the host | | | | **yes** (stops motors) |

H750 (Sovol Zero) reuses slice 2's driver with its own pins (PB8/PB9):
ksk-px0s, built ("As built: the H750 bridge"; its FDCAN, message RAM and
USB core checked against RM0433 there: no difference the driver sees). ksk-no9u (the H723 as a CAN-linked device) is independent
and can reuse slice 2's clock, pin and interrupt pieces.

## Decided 2026-12-08

User decisions on the design pass (the transport decision of the same day
is at the top):

1. **Interface order**: gs_usb at interface 0 (endpoints 0x81/0x02), CDC
   behind it; a bridge image's tty is `-if01`, the host accepts `-if00`
   and `-if01`.
2. **Kernel binding**: bridge images present VID:PID **1d50:606f**, which
   the kernel's gs_usb table lists, so no udev rule and no `new_id`.
   Reason (user): no udev rule; another firmware's bridge already uses
   this id. Non-bridge images keep the placeholder 1209:0001; an own id
   for them stays blt-pq1s.
3. **Bit rate**: the OS wins. The firmware applies the kernel's
   BITTIMING (computed from our BT_CONST) at MODE start; the bus stays off
   until then; no build-time rate for the bridge and no refusal of a rate.
4. **Faults**: the bridge keeps forwarding through the Manta's own session
   end and faults.
5. **Driver**: own register-level FDCAN driver for the bridge.
6. **Config**: `bridge "can" interface=` on the USB device; the host
   checks that the interface belongs to that device.
7. **Echo** when the frame was sent (TX event), with its timestamp.
8. **Hardware timestamps** offered from the first firmware slice.
9. **ksk-no9u is not a prerequisite**: the bridge brings up FDCAN1's
   clock, pins and transceiver itself, with its own hwtest (322).

Still OPEN:

- (Settled in slice 2: `stm32-metapac` 21 has a typed message RAM block,
  `FDCANRAM`, so the message RAM needs no `unsafe`; the clock calibration
  unit's CCFG register has no block and takes one small `unsafe` item, in
  the register; "As built: slice 2".)
- For blt-q5qq / ksk-zpqc: whether the local listener ever needs the bus
  while the host has the interface down (decision 3 keeps it off then).
- UNVERIFIED facts listed in place: no other kernel driver lists
  1d50:606f; the transceiver's TXD pull-up; the Pi kernel's endpoint rule
  (irrelevant with 0x81/0x02); the udev properties the networkd `.link`
  matches on; the errno of a raw socket on a removed interface.
- Later (bean ksk-e7ln): frame loss and bus-off on the
  bridged bus reach the host only as kernel error frames and interface
  statistics, which `SocketCanIo` drops today (no `CAN_RAW_ERR_FILTER`);
  the daemon learns of them only by protocol timeouts, as with a
  candleLight. A follow-up bean has the host read and log them.

## As built: slice 1 (ksk-hy0x)

`kiseki_fw_support::gs_usb` (`fw/kiseki-fw-support/src/gs_usb.rs`, tests
in `gs_usb_tests.rs`, host target): no `unsafe`, no allocation, no panics.
One `GsUsb` per channel; the firmware drives it from three places:

- EP0: `control_out(Control, data)` and `control_in(Control, buf, now_us)`
  for vendor requests to an interface. `NotMine` (wIndex does not address
  us: HOST_FORMAT/DEVICE_CONFIG must name `Config::interface`, every other
  request wIndex 0), `Refused(reason)` = STALL, `Accepted(Command)` /
  `Data(n)`. `Command::Start(BitTiming)` carries the timing in quanta
  (TSEG1 = prop_seg + phase_seg1 summed here); `BitTiming::nbtp()`
  (`can_timing`) gives the FDCAN_NBTP word. `Command::Reset`: INIT+CCE,
  empty the rings, abort the gs_usb IN endpoint, discard OUT data. If the
  controller then fails to start, `start_failed()` puts the channel back
  to stopped (nothing echoed) and the request is STALLed; the next MODE
  start works.
- Bulk OUT: `host_frame(bytes, now_us, session)` -> `Transmit { frame,
  marker }` (marker = session in bits 7:4, echo id in 3:0), `Echoed`
  (refused: echo queued, not sent) or `Dropped(reason)` (stopped, read in
  an earlier session, < 4 bytes, echo id >= 10, id still outstanding).
  `session` is `session()` taken as the OUT read completes, with no await
  between: a packet read before a MODE reset and handled after the next
  MODE start is dropped without an echo (`OldSession`, counted in
  `dropped`).
- Controller and bulk IN: `tx_done(marker, ts)`, `tx_unsent(marker, now)`,
  `tx_flushed(now)`, `rx_overflow()`, `bus_status(BusStatus)`, then
  `next_in(buf, now_us, || ring.pop())` writes the next IN transfer
  (echo, then error frame, then a received frame), `frame_len()` bytes.
  `session()`/`is_session(s)` let a caller that holds a frame across an
  await drop it if a MODE reset came in between.
- Execution context: `GsUsb` is thread-mode state (EP0 handler, bulk OUT
  and IN tasks, one blocking mutex never held across an await). The FDCAN
  interrupt never calls it: it fills the RX and TX-event rings and counts
  losses in atomics; the draining task calls `tx_done` per event and
  `rx_overflow` when the lost-frame count moved. There is no call for a
  lost TX event: the TX event FIFO and its ring stay at least 10 deep
  (the kernel's outstanding limit), so none is lost.

Behaviour as the proposal states it: limits `Limits::fdcan(fclk)` (tseg1
2..64, tseg2 1..16, sjw 1..16, brp 1..512); every BITTIMING is also held
to the FDCAN's own range (fields, 4..81 tq) whatever limits the caller
passes; sjw > tseg2 refused; BITTIMING and MODE start refused while
started; MODE start refused without a timing, in lockout, or with a flag
other than HW_TIMESTAMP (only when offered); the timing survives MODE
reset. Frames to the host are 24 bytes only when the MODE start carried
HW_TIMESTAMP, always channel 0. Echo rule: one echo per frame accepted
while started. The session is 4 bits (the FDCAN marker is 8 bits and the
echo id takes four), so a TX event or OUT packet from an earlier session
matches nothing for the next 15 MODE starts and would match after 16;
the reset sequence (TX event FIFO reset by INIT+CCE, the TX-event ring
emptied) keeps every event inside its session, and an OUT packet would
have to be held unhandled across 32 control transfers. Error frames: `CRTL` warning/passive (TX/RX bits
from the counters, both when neither counter is at the level), `BUSOFF`,
`RESTARTED` on leaving bus off, `CRTL` active on returning to active, all
with the counters (`CNT`); at most 4 queued, the oldest dropped. GET_STATE
returns the last `bus_status` (STOPPED while in reset).

Choices made here (not in the proposal): host frames of 20 to 24 bytes are
frames, other lengths from 4 bytes up are refused and echoed; a standard
identifier above 11 bits is refused like the other unsendable frames; a
control IN whose wLength is shorter than the structure is refused, a
longer one gets the structure; MODE start while started is refused; echo
and remote-frame data past the DLC is zeroed. Refused frames are echoed,
so they show up in local sockets and the interface's `tx_packets` as
sent while the device counts them as `refused`: identifiers 0x800 and up
without EFF, error frames written by an application, and `can_dlc` 9..15
(Linux offers `cc-len8-dlc` on gs_usb; with it on, an 8-byte frame can
carry DLC 9..15, which is refused here; Kiseki's host never sets it).
`tx_flushed` echoes in echo-id order (only for CCE while started, which
the design never does). An error frame carries the time it goes to the
IN endpoint and goes ahead of received frames already in the ring.

## As built: slice 3 (ksk-pa3a)

Host and config, built on the simulator and in unit tests; nothing ran on
hardware (hwtests 316, 317, 319, 320). The user guide's "A mainboard as
the CAN adapter" (`docs/user/03-printer-configuration.md`) is the user
reference, `docs/config.md` the `bridge` node's.

- `bridge "<board CAN link>" interface="<if>"`: `cargo build-fw` derives
  `can-bridge "<link>"` (`KISEKI_CAN_BRIDGE`, in the build hash; the value
  is the link name, see "Firmware (H723)"); STM32H723 with `hse-hz` only.
- Until slice 2 landed, `kiseki_config::firmware_options::CAN_BRIDGE_FIRMWARE`
  was `false`, and `refuse_unbuilt` refused a `bridge` node in
  `cargo build-fw` (`--print` too), in every real bring-up
  (`open_links_with`) and in `kiseki-printer check` without `--sim`; the
  firmware build scripts refused `KISEKI_CAN_BRIDGE` themselves. Slice 2
  removed the constant: `refuse_unbuilt` now refuses a bridge on a chip
  the firmware is not built for, in the same places, with the build
  scripts' own rule and reason (`kiseki_board::build_target::
  can_bridge_refusal`: the STM32H723, and since ksk-px0s the STM32H750).
- `kiseki_machine::bridge::gate_bridged` is the one bring-up gate, called
  by the real bring-up (probe: sysfs) and the simulator (probe: its model
  of the interface): when a device bridges the interface, wait up to
  `BRIDGE_WAIT` (5 s, PROPOSED) for it present and up, owned by
  manufacturer `Kiseki` and serial = the bridging device's id; a foreign
  or non-USB interface is refused at once; on absent or down the bridging
  device's open link is asked why (identify, a short pump for a held
  lock-out, id and build hash; nothing cleared) and that cause is named
  first. The real path opens the bridging device's tty before the gate.
- Choices made here: a bridging device on a `path=` link with no `id=`
  whose id sysfs cannot tell accepts any Kiseki-owned interface; a wrong
  bridge is still caught, because discovery on it does not find the
  toolhead's id. The `.link` file is `10-kiseki-can.link` (prefix below
  70); two interfaces get names of their own by `Name=` (`canmanta`), not
  `can1`. A simulated reset mutes the bridging device's link instead of
  closing it.


## As built: slice 2 (ksk-dkgu)

The STM32H723 bridge firmware. Built and checked by the firmware block and
host tests; **nothing of it has run on hardware** (hwtests 322 first, then
316 to 321). Build: `cargo build-fw <config> --device main` for a config
with `bridge "can"`, or `cargo build-fw btt-manta-m8p-v2.0 --board
--config-node 'bridge "can" interface="can0"'`, or in `fw/`
`KISEKI_BOARD=btt-manta-m8p-v2.0 KISEKI_CAN_BRIDGE=can cargo build-h7`.

**Build option** (`kiseki-fw-stm32/build.rs`,
`kiseki_fw_support::chip::{can_bridge_refusal, can_bridge_link}`, host
tests `chip::can_bridge_tests`): `KISEKI_CAN_BRIDGE=<board CAN link>` sets
`cfg(can_bridge)` and generates `BRIDGE_LINK`, `BRIDGE_PERIPH`,
`BRIDGE_CLOCK_HZ` (= `hse-hz`) and `bridge_parts!` (FDCAN1, RX, TX pins).
Refused: the RP2040 (no CAN), the G0, the F1 (its USB and CAN share one
packet SRAM, ksk-pirk), a CAN host link, a name that is not
a CAN link of the board, an FDCAN other than FDCAN1, CAN pins shared with
the USB link, no `hse-hz`. `KISEKI_CAN_BITRATE` is not used by the bridge.
The Octopus V1.1 H723 builds a bridge image too (FDCAN1 on PD0/PD1).

**USB** (`usb_link.rs`, `can_bridge::interface`): with `cfg(can_bridge)`
the device is 1d50:606f, the gs_usb function (vendor class 0xFF/0/0, an
IAD like the CDC function's, since embassy-usb writes one per function)
is added first, so it is interface 0 with bulk IN 0x81 and OUT 0x02, 64 B;
CDC-ACM follows (interfaces 1 and 2; its endpoints are allocated after
the fixed ones: 0x82 notification, 0x01 OUT, 0x83 IN, by the driver's
first-free rule, UNVERIFIED until `lsusb -v` in hwtest 316). The strings
are unchanged. Non-bridge images keep 1209:0001 and their single CDC
function (`cfg(not(can_bridge))`).

**FDCAN1 bring-up** (`can_bridge::Bridge::new`, after the interrupt
priorities are set): `rcc.mux.fdcansel = HSE` (crystal tree only), the
FDCAN peripheral clock and reset (`rcc::enable_and_reset`), INIT then CCE
(`fdcan_bridge::enter_config`, bounded waits), the CCU bypass (CCFG read,
BCC set, CDIV and SWR cleared, written; a warning in the log if BCC does
not read back 1), the message RAM zeroed and laid out as the proposal's
table (`fdcan_bridge::layout`: filters 0..2 reserved and not enabled,
`SIDFC.LSS` = 0; Rx FIFO 0 32 at word 2, blocking mode; Rx FIFO 1 4
reserved; Tx event FIFO 16; Tx buffers at word 178, 2 dedicated reserved +
12 FIFO; 234 words), the global filter (non-matching standard and
extended frames, remote frames too, into FIFO 0), classic CAN with
automatic retransmission, TSCC.TSS = 10 (TIM3), interrupts RF0N, RF0L,
TEFN, TEFL, EP, EW, BO on line 0 (FDCAN1_IT0; IT1 unused), then PD0/PD1 to
their alternate function (the AF number from embassy's typed
`can::RxPin`/`TxPin` traits, so a wrong pin does not compile; the boot log
prints it). The controller stays in INIT+CCE until a MODE start. With a
failed crystal check (before or after init) none of the kernel-clock
steps run and `GsUsb::set_lockout` refuses MODE start; other boot-check
lockouts do not affect the bridge (decision 4: it forwards through the
Manta's own faults). The message RAM is reached through `stm32-metapac`'s
`FDCANRAM` block (no `unsafe`); the CCU's CCFG register is not in the PAC
and is the one register built from its address (`unsafe`, in the
register).

**Interrupt and tasks** (`can_bridge.rs`): `FDCAN1_IT0` at the HAL level
(below SysTick, like every NVIC line) owns the two SPSC producers through
an `IrqCell`; it drains Rx FIFO 0 (up to 32) and the Tx event FIFO (up to
16) into a 128-frame and a 16-event ring, stamping each with
`extend_timestamp` of a time read after the FIFO status (so every element
it counts is older), counts ring and FIFO losses, clears INIT (never CCE)
after a bus off while the channel is started, and wakes the tasks through
embassy-sync `AtomicWaker`s (their PRIMASK sections are its only critical
sections). Thread mode (the USB task's join): the EP0 handler `Ep0`,
`gs_out`, `gs_in` and `status` share one `Bridge` in a `RefCell` in the
task's frame (no lock; no borrow across an await). `gs_out` waits for Tx
FIFO room (or a stopped channel), reads one packet, takes `session()` in
the same poll and calls `host_frame`; a frame to send goes to the put
index (`fifo_put_index` never returns a reserved dedicated buffer; a
refusal there is echoed unsent and logged), then TXBAR. `gs_in` turns Tx
events into echoes (`tx_done`), lost frames into the overflow flag, takes
the next IN frame (`next_in`, 20 or 24 B) with its session, and arms it in
a `select` whose first branch is "the session is over", so a frame taken
before a MODE reset is never armed after it. `status` reads PSR/ECR every
10 ms and at once on EP/EW/BO, hands the state to `bus_status`, clears
INIT after a bus off the interrupt did not end, and logs the counters every
10 s when they moved.

**MODE start**: NBTP from `BitTiming::nbtp()` (the controller is in
INIT+CCE), INIT cleared (`leave_init`, bounded wait); on failure
`start_failed()`, back to INIT+CCE, STALL. **MODE reset** (and, through
a synthesised MODE reset from embassy-usb's `Handler` callbacks, a USB
bus reset, deconfiguration, suspend or power removal: decision 4's
"unplug, host suspend" row): channel flag off, INIT then CCE, both rings
discarded, the lost-frame mark reset, the gs_usb IN endpoint's armed
transfer aborted, tasks woken. A cable pull shows up as a suspend (the
images do not sense VBUS, so the bus just goes idle; with VBUS sensing it
would be "power removed", handled the same). Resume restarts nothing: the
channel stays stopped until the host's next MODE start. On the host side
(UNVERIFIED, hwtest 319): a Linux system suspend unbinds gs_usb, which
has no suspend callback, so the interface is closed (MODE reset) before
the bus suspends, and after resume the driver binds again and the
interface comes up (MODE start) through the hotplug setup below; gs_usb
does not allow runtime autosuspend, so an open interface is never
selectively suspended. **TX FIFO put index**: a frame goes to the put
index only when that buffer has no pending add request (TXBRP; TXFQS lags
it during a Tx scan, RM0468 Rev 3 p. 2595); otherwise it is no room, and
the OUT task does not read the next host frame (back-pressure, so no echo
is owed), re-checking on the next Tx event or at the latest after 10 ms.

**IN-endpoint flush.** embassy-usb-synopsys-otg 0.3.3 has no per-endpoint
IN abort for the application (its only cancel is inside
`endpoint_set_enabled(.., false)`, which the stack calls at configuration
changes). Slice 2 uses both fallbacks: `otg_in_abort::abort_one` (the
RM's IN-endpoint disable sequence of `abort_armed`, ksk-1kvk, on EP 1
alone, host-tested) for a transfer the core already holds, and the
session check before arming for a frame the IN task holds across the
write's wait (the driver's `write` arms only after EPENA clears, and the
abort clears it, so without the check a held frame could be armed after
the next MODE start).

**Worst-case interrupt work** (UNMEASURED; reasoned bound in
`can_bridge.rs`'s module docs): per received frame a status read, a time
read, four message RAM reads, the decode and ring push (roughly 100
instructions and 7 APB1 accesses, at an estimated 50 to 60 core cycles
per APB1 access about 1.5 us per element); at most 32 frames and 16
events per entry, so about 70 us for a full 48-element entry, reachable
only as a burst after a hold (in steady state at 1 Mbit/s an entry
handles one or two elements); preempted by the motion tick except inside
the wakes' PRIMASK sections. The tick code guard covers the G0
images only (the H723 has no tick-in-RAM); the bridge adds nothing to the
motion tick's code. hwtest 318 reads the tick-lateness log under a
saturated bus.

**Sizes** (2026-12-08, after the fix round on top of the SPI-bus and
H750 work; `llvm-size`, text / data / bss, bytes): Manta M8P V2.0
`--board` 142 452 / 364 / 46 952, with the bridge 154 808 / 364 / 50 712:
+12.1 KiB flash (39.5 % of the 384 KiB window, budget 85 %), +3.7 KiB
RAM; with the bridge and the MOT-SPI bus 155 812 / 364 / 50 728. Octopus
H723 141 300. The refactored `abort_armed` changed the plain images by a
few bytes (-4 and -8 when measured on the earlier base); the G0 images do
not contain the bridge.

**Host tests** (`kiseki-fw-support`, host target):
`fdcan_bridge_tests` (layout against the proposal's table and the RAM,
Tx/Rx/Tx-event element encode and decode both ways, DLC 9..15, remote
frames, the timestamp extension at every age below a wrap and across both
wraps, the bus state, the put index never a reserved buffer, the CCU value
from both documented reset values, INIT/CCE sequences on a model of the
clock-domain delay including a controller that never answers),
`otg_in_abort::one_endpoint_alone_is_stopped`,
`chip::can_bridge_tests`; `kiseki-machine::bridge
the_real_bring_up_opens_the_tty_then_gates_then_opens_the_socket` (the
real `open_links_with` with a pty as the `-if01` tty and a fake sysfs:
the tty first, the gate, the socket after it; the absent and down cases,
which wait the whole 5 s in real time on this path, are covered by the
virtual-time gate test).

Choices made here (not in the proposal): DEVICE_CONFIG `sw_version` and
`hw_version` 1; HW_TIMESTAMP and GET_STATE offered, no build option to
turn the timestamp feature off (hwtest 316's 20-byte case on a 6.1+
kernel needs a one-line test change); the standard filters reserved but
not enabled; Rx FIFO 0 in blocking mode (a full FIFO loses the newest
frame); the TX pin at medium speed; the bridge locked out only by a failed
crystal check; the Octopus builds a bridge image as well.

## As built: the H750 bridge (ksk-px0s)

The Sovol Zero main board (STM32H750VB) runs slice 2's bridge unchanged:
the same `can_bridge.rs` driver and tasks, the same gs_usb core and
message RAM layout, FDCAN1 on PB8/PB9. Built and checked by the firmware
block and host tests; **nothing of it has run on hardware** (hwtests 346
first, then 347 and 348). Build: `cargo build-fw sovol-zero-main --board
--config-node 'bridge "can" interface="can0"'`, a Zero config with
`bridge "can"` on the main device, or in `fw/` `KISEKI_BOARD=sovol-zero-main
KISEKI_CAN_BRIDGE=can cargo build-h750`.

**What changed**: the chip rule (`kiseki_board::build_target::
can_bridge_refusal`) takes every H7 part the firmware builds (the H723
and the H750); the G0 is still refused, with "built for the STM32H723
and STM32H750 only", the F1 for its shared USB/CAN packet SRAM
(ksk-pirk) and the RP2040 for having no CAN controller. No firmware code changed
beyond comments and citations: the H750's FDCAN block, CCU, message RAM,
interrupt name, timestamp source and OTG core registers are those the
H723 driver already uses (table below), and `chip::usb_in_abort` already
took the part's USB core (OTG_FS on the H750, ksk-dobv).

**Facts checked** against RM0433 Rev 9 (STM32H742/743/750/753 reference
manual) and DS12556 Rev 8 (STM32H750xB datasheet):

| fact | H750 | source |
|---|---|---|
| FDCAN instances | FDCAN1 (TT-capable) and FDCAN2, a shared message RAM and one clock calibration unit | DS12556 §3.40, p. 49 |
| addresses | FDCAN1 0x4000_A000, FDCAN2 0x4000_A400, CAN CCU 0x4000_A800, message RAM 0x4000_AC00..0x4000_D3FF: the H723's (RM0468 Rev 3 p. 137), so `CCU_CCFG_ADDR` 0x4000_A804 holds | RM0433 Table 8 (register boundary addresses), p. 135 |
| message RAM | 10 KB, up to 2560 words, shared by FDCAN1 and FDCAN2; the layout's 234 words from word 0 fit (FDCAN2 is never enabled by an image) | DS12556 p. 49; RM0433 p. 2470 |
| kernel clock | RCC_D2CCIP1R FDCANSEL = 00 is hse_ck, the reset value (the driver sets it explicitly on the crystal tree); the Zero's crystal is 25 MHz by the stock build options (UNVERIFIED on the board, hwtest 326) | RM0433 p. 413 |
| bit timing / BT_CONST | NBTP: NSJW 7 bits, NBRP 9 bits, NTSEG1 8 bits, NTSEG2 7 bits; the nominal bit "may be programmed in the range of 4 to 81 tq": `Limits::fdcan` (TSEG1 2..64, TSEG2 1..16, SJW up to 16, BRP 1..512) is inside both | RM0433 §56.5 FDCAN_NBTP, p. 2526 |
| CCU | CCFG at offset 0x0004, reset value 0x0000_0004 (BCC = 0, calibration not bypassed, although the BCC text calls the bypass the default; the same two readings as RM0468 p. 2628); writable only with FDCAN1 INIT = CCE = 1. The driver writes BCC = 1, CDIV = 0 there and warns if BCC reads 0 | RM0433 §56.7.2, pp. 2581-2582 |
| INIT/CCE | setting CCE resets TXFQS, TXBRP, TXBTO, TXBCF, TXEFS, RXF0S, RXF1S, HPMS and holds the Tx/Rx handlers idle: the MODE reset's basis, as on the H723 | RM0433 p. 2462 |
| Tx FIFO put index | TXFQS may lag a running Tx scan (TXBRP not yet updated): the TXBRP check before a put holds | RM0433 p. 2550 |
| timestamps | TSCC.TSS = 10 selects TIM3's counter (tim3_cnt\[15:0\]); the H750 images use embassy's TIM3 time driver at 1 MHz (`stm32h750vb` feature, `time-driver-tim3`), so `now_us` and the FDCAN timestamps share one counter | RM0433 p. 2527 |
| interrupt | FDCAN1_IT0 at NVIC position 19 | RM0433 Table 147 (NVIC), p. 754 |
| pins | PB8 FDCAN1_RX, PB9 FDCAN1_TX, AF9 (embassy's typed pin traits pick the AF; the boot log prints it) | DS12556 Table 7, pp. 76-77; Table 8 (alternate functions, port B), p. 80 |
| USB core | OTG_FS (RM0433's OTG_HS2, FS only) on PA11/PA12: 9 bidirectional endpoints including EP0, 4 KB of FIFO RAM; embassy-stm32 0.6.0 gives it 1024 words and 9 endpoints. The bridge image needs EP0 + 3 IN (0x81 gs_usb, CDC notification, CDC IN) + 2 OUT: inside both | RM0433 Table 517, p. 2590 |
| IN abort | embassy-usb-synopsys-otg 0.3.3 has no per-endpoint IN abort (as on the H723); `chip::usb_in_abort` runs `otg_in_abort::abort_one` on OTG_FS's own OTG_DIEPCTLx, OTG_DIEPINTx and OTG_GRSTCTL | RM0433 §57.14.55, p. 2684; §57.14.56, p. 2686; §57.14.5, p. 2627 |
| APB1 | 100 MHz, the H723's tree (`pll1_tree`), so the interrupt bound in `can_bridge.rs` carries over (UNMEASURED) | `chip/h7.rs` |

UNVERIFIED (no source, the board's own facts; hwtest 346): the Zero's
CAN transceiver and its termination, and that the transceiver needs no
enable pin (no schematic is published; the board file records the
connectors only). The CCU write is the one `unsafe` register access, as
on the H723 (`docs/decisions.md` register, now naming both parts).

OPEN: ST's errata sheets (ES0392 for the H742/743/750/753, the H723's own)
were not checked for FDCAN, CCU or OTG entries the driver depends on, for
either part (bean ksk-fnum).

**Sizes** (2026-12-09, `llvm-size`, text / data / bss, bytes): Sovol Zero
main board `--board` 134 492 / 364 / 28 792; with the bridge 146 908 /
364 / 32 568 (+12.1 KiB flash, +3.7 KiB RAM; 16.1 % of the 896 KiB window,
budget 85 %); with the bridge and the DRV-SPI bus 148 148 / 364 / 32 592.
Every H750 image is past the datasheet's 128 KiB, so hwtest 327 (flash
above 128 KiB) comes first.

**Host tests**: `kiseki-board tests_build::
the_can_bridge_is_built_for_the_stm32h723_and_h750_only`,
`kiseki-fw-support chip::can_bridge_tests`, `kiseki-config::bridge
a_bridge_on_the_h750_is_built`, `kiseki-fwbuild::printer
a_bridge_is_derived_on_the_h723_and_h750_and_refused_elsewhere` (config
and board mode), `kiseki-printer::oneshot_bin
check_reports_what_a_real_start_refuses` (the H750 passes `check`, a G0
bridge is refused).
