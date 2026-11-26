# Bullet

3D-printer control system: Linux host does all planning, microcontroller
devices execute. This workspace is the hardware-free protocol spike.

| crate | std? | contents |
|---|---|---|
| `bullet-proto` | no_std (`std` feature) | wire types, postcard-rpc endpoints/topics, `SCHEMA_HASH`, schema dump (`bullet-schema-dump` bin) |
| `bullet-motion-eval` | no_std | canonical integer cubic segment evaluator (forward differencing), shared by host and device |
| `bullet-link` | no_std (`std`, `socketcan` features) | `Link` trait, CAN framing codec, in-memory transports, SocketCAN frame I/O |
| `bullet-fw-core` | no_std, no alloc | HAL-independent device logic (dispatch, clock, pin schedule, segment queues, faults) |
| `bullet-sim` | std | fw-core on a thread with a simulated drifting clock (`bullet-sim` bin for SocketCAN) |
| `bullet-host` | std | client, clock estimation, credit-respecting streamer, bit-exact mirror, dynamic calls from schema file |
| `bullet-board` | std | board definition file loader: KDL v2 parse, `based-on` resolution, validation, board hash, reference lookup (`docs/board-definition.md`) |
| `bullet-cli` | std | `bullet-cli [--can IF] [--schema-dir DIR] identify\|clock\|stream\|halt\|clear-fault\|call <path> <json>`; `bullet-cli board check <file>` |

## Protocol behaviour (version 1)

* **Streams.** The first segment of a motion stream goes to
  `bullet/motion/start` with an absolute start tick; further segments go to
  `bullet/motion/enq`, and the last one to `bullet/motion/end` (or the start
  request carries `end: true`). An empty queue after the end segment is a
  clean stop: the end segment must leave a next per-tick delta of at most
  2^-12 µstep/tick (`END_D1_TOLERANCE`; the host helper
  `motion::decel_to_rest` builds such a segment), and the device drops that
  residual at the stop. An empty queue without the end flag is an underrun
  and an immediate `StopMotion` fault, even at rest. A start on an idle
  motor may use any sequence number and resets the sequence; a start sent
  to a busy motor is a plain `BadStart` rejection (no fault).
* **Streamer liveness.** Streaming requires the device clock model
  (`Streamer::new` takes it). The host predicts when the next ack/Credit is
  due from the queued motion and probes the position shortly after it fails
  to arrive. It infers completions from the probe, so a lost Credit costs
  one probe, not an underrun. A stream that stops early gives
  `StreamStopped`, one whose stream tick does not advance after its start
  gives `Stalled`, and an unresponsive device gives `Timeout`.
  `stall_timeout` overrides the derived stall timeout.
* **Halt vs. clear-fault.** `bullet/halt` stops motion and discards queues
  and scheduled toggles but leaves a latched fault latched;
  `bullet/fault/clear` re-arms the device and returns the cleared fault.
* **Credit.** Every enqueue reply carries the free slots and the (8-bit,
  wrapping) completed count. The `bullet/motion/credit` topic is only a
  wake-up: sent when half the queue came free since the last report, or when
  the motor stops. Queue depth must be 2..=127.
* **Message size** is a property of the link (255 bytes on the CAN framing).
  The device reports its receive limit in `Capabilities::max_message`; the
  host sends nothing larger than `min(link MTU, device limit)`. Every
  fixed-size message fits in 64 bytes (`MIN_LINK_MESSAGE`).
* **Fixed point.** The evaluator runs at a common Q.55 scale with 64-bit
  per-tick arithmetic; on the wire each term carries only the fractional
  bits its duration needs (`f1 = clamp(b+12, 16, 32)`, `f2 = clamp(2b+12,
  16, 55)`, `f3 = clamp(3b+12, 16, 55)`, `b = bitlen(duration)`; see the
  `bullet-motion-eval` crate docs for the error analysis). Positions are
  `i128` Q.55 microsteps.
* **Wire size** (measured averages, not guarantees). The e2e test planner
  (±0.8 µstep/tick, 20..60-tick segments) averages 13.96 bytes, 2.98 CAN
  frames per mid-stream segment (max 15 bytes, 3 frames); a printer-like
  profile (10 kHz motion tick, up to ±38.4 µstep/tick, 10..200-tick
  segments) averages 17.32 bytes, 3.00 frames (max 19 bytes, 3 frames). The
  worst case is 40 bytes, 6 frames. The enqueue reply always fits one
  frame. `cargo test -p bullet-host --test e2e wire_size_realistic --
  --nocapture` prints these.

Device firmware lives in `fw/`, a separate Cargo workspace (Embassy; first
board: SKR Mini E3 V3.0). See `fw/README.md` for building and flashing.

## Running

```sh
cargo test --workspace                       # all tests (vcan tests skip if vcan0 absent)
cargo test -p bullet-host --test e2e -- --nocapture   # end-to-end, prints measurements
cargo build --release --target thumbv6m-none-eabi \
    -p bullet-proto -p bullet-motion-eval -p bullet-link -p bullet-fw-core
cargo run -p bullet-proto --features std --bin bullet-schema-dump   # writes schema-out/
cargo run -p bullet-cli -- stream            # in-process simulated device
cargo run -p bullet-cli -- call bullet/motion/pos '{"motor":0}'
```

SocketCAN (optional, no root needed for the tests, which skip cleanly):

```sh
sudo ip link add dev vcan0 type vcan && sudo ip link set up vcan0
cargo test -p bullet-link --features socketcan
cargo run -p bullet-sim --features socketcan -- --can vcan0 &
cargo run -p bullet-cli --features socketcan -- --can vcan0 stream
```
