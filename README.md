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
| `bullet-cli` | std | `bullet-cli [--can IF] [--schema-dir DIR] identify\|clock\|stream\|halt\|clear-fault\|call <path> <json>` |

## Protocol behaviour (version 1)

* **Streams.** The first segment of a motion stream goes to
  `bullet/motion/start` with an absolute start tick; further segments go to
  `bullet/motion/enq`, and the last one to `bullet/motion/end` (or the start
  request carries `end: true`). An empty queue after the end segment is a
  clean stop (the end segment must finish at rest); an empty queue without
  it is an underrun and an immediate `StopMotion` fault, even at rest.
* **Halt vs. clear-fault.** `bullet/halt` stops motion and discards queues
  and scheduled toggles but leaves a latched fault latched;
  `bullet/fault/clear` re-arms the device and returns the cleared fault.
* **Credit.** Every enqueue reply carries the free slots and the (8-bit,
  wrapping) completed count. The `bullet/motion/credit` topic is only a
  wake-up: sent when half the queue came free since the last report, or when
  the motor stops. Queue depth is at most 127.
* **Message size** is a property of the link (255 bytes on the CAN framing).
  The device reports its receive limit in `Capabilities::max_message`; the
  host sends nothing larger than `min(link MTU, device limit)`. Every
  fixed-size message fits in 64 bytes (`MIN_LINK_MESSAGE`).
* **Fixed point.** The evaluator runs at a common Q.55 scale with 64-bit
  per-tick arithmetic; on the wire `d1` has 32 fractional bits and `d2`/`d3`
  get extra fractional bits only for long segments (see the
  `bullet-motion-eval` crate docs for the error analysis). Positions are
  `i128` Q.55 microsteps.
* A mid-stream segment averages 17.65 bytes (3 classic CAN frames); its
  reply fits one frame.

A `fw/` directory for board crates (first: SKR Mini E3 V3.0, Embassy, USB)
will sit beside `crates/` later.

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
