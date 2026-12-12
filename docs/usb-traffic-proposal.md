# USB traffic on a shared single-TT hub (ksk-g0ot): diagnosis and proposal

Status: PROPOSED (design pass 2026-12-07). Nothing here is decided; the
choices are listed under "Decisions needed from the user". Bean: ksk-g0ot
(the bug), hwtest 301 ksk-noih (the measurement), ksk-hfcm (the
traffic-shaping feature, slices below; slice 1 ksk-mhxp).

## What this is and is not

On the Voron Trident the Manta M8P V2.0's CM5 talks to every USB device
through one FE1.1S hub (Terminus 1a40:0101, bcdDevice 1.11, "Single TT", read
from bigfoot's descriptors) on the CM5's dwc2 port. Twice, during sensorless
stall moves, the hub went into a `clear tt ... error -71` storm and was reset.
Every full-speed (FS) device behind it dropped, and the machine faulted
mid-motion. This document:

- lists what our code puts on each USB endpoint, phase by phase (from the
  code; rates computed, not measured);
- ranks the hypotheses and names the experiment that separates them;
- gives a measurement procedure for bigfoot (usbmon, the function tracer,
  dwc2 debugfs) with two scripts: `scripts/usb-capture.sh` (record) and
  `scripts/usbmon-summary.py` (analyse);
- ranks candidate changes, with cost, safety effect and the result that
  would confirm or rule out each;
- stages the build.

It is not a fix. No change is proposed before the measurement says which
hypothesis holds: the evidence so far points two ways (below). It does not
look at how other firmware handles this hub (clean-room).

## Evidence so far

| run | traffic | motion | result |
|---|---|---|---|
| ksk-23tv, 2026-12-06 10:13 | throwaway `clock-raw` on both boards at once, each every 10 ms, ports held open: about 100 exchanges/s per device | none | 822 `clear tt` in 7 s from about 0.5 s in, then a hub reset |
| ksk-23tv, same session | one device alone at 2, 5, 20, 50, 100 ms; both at 100 ms; the idle daemon | none | clean |
| hwtest 280, 10 min | idle daemon (clock exchange per device every 100 ms, thermal reports) | none | clean |
| sensorless-1 part 2 | 10 X stall/tune cycles (10 ms SG reads), then `home y` | yes | storm at the **start of `home y`**: first `clear tt 1032` (CAN adapter bulk OUT ep 2), then 1051 and 9051 (Manta EP 1), reset 60 ms later |
| sensorless-1 part 3 | X 10 and Y 8 chained tune moves into the end, J-Link RTT attached | yes | at the **8th Y stall**: 8 s of `clear tt` on every FS device (most on 9052, the Manta's data IN: 722), then the reset; the restore after the stall timed out |
| sensorless-1 part 3 (38) | `kiseki-device` processes in loops for 120 s: Manta `driver read` and CAN `identify` | none | clean |
| hwtest 296 | 20 `usbreset` port resets of the Manta | none | each reset is that port only; no storm |

What the "ruled out" items do and do not cover:

- **5 V**: the user read the CM5's supply under load (hwmon, the PMIC's slow
  reading): stable. That does not cover the hub's own rail (`HUB_3.3V`, made
  on the Manta from its 5 V, schematic p. 3) during a stall. That rail sits
  on the same PCB as the drivers.
- **120 s of 10 ms polling (38)** was not 10 ms. Each call was a new
  process: open the port (DTR edge, EP 0 line-state requests), quiet wait,
  identify, one read, close. 3347 calls in 120 s is about 28 per second.
  Every read answered `NoBus` at once (no socket-line wait). The CAN side
  ran a discovery walk per call. It had none of the daemon's steady
  synchronous traffic and no thermal reports.
- **Idle** has the daemon's steady 10/s per device, none of the bursts below.
- **Traffic alone can do it**: ksk-23tv's storm came with no motion and no
  daemon.

Decoding the `clear tt` wValue (USB 2.0 specification, Clear_TT_Buffer:
endpoint bits 0..3, device address bits 4..10, type bits 11..12, direction
bit 15; the specification is not in `~/proj/kiseki-docs/`; Linux codes every
non-control pipe as type "bulk"): 0x1032 = dev 3 (candleLight) EP 2 OUT;
0x1051/0x9051 = dev 5 (Manta) EP 1 OUT/IN (EP 0x81 is the CDC notification
endpoint); 0x9052 = Manta EP 2 IN (data); 0x1042 = dev 4 (J-Link) EP 2 OUT;
0x9031 = candleLight EP 1 IN. A clear-TT is sent after a split transaction
fails. That the **clear-TT requests to the hub itself** fail with -71 for 8 s
means the hub's high-speed side stopped answering too. The fault is at hub
level, whatever started it.

