# Kiseki

Kiseki is a new 3D-printer control stack written in Rust: firmware for the
printer's microcontroller boards plus a host program on a small Linux machine
(e.g. a Raspberry Pi). The host does all planning; the boards execute timed
motion and I/O. The feature baseline is Klipper/Kalico; the design and code
are new.

## Status

Early. Simple G-code files (a square, a cube) have printed on an Ender 3
without issues; not yet ready for general printing.

- Done: a hardware-free spike. Wire protocol, CAN framing, the device logic
  running in a simulator, clock synchronisation, and bit-exact motion
  streaming are implemented and tested on a PC.
- First hardware bring-up on an Ender 3 with a BTT SKR Mini E3 V3.0 board
  over USB: the firmware in `fw/` (Embassy) has been flashed and has run on
  the board (boot, USB, identify, clock exchange, motion-tick cost with
  drivers held off). Motion, homing, heating and simple prints have
  since run; `docs/dev/12-status.md` has the current account.
  See `fw/README.md` for building and flashing.
- Host machine, on the simulator only: printer config (KDL), bring-up from
  it, cartesian and CoreXY kinematics, a print-time queue with lookahead,
  homing, heaters, fans and the extruder, probing, Z tilt, bed mesh, slicer
  G-code and print jobs
  (`cargo run -p kiseki-printer -- --config configs/printers/ender3-skr-mini-test-fixture.kdl --sim run configs/printers/small-print.gcode`).
  One-shot simulator runs (`run FILE`, `exec LINE...`, `exec --file FILE --stats`) run
  in deterministic virtual time, much faster than real time; `--realtime`
  forces real time. A live monitor (`kiseki-cli monitor` in the terminal, the Monitor page in the
  web UI) shows a simulated print.
- The host daemon (`kiseki-printer`, `kiseki-cli`, a web control page)
  runs against real devices too: bring-up from the config, moves, heating,
  uploads, the client, console, TUI and web pages; `docs/user/06-running-kiseki.md`.
- Pressure advance and input shaping are implemented (simulator-tested;
  their hardware tests are still open). `docs/dev/12-status.md` is the
  current account.

## Build and test

Requires a recent stable Rust (1.90 or newer).

```sh
cargo test --workspace
```

Tests that need a virtual CAN interface skip themselves if `vcan0` is absent.

## Try it

The device tool starts a simulated device in-process when no CAN interface is given:

```sh
cargo run -p kiseki-device -- identify          # device info and schema check
cargo run -p kiseki-device -- clock             # estimate the device clock
cargo run -p kiseki-proto --features std --bin kiseki-schema-dump   # writes schema-out/
cargo run -p kiseki-device -- call kiseki/motion/pos '{"motor":0}'      # call by name via schema file
cargo run -p kiseki-device -- board check configs/boards/btt-skr-mini-e3-v3.0.board.kdl
```

Over a (virtual) CAN bus, with the simulator as a separate process:

```sh
sudo ip link add dev vcan0 type vcan && sudo ip link set up vcan0
cargo run -p kiseki-sim -- --can vcan0 &
cargo run -p kiseki-device -- --can vcan0 identify
```

Over a serial port (a USB CDC-ACM board, see `fw/README.md`), or the simulator
on a pty:

```sh
cargo run -p kiseki-sim --features serial -- --pty      # prints the pty path, e.g. /dev/pts/7
cargo run -p kiseki-device -- --serial /dev/pts/7 identify
cargo run -p kiseki-device -- --serial /dev/ttyACM0 clock  # a real board
```

## Documentation

Design and internals are in [`docs/`](docs/): start with
[`docs/overview.md`](docs/overview.md). The wire protocol is in
[`docs/protocol.md`](docs/protocol.md).

## Licence

Mozilla Public License 2.0 (MPL-2.0); see [`LICENSE`](LICENSE).
