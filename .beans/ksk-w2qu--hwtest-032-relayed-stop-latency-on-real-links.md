---
# ksk-w2qu
title: "hwtest 032: Relayed stop latency on real links"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-jnvq
---

Hardware test 32 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 32" or "#32" mean this bean).

Implementation: blt-omot, blt-c2gb

- [ ] **Closes:** blt-omot ("relayed path"), blt-c2gb ("hardware check").
- **Needs:** a second Kiseki device carrying the endstop: the CAN toolhead
  (EBB36 or similar) behind the USB-CAN adapter once its firmware exists, or
  a second board on USB. The SKR carries the motors (Z, or X for a bench
  test without the printer moving into anything).
- **Equipment:** logic analyser on the endstop signal at the sensor board
  and on the moving motor's STEP pin on the SKR (PB13 for X). A switch or a
  spare pin wired to the endstop to make the edge.
- **Do:** with the axis well away from its end, move towards the switch and
  close it by hand (or with a scheduled toggle on the sensor board's spare
  pin) mid-move:

  ```sh
  # sensor on CAN (kiseki-device built on Linux, SocketCAN built in; can0 up at 1 Mbit/s;
  # the toolhead is found by discovery: --sensor-id <its id>, or alone on the bus):
  $DEVICE home --sensor-can can0 --sensor-id <toolhead id> --motor-serial $DEV --motors 0 --input 0 --level low \
      --distance -8000 --speed 4000
  # or sensor on a second USB device:
  $DEVICE home --sensor-serial $DEV2 --motor-serial $DEV --motors 0 --input 0 --level low \
      --distance -8000 --speed 4000
  ```

  Run 10 times idle, 10 times with a CPU load on the host (`cargo build` in a
  loop, or `stress -c $(nproc)`), and 10 under load with `--rt-priority 50`
  (needs `CAP_SYS_NICE` or an rtprio limit; without it the CLI prints a note
  and runs normally).
- **Observe:** endstop edge -> last STEP edge on the analyser; the printed
  `stop latency` (from the trigger tick to the motor device's stop tick
  through both clock models), `host relay` (Triggered read -> stop written)
  and overshoot.
- **Expected:** outcome `Triggered`, stop cause `StopMessage`. Analyser
  latency = sensor sampling (<= 1 motion tick) + toolhead -> host (CAN frame
  + adapter USB polling, about 0.2 to 1 ms) + host relay (under 0.1 ms
  idle; on ptys it measured 0.03 to 0.12 ms) + host -> SKR (USB full-speed
  frame, about 1 ms) + one motion tick: about 1 to 3 ms. The printed
  latency matches the analyser within the printed reference uncertainty.
  Overshoot = latency x speed. Load should not add more than a few ms; with
  `--rt-priority` less. Record all three sets in blt-omot.