## What goes over each endpoint (from the code)

Endpoints on bigfoot (sysfs, read 2026-12-07):

| device | endpoint | type, MPS | poll |
|---|---|---|---|
| hub 1a40:0101 (HS) | 0x81 | interrupt, 1 B | 256 ms (HS, no split) |
| Manta (FS, CDC-ACM) | 0x81 notification | interrupt IN, 8 B | bInterval 255 (255 ms); embassy-usb 0.6 `CdcAcmClass` never writes it: every poll is NAKed |
| | 0x01 data OUT | bulk, 64 B | host writes |
| | 0x82 data IN | bulk, 64 B | cdc_acm keeps read URBs posted while the port is open: the host polls it (split IN, NAK) all the time |
| candleLight (FS, gs_usb) | 0x02 OUT | bulk, 32 B | one host frame per CAN frame sent |
| | 0x81 IN | bulk, 32 B | gs_usb keeps read URBs posted: polled all the time; one IN per CAN frame received and one echo per frame sent |
| J-Link (FS) | 0x02 / 0x81 | bulk, 64 B | idle unless probe-rs is attached (RTT polling is continuous) |

The Manta's map above is a plain image's. An image with the CAN bridge
(`docs/can-bridge-proposal.md`, built, not run on hardware) puts gs_usb first and moves
the CDC endpoints: gs_usb bulk IN 0x81 / OUT 0x02 (interface 0), CDC
notification interrupt IN 0x82, CDC data OUT 0x01 and IN 0x83 (interfaces 1
and 2), all on the one device address. `scripts/usbmon-summary.py` then
needs the endpoints of each: `--cdc DEV --cdc-eps i3,o1 --gs DEV --gs-eps
i1,o2` (without them every bulk endpoint of the device is decoded as both).

How our bytes become transfers:

- **Host to Manta.** `SerialTx::send` (`crates/kiseki-link/src/serial.rs`) COBS-encodes one
  datagram into one frame and hands it to one `write()` on the
  non-blocking tty, with no flush. cdc_acm turns each write into one URB, so
  each datagram is one bulk OUT transfer of one short packet: every frame
  is under 64 B (frame = message + 5 B for messages up to 252 B). The relay's
  priority writer (`relay.rs`) writes prebuilt stop and alive messages the
  same way. There is no gathering of several datagrams into one write.
- **Manta to host.** `tx_loop` (`fw/kiseki-fw-stm32/src/usb_link.rs`) takes one datagram
  from the 8-slot channel, encodes one frame and writes it as 64-byte
  packets plus a short last one, or a ZLP when the frame is a multiple of
  64. All device messages are at most 64 B, so almost every frame is one
  short IN packet and completes one cdc_acm read URB. The ZLP case is a
  59-byte message (64-byte frame), such as an identify reply: the stuck
  ZLP of ksk-1kvk came from `kiseki-device` identify traffic. The daemon
  sends identify only at connect.
- **Device OUT side.** `rx_loop` reads one packet, handles every frame in it,
  and waits for transmit room and `link_ready` before each request. While
  it waits, the core NAKs OUT, and with only one synchronous request in
  flight that is rare.
- **DTR / line state**: the daemon opens each port once; no line-state
  requests while it runs. DTR churn appears only with per-command
  `kiseki-device` processes (run 38).
- **CAN**: each CAN frame sent is one gs_usb OUT plus one echo IN; each frame
  received is one IN. Single frame up to 6 data bytes, else START plus
  continuations (protocol.md "CAN framing").

Message and frame sizes (protocol.md "Measured sizes"; frame = n + 5):

