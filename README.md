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
| `bullet-cli` | std | `bullet-cli [--can IF] [--schema-dir DIR] identify\|clock\|stream\|call <path> <json>` |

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
