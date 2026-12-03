---
# ksk-wwy2
title: "hwtest 034: Link-delay asymmetry between the USB and the CAN path"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-jnvq
---

Hardware test 34 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 34" or "#34" mean this bean).

Implementation: blt-yumy

- [ ] **Closes:** blt-yumy ("measured on hardware").
- **Needs:** the SKR on USB and the toolhead behind the USB-CAN adapter
  (or any two Kiseki devices), each with a spare output pin (SKR: header IO
  pin 1 = PD5, exposed as toggle pin 0 with `--config-node 'firmware { spare-pins "IO.1" }'`; on
  the toolhead a free pin exposed the same way, also index 0 when it is the
  only spare pin).
- **Equipment:** logic analyser only, one channel on each spare pin, common
  ground.
- **Do:**

  ```sh
  $DEVICE sync-toggle --a-serial $DEV --b-can can0 --pin-a 0 --pin-b 0 --count 50 --period-ms 200
  ```

  Each round re-syncs both clock models (round trips on each link) and
  schedules a toggle on both pins at the same host instant, converted to
  each device's ticks through its own model. Repeat idle and under load.
- **Observe:** for each of the 50 edge pairs, edge B - edge A.
- **Expected:** the scatter (standard deviation) is the clock-sync noise
  plus pin scheduling jitter (test 11; one device tick); it should lie
  inside the printed uncertainties. The **mean** is the systematic part:
  the difference between the two links' midpoint biases (each half that
  link's host->device minus device->host delay; see `docs/triggered-stops.md`,
  "Key idea"), which round trips cannot see and
  which goes straight into a relayed trigger's reference. Record mean and
  spread in blt-yumy; a mean well above the spread justifies a calibrated
  per-link offset (or hardware timestamps) as described there.