| message | bytes | frame | CAN frames |
|---|---|---|---|
| `host/alive` / `clock` request; reply `ClockSample` | 3; <= 8 | 8; <= 13 | 1; 1-2 |
| `driver/reg` read; reply | 6; 9 | 11; 14 | 1; 2 |
| `driver/reg` write | 11 | 16 | 2 |
| `motion/pos` reply | 25-29 | 30-34 | 4-5 |
| `motion/enq` (typical, worst) | 17-19, 40 | 22-24, 45 | 3, 6 |
| thermal report (device to host, 4 Hz) | 34 | 39 | 5 |
| `trigger/fired`, `group/stopped`, disarm ack | 10, 11, 16 | 15, 16, 21 | 2, 2, 3 |

### Per phase (Manta over USB, the EBB36 over the candleLight)

Rates are computed from the code and are UNMEASURED; slice 0 measures
them. "Exchange" = one request OUT plus one reply IN.

| phase | Manta (USB) | CAN adapter | shape |
|---|---|---|---|
| idle daemon | a lifeline exchange every 100 ms (`clock_interval`) on the 20 ms service grid with up to 1 ms dither, thermal report 4/s, heater/PWM sets with control on: about 25 transfers/s | the same messages as CAN frames plus echoes: about 60-80 transfers/s | steady |
| normal move (jog, retract: `move_toolhead`) | pipelined `motion/enq` writes, one write and one reply each, plus credits; tens to hundreds per second while queuing | the extruder's segments when E moves | bursts while the queue fills |
| sensorless setup (`with_stall_drive`, `set_homing_drive`, `retune_motor`) | per motor `motion/pos`, a status read, CHOPCONF, GCONF, IFCNT, then per write a write plus an IFCNT read, readback, `driver/info`: about 15-20 synchronous exchanges back to back, each a socket-line transaction (about 1.8 ms on the device) plus the round trip, i.e. **about 350-450 exchanges/s for 40-60 ms per motor**, two motors (CoreXY with `current=`) | the lifeline exchange (service pass in the settle wait) | **burst** |
| before the approach (`ensure_clocks`, `trigger::run`) | re-sync when the newest sample is over 1 s old: **8 clock exchanges 1.5-2.5 ms apart (about 500/s for 16 ms)**, up to 3 times; then `group/list`, `motion/pos` per member, `group/join`, `trigger/arm`, `motion/start` and `motion/enq` per segment, one after the other at the round trip (**up to about 1000/s for a few ms**) | idle except `host/alive` | **burst** |
| approach (homing) | the wait loop: `host/alive` to every device every 250 ms (`HOST_ALIVE_INTERVAL`), thermal reports; the service thread is locked out | `host/alive` 4/s, thermal | quiet |
| approach (STALLGUARD_TUNE) | as homing plus `SgSampler`: **TSTEP then SG_RESULT read every 10 ms, 200 exchanges/s** (400 transfers/s), each waiting about 2 ms on the socket line | as homing | steady, high |
| stall | `trigger/fired`, `group/stopped`; then `group/disarm`, `motion/pos` per member, the driver status (2-3 reads) | none | short burst |
| current restore | the setup burst again, in reverse: **about 350-450 exchanges/s for 40-60 ms per motor** | lifeline | **burst** |
| retract (homing) | pipelined enqueues | none | burst |

Where the stall phase differs from what was ruled out:

1. **Bursts**: the setup, re-sync, queuing and restore sequences reach
   350-1000 exchanges/s on the Manta for tens of ms, several times per stall
   cycle. No clean run had them. The first storm started at the start of a
   homing, the setup part, and the second at a stall that was followed by
   the restore.
2. **The tune sampler's steady 200 exchanges/s** while the move runs: twice
   the rate of ksk-23tv's 10 ms on one device, which alone was clean at
   that rate. In 23tv the other device was as busy too. During a tune the
   CAN side is quiet.
3. **Motion and the stall itself** (a knock at the end, the motor current
   change at the restore) on the PCB that carries the hub.
4. The CAN side is **lighter** during a tune than at idle: the service
   thread is locked out, so it sends alives at 4/s instead of clock
   exchanges at 10/s.

## Hypotheses, ranked

