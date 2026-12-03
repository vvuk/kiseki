---
# ksk-vqjl
title: "hwtest 033: Sensor device unplugged mid-move"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-jnvq
blocked_by:
    - ksk-w2qu
---

Hardware test 33 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 33" or "#33" mean this bean).

Implementation: blt-c2gb

- [ ] **Closes:** blt-c2gb ("link loss on hardware").
- **Needs:** as test 32; axis far from its ends (the move must not reach
  anything when no stop comes).
- **Equipment:** logic analyser on the moving motor's STEP pin and, as the
  event marker, on the USB-CAN adapter's (or second board's) USB 5 V through
  a divider if the analyser is not 5 V tolerant.
- **Do:** start a long move that never triggers (switch open), then:
  (a) pull the USB-CAN adapter (or the second board's USB cable);
  (b) repeat, pulling the CAN cable at the toolhead instead (link silent,
  no error on the host).

  ```sh
  $DEVICE home --sensor-can can0 --sensor-id <toolhead id> --motor-serial $DEV --motors 0 --input 0 --level low \
      --distance -40000 --speed 4000
  ```

- **Expected:** (a) the host sees the link error, sends the group stop at
  once and `home` fails with `link: ...`; STEP stops within a few ms of the
  5 V edge. (b) no error on the host until the SKR's keepalive (50 ms
  default) stops the group; `home` reports `Fault(KeepaliveLost)` and the
  sensor device as unreachable; STEP stops within about 55 ms of the last
  keepalive (the analyser's CAN decoder on the adapter side shows the last
  `trigger/alive`). In both cases `$DEVICE --serial $DEV clear-fault` then
  works and the SKR moves normally again.

**Result 2026-12-02, third part (hardware session ksk-5ocr: SKR Mini E3 V3.0 in the Ender 3 as `main`, BTT Eddy USB mounted on the toolhead on its own USB cable, offset x=-40 y=-10; `configs/printers/ender3-eddy-usb-hwtest.kdl`; driven through `kiseki-daemon`, no real-time priority):** the Eddy USB (the sensor device) unplugged by hand during the stepped approach of `home z` from Z 25 at 5 mm/s: the machine faulted `homing z: device fault KeepaliveLost on Group(1) during the eddy probe approach (motion stopped)`, `main` connected, `eddy` `link lost (BrokenPipe)`; Z stayed energised. After replugging: `reconnect` brought both up and latched on the `KeepaliveLost` the SKR still held (cleared), `recover`, `enable`, `home x y` worked, the probe read again. Stop distance and latency not measured.