| # | hypothesis | for | against | the experiment that separates it |
|---|---|---|---|---|
| H2 | Back-to-back request bursts on one FS device, while another FS device has steady traffic, overrun the hub's single TT or dwc2's split handling | both storms began in a burst region; no clean run had bursts | not observed directly; nothing is captured at the transaction level | E3 storms without a stall; the usbmon timeline before the first error shows a burst (>= 3 Manta completions in a 1 ms frame, or > 20 in 10 ms) |
| H1 | Steady traffic on two FS devices at once through the single TT | 23tv: two devices at 100/s each stormed in under 1 s with no motion; one device alone, up to 500/s, never did | the idle daemon (10/s per device) and run 38 (about 28 cycles/s) were clean: needs rate and concurrency together | E1 (concurrent loops) storms, E1b (each alone) clean |
| H3 | Electrical: the stall disturbs the hub (its 3.3 V rail, ground, the D+/D- pair to the CM socket on the same PCB) | only stall moves stormed with the daemon; every FS device and the HS hub failed at once; the 5 V check was not of the hub rail at the stall | 23tv stormed without any motion | E4 (plain homing: stalls, light traffic) storms while E3 (no stall, full traffic) is clean; the usbmon timeline shows quiet traffic at the error; a scope on `HUB_3.3V` at a stall (bench) |
| H4 | Host side: dwc2 (8 host channels, buffer DMA, split phases handled in its interrupt, no FIQ) misses split timing under interrupt load; the daemon's wait loop polls every 0.5 ms without RT priority | dwc2 is known to be weak on splits through a TT (general knowledge, not measured here) | load average 0.00-0.03; an interrupt preempts user threads | dwc2 interrupt rate (`/proc/interrupts`), NAK/NYET/frame-overrun counts per second from the tracer, rising before the first error |
| H5 | Device side: the Manta sends a malformed IN packet under motion load (the OTG core's TX FIFO, the motion interrupt) | run 2's errors were mostly on 9052 (Manta data IN) | run 1 began on the CAN adapter's OUT; whether the OTG core can start an IN packet before it is whole in the FIFO depends on its threshold setting (not checked) | the first error in usbmon is on the Manta's bulk IN while nothing else is in flight; xacterr only on its channel |

H1 and H2 are both "our traffic". Slice 1 below acts on both and costs
little. H3 needs a hardware remedy, not ours. H4 and H5 are mechanisms the
capture can show inside H1/H2.

Not candidates: the CDC notification endpoint is polled every 255 ms
whatever runs (constant, also at idle), and DTR churn does not occur
under the daemon. The capture still counts both, to confirm.

## Measurement procedure (slice 0, hwtest 301)

Run by the coordinator over ssh with the user present. The motion runs need the user;
E1 needs only their consent, because it is expected to reset the hub.

**What bigfoot offers** (read 2026-12-07, kernel 6.12.119+rpt-rpi-2712):
`usbmon` is a module (`CONFIG_USB_MON=m`, not loaded); dwc2 is built in
(`1000480000.usb`, debugfs `/sys/kernel/debug/usb/1000480000.usb/` with
`state`, `regdump`, `params`, `hw_params`: 8 host channels, buffer DMA,
`nperio_tx_q_depth` 4). **No dynamic debug** (`CONFIG_DYNAMIC_DEBUG` not set),
so usbcore's `dev_dbg` lines are not available. The function tracer and
kprobe events are (`dwc2_hc_xacterr_intr`, `dwc2_hc_nak_intr`,
`dwc2_hc_nyet_intr`, `dwc2_hc_frmovrun_intr`, `usb_hub_clear_tt_buffer`,
`hub_tt_work`, `hub_port_reset` in `available_filter_functions`). sudo works
non-interactively for the user. No dwc2 trace events.

**Recording** (`scripts/usb-capture.sh`, run on bigfoot):
The function tracer needs dwc2 (the CM5); on another host controller (the Sovol's EHCI/OHCI) the script finds no dwc2_* filter function and skips the tracer (the usb-core functions exist on every host, so they alone do not start it), saying so in `ftrace-skipped.txt`; usbmon, dmesg and the irq sampler still run.

```sh
scp scripts/usb-capture.sh bigfoot:kiseki/
ssh bigfoot 'bash ~/kiseki/usb-capture.sh start'      # prints the run dir ~/kiseki/usbcap-<time>
ssh bigfoot 'bash ~/kiseki/usb-capture.sh mark E0-idle'
# ... each phase: mark first, then run it ...
ssh bigfoot 'bash ~/kiseki/usb-capture.sh stop'       # stops every recorder, restores the tracer, lists leftovers
scp -r bigfoot:kiseki/usbcap-<time> ~/proj/kiseki-docs/bench-results/g0ot-usb-1/
```

It records:

- usbmon text for bus 1 (`usbmon/1u`, 32 data bytes per event) and usbmon's
  own counters (`1s`) at start and stop, so events dropped by a slow reader
  show;
- `dmesg -w -T`;
- the function tracer on the dwc2 channel interrupt kinds and the hub's TT
  clear and reset paths, with each `mark` also in the trace;
- `/proc/interrupts` (dwc2 line) and dwc2 `state` (host channels, queue heads)
  once a second, the last about 120 s kept.

A `mark` stores the latest usbmon timestamp with the label, so phases line up
without clock conversion. Device numbers change at every re-enumeration;
`devices.txt` has the ones at start. After a storm, read the new ones from
`dmesg.txt` for later phases.

Before E0, unplug the J-Link or keep probe-rs detached, so that the third FS
device's traffic is not on the TT; run 2 had RTT polling on it. If the
first idle minute shows more than 20 000 `dwc2_hc_nak_intr`/s, restart
the capture without it in the filter (counts from `/proc/interrupts` still show
the load).

**Phases**, in this order (mark each; about 1 h):

| mark | what | daemon | motion | answers |
|---|---|---|---|---|
| E0-idle | daemon idle, motors enabled, 5 min | yes | no | the baseline rates per endpoint |
| E1b-manta, E1b-can | one device alone: `for i in $(seq 120); do ./bin/kiseki-device --serial <manta by-id> clock; done` (each run 50 exchanges about 5 ms apart), then the same on `--can can0 --id trident-ebb36-7572` | stopped | no | one device at about 200/s: clean expected (23tv) |
| E1-both | both loops at once, 120 runs each | stopped | no | H1: 23tv's storm with today's images; the timeline before the first error |
| E3-tune-free | daemon, X and Y homed; 30 `STALLGUARD_TUNE` moves that end in free space (alternate `AXIS=X DISTANCE=100`, away from the homing end, and `AXIS=X DISTANCE=-100` back; a tune leaves X unhomed, so no plain move) | yes | yes, no stall | H2 vs H3: the full tune traffic (setup, re-sync, queuing, sampler, restore) without a stall |
| E4-home | 20 × `home x` and `home y` | yes | stalls, no sampler | H3: stalls with light traffic |
| E5-tune-end | the repeatability run as before: chained tune moves into the end, X then Y, up to 30 stalls | yes | yes | the original reproduction, captured |
| E6-print-air (optional) | a short print in air (Z high, extruder cold-extrusion override only if the user wants it, else XY only) | yes | yes | the print-rate stream on both devices (the bean's open question) |

On a storm: note the time, let the devices re-enumerate, check `identify`
on both (hwtest 296 behaviour), `recover`, mark the next phase and go on.
Daemon commands as in RESULTS-trident-sensorless-1.md "Commands for the
user's own runs". Stop the loops of E1 when the storm starts (they die on
their own).

**Analysis** (on the workstation):

```sh
python3 -I scripts/usbmon-summary.py <run>/usbmon.txt --marks <run>/marks.txt \
    --ftrace <run>/ftrace.txt --names 5=manta,3=can,4=jlink,2=hub --cdc 5 --gs 3
```

Per phase and endpoint it prints completions/s, bytes/s, completed lengths
(histogram, ZLPs), errors, gaps between completions, the densest 10 ms;
Kiseki message keys per direction (COBS-decoded from the captured bytes)
and gs_usb CAN ids; the share of 1 ms frames with two or more FS devices
active. Then the timeline of the 300 ms before the first error (a negative
status, or a CLEAR_TT_BUFFER request to the hub), and the tracer's
counts per phase with the first `xacterr`. Tested only on a synthetic capture
so far.

**Reading the result:**

| result | reading |
|---|---|
| E1-both storms, E1b clean | H1: concurrency across two FS devices; slice 1 lowers it, slice 4 (topology) removes it |
| E3 storms (no stall) | our traffic (H1/H2), not the stall; slice 1 |
| first error right after a burst (>= 3 Manta completions in one 1 ms frame, or a re-sync/retune/queue sequence) | H2; slice 1 (pacing) first |
| E4 storms while E3 is clean, the traffic quiet at the error | H3; a scope on `HUB_3.3V`/5 V at the stall (bench), hardware remedies; traffic changes will not help |
| nak/nyet/frmovrun rates or the dwc2 interrupt rate climb before the error | H4 (dwc2 under load): less traffic helps (slices 1-2); report upstream |
| first error on the Manta's bulk IN with nothing else in flight | H5: device side; capture the OTG registers at the next one (SWD, as in ksk-1kvk) |
| nothing storms in E1-E5 | not reproduced: run E5 longer and keep the capture for the next print sessions |

## Candidate changes, ranked

Ordered by what the evidence favours and what it costs. None is built
before slice 0.

| # | change | cost | confirmed by / ruled out by | safety |
|---|---|---|---|---|
| C1 | **Host: spread the bursts.** Clock re-sync samples at >= 5 ms instead of about 2 ms (`trigger::Device::sync_clock` callers, `ensure_clocks`); a per-link minimum spacing (PROPOSED 2 ms) between synchronous requests in register sequences (`retune_motor`, status reads) and the segment queuing of a triggered move | kiseki-host, kiseki-machine; about 100-150 lines with tests; homing setup and restore take about 50-150 ms longer; no wire change | confirmed: E3/E5 storms start in a burst, or E1-type load at a lower rate is clean. Ruled out: errors start in quiet stretches | the relay's priority queue (group stop and alive), `host/alive`, `halt` and fault handling are exempt; the triggered move's lead grows with the queuing time (it already scales with the round trip: `need` in `arm_and_move`); the IdleHook bound is unchanged |
| C2 | **Host: a lighter tune sampler.** One register read per sample: SG_RESULT, with TSTEP read every 4th sample or the at-speed window taken from the plan and the clock model; period 20 ms. 200 exchanges/s become 50-60 | kiseki-machine `stall.rs`, about 40 lines; fewer samples per tune (311 become about 80 at 150 mm and 40 mm/s, still far above `SG_MIN_SAMPLES` 10) | confirmed: E3 storms and the sampler is most of the Manta's traffic there | none: the stop is local on the Manta; the sampler only reads |
| C3 | **Fewer transfers per message, both directions, no wire change.** Device: `tx_loop` packs every datagram already queued into one transfer (frames back to back, 64-byte packets, short last packet) and pads a 64-multiple with one extra `0x00` instead of a ZLP (the decoder ignores empty frames). Host: `SerialTx` writes every datagram queued for the link in one `write()` (the relay's send lock already serialises writers) | fw `usb_link.rs` about 60 lines plus a host-testable packer in `kiseki-fw-support`; kiseki-link `serial.rs` and the relay's writer about 60 lines; the byte stream is unchanged, so the framing rule stays as written apart from the "zero-length last packet" sentence | confirmed: usbmon shows more than one completion per endpoint in a 1 ms frame while streaming or in bursts, or ZLPs. Little gain for one synchronous request at a time | no added latency: only what is already queued is merged, nothing waits for more; a Fault queued behind replies goes out in the same transfer |
| C4 | **Protocol batching** (wire change, `SCHEMA_HASH`): a multi-register read/write request, a segment-batch enqueue (`MAX_MESSAGE` 512 already allows it), SG_RESULT sampled on the device and sent in batches like `AccelBatch` | kiseki-proto, fw-core, firmware, kiseki-host, kiseki-sim; medium (several hundred lines); all images rebuilt | when C1-C3 are in and E5 still storms | the stop paths are unchanged; batching must keep each reply in request order (`LinkCtx::ready`) |
| C5 | **Take the CAN adapter off the hub's TT.** (a) another host port without a TT, if the Manta V2.0 routes one (open: the CM5's xhci buses are present on bigfoot with nothing on them); (b) a USB-CAN gateway in the Manta's own firmware, so the toolhead goes over the Manta's USB (a new link mode, and the opposite of ksk-zpqc's "no bridging"); (c) SPI CAN on the CM5's GPIO (hardware) | (a) wiring only if it exists; (b) large; (c) hardware | confirmed: E1-both storms and E1b is clean (H1), and C1-C3 do not bring the rate down enough | (b) moves the toolhead's stop relay into the Manta: it needs its own design |
| C6 | Nothing for the notification endpoint (it is polled every 255 ms whatever runs and cannot be removed from CDC-ACM without leaving the plain tty), nor for DTR (no churn under the daemon) | none | usbmon counts on 0x81 (about 4/s) and on EP 0 | none |

If H3 holds, C1-C5 do not remove the cause. The remedies are then in the
wiring and the supply: the user's call.

### Safety interaction (every option)

- The sensorless stop is local: DIAG and both CoreXY motors are on the
  Manta. No USB transfer is on the stop path, so stall-stop latency does
  not change with any option here.
- A relayed stop (a probe on the EBB36 stopping Z on the Manta) goes host
  to Manta through the relay's priority writer. C1's pacing must not
  delay it, and the keepalive of a group (10 ms interval, 50 ms timeout)
  must not wait behind paced requests: they go through the priority queue,
  which C1 exempts.
- Lifelines: `host/alive` every 250 ms, under a quarter of the 1 s minimum
  host-loss timeout. Pacing adds at most a few ms per request, and the
  alives are exempt.
- During a storm (up to 8 s before the reset), requests time out (500 ms),
  and the host faults on the first lost device ("stopped answering"), as
  seen. A device behind the storming hub sees no session end until the
  reset. Queued segments still run, then the queue ends or the host-loss
  timer releases. That is today's behaviour, unchanged here. A faster
  device-side reaction would be its own design.
- C3 must not drop or reorder datagrams. Today's guarantees hold: replies in
  request order, a session end drops the rest. Merging more frames per OUT
  packet makes ksk-vcxh (a stale OUT packet across a bus reset reaching the
  next session) somewhat more likely to carry several old requests. Fix
  ksk-vcxh with or before C3.

## Behaviour on fault, stop, host loss, restart

None of C1-C3 changes a state machine. Faults and stops keep their paths:
a device Fault message is queued and sent as today, and under C3 it may
share a transfer. Host loss is unchanged (the device's host-loss timer;
USB session end at DTR drop, disconnect or bus reset). After a restart,
pacing and gathering are per link and start empty; C3's packer holds
nothing across a session end (its state is the current transfer only).

## Testing on the simulator (virtual time)

The simulator has no hub, so the tests pin our traffic shape, not the fault:

- A counting wrapper on the simulated links (datagrams per device per 1 ms
  and per 10 ms window, the longest run of back-to-back exchanges), used by
  e2e tests of a sensorless homing, a tune and a short print. Slice 1
  asserts budgets: for example no more than N requests in any 10 ms on a
  USB device outside the priority path, re-sync samples at least 5 ms
  apart, the tune sampler at most 60 exchanges/s. The budgets come from
  slice 0's numbers.
- Every existing recorded virtual-time result must stay the same except
  where pacing moves a timestamp; each such change is listed in the
  slice's handoff.
- C3: a host-testable packer in `kiseki-fw-support` (frames in, 64-byte
  packets out). Tests: the concatenated bytes equal today's frames in order,
  no ZLP, a short last packet, a frame that ends exactly on 64 gets the pad.
  `kiseki-link`: a gathered write equals the concatenation, and the
  decoder's output is unchanged. The e2e results stay identical because
  the byte stream is identical.

## Costs

| | slice 1 (C1+C2) | slice 2 (C3) |
|---|---|---|
| flash | none | under 0.5 KiB (estimate; EBB36 CAN image unaffected: USB only) |
| RAM | none on the device; host a few bytes per link | one 64-byte staging packet per USB link (estimate) |
| wire | unchanged (`SCHEMA_HASH` unchanged) | unchanged |
| CPU | host: negligible; homing setup and restore 50-150 ms longer | device: a copy per packet (64 B), negligible; host: fewer syscalls |
| transfers | tune: about 400 to about 120 per second on the Manta; bursts capped at the pacing rate | about one transfer per scheduling pass instead of one per datagram while streaming (UNMEASURED) |

## Staged build plan

| slice | what | crates | size | gate |
|---|---|---|---|---|
| 0 | measurement (hwtest 301) with `scripts/usb-capture.sh` and `scripts/usbmon-summary.py` (in this commit) | none | done (scripts) | run by the coordinator with the user |
| 1 | C1 + C2, sim traffic budgets | kiseki-host, kiseki-machine, test support in kiseki-sim | about 250 lines with tests | slice 0 points at traffic (E1 or E3 storms) |
| 2 | C3 (packer, padded end instead of ZLP, gathered host writes); ksk-vcxh first | fw/kiseki-fw-stm32, fw/kiseki-fw-support, kiseki-link, kiseki-host relay writer | about 200 lines with tests | slice 0 shows multi-transfer bursts or ZLPs; or ahead of the first Trident print |
| 3 | C4 (wire batching) | kiseki-proto, kiseki-fw-core, firmware, kiseki-host, kiseki-sim | medium | user decision, after slices 1-2 are measured |
| 4 | C5 (topology) | depends on the option | small to large | user decision, if H1 is confirmed and slices 1-2 are not enough |

After each slice: a hwtest re-running E3 and E5 (and E6) with the capture.
The comparison is the storm count and the per-phase rates.

## Older text this disagrees with

- `docs/protocol.md` "Stream framing" says the firmware ends a frame with a
  short **or zero-length** packet. C3 would replace the ZLP with a one-byte
  pad. Unchanged until slice 2 is decided; a pointer there names this doc.
- ksk-g0ot's "120 s of 10 ms polling" ruled out less than it says (see
  "Evidence"); the bean now says so.

## Open points

- ANSWERED (user): no other host USB port. Was: does the Manta M8P V2.0 route any CM5 USB port other than the one
  through the FE1.1S (bigfoot shows four xhci root hubs with nothing
  attached)? Needed for C5 (a).
- OPEN: the FE1.1S datasheet is not in `~/proj/kiseki-docs/`; its TT buffer
  count and its behaviour after a failed complete-split are unknown here.
- ANSWERED (user): yes, repeated sensorless homing with the candleLight on this hub worked. Was: did the
  previous stack run on this printer with the candleLight on this hub,
  and did it do repeated sensorless homing there? This is about the setup
  only; how it worked is not to be looked up.

## Answers (user, 2026-12-07)

- Previous stack: it ran on this printer with the candleLight on this hub
  and did repeated sensorless homing without trouble. There is no other
  host USB port, so topology option (a) does not exist.
- Decision 1: (a), reproduce E1-both on purpose.
- Decision 2: (a), the J-Link is unplugged for captures and printing; it
  will later move to the development machine instead of bigfoot (no RTT
  during captures).
- Decision 3: (a), slice 1 after the hwtest 301 measurements.
- Decision 8: (a), no real Trident print until E6 runs clean.
- Decisions 4 to 7: open until hwtest 301 has run.

## Decisions needed from the user

1. **Reproduce on purpose (E1-both)?** Options: (a) yes, with the daemon
   stopped and motors released, accepting one or more hub resets; (b) no,
   only the motion runs. Recommendation: (a). It is the fastest way to tell
   H1 from the rest, and 23tv did it once without harm. The Manta now comes
   back after a reset (hwtest 296).
2. **J-Link off the hub for the capture and for printing?** (a) unplugged
   unless debugging; (b) left in. Recommendation: (a). It is a third FS
   device on the single TT, and RTT polling is continuous.
3. **When to build slice 1 (host pacing and a lighter tune sampler)?** (a)
   after slice 0; (b) now, in parallel. Recommendation: (a). The pacing
   rate and the budgets should come from measured numbers, and one capture
   session is enough to get them.
4. **Slice 2 (coalescing, ZLP pad; no wire change)?** (a) build it after
   slice 1 if the capture shows multi-transfer bursts; (b) build it before
   the first Trident print regardless; (c) not now. Recommendation: (b). A
   print streams to both devices and is the heaviest two-device load; C3 is
   cheap and changes no wire type.
5. **Wire batching (C4: multi-register reads, segment batches, device-side
   SG sampling)?** (a) defer until slices 1-2 are measured; (b) plan it now.
   Recommendation: (a). It costs a schema change and every image, for a gain
   slices 1-2 may already give.
6. **Topology (C5) if H1 is confirmed and slices 1-2 are not enough:** (a)
   another host port, if the board has one; (b) a USB-CAN gateway in the
   Manta firmware; (c) SPI CAN on the CM5; (d) accept the risk. Recommendation:
   decide after slice 0 and the board check. (a) costs nothing if it
   exists; (b) is a large feature that reverses ksk-zpqc's "no bridging".
7. **If the capture points at H3 (electrical): a scope session** on the
   hub's 3.3 V and 5 V at a stall (bench agent, the user's scope). Options:
   (a) yes, when E4 storms with E3 clean; (b) no. Recommendation: (a).
   Traffic changes cannot fix a supply or ground problem.
8. **Trident printing before this is closed?** (a) no real print until E6
   (a print in air under capture) runs clean; (b) print and watch.
   Recommendation: (a). A storm ends a print the same way, and E6 is short.
