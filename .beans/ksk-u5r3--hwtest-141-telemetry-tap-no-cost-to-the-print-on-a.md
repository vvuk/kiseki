---
# ksk-u5r3
title: "hwtest 141: Telemetry tap: no cost to the print on a Raspberry Pi 5"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-esyi
---

Hardware test 141 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 141" or "#141" mean this bean).

Implementation: ksk-5pdk

- [ ] **Closes:** the claim of `docs/monitor.md` ("Cost and isolation")
  that the tap costs the print nothing measurable: one short machine-lock
  hold per 50 ms with a client, nothing without (bean ksk-5pdk).
- **Equipment:** the Trident with its Raspberry Pi 5 host, a real print of
  at least 20 minutes with dense small moves (e.g. a gyroid infill test).
- **Do:** print the same file (a gyroid infill test, `gyroid-20min.gcode`,
  or the scaled `configs/printers/test-print.gcode` repeated to 20 minutes) twice
  with the same config: (a) `print FILE` with **no `--telemetry` at all**;
  (b) `print FILE --telemetry` with `kiseki-monitor` attached over ssh for
  the whole print and a second one with `--web` and a browser tab open
  (also request `/history?from=0&to=100000` once mid-print). Compare the
  end-of-job lines "least queued motion ... below the guarantee" per
  device, and in (b) the monitor's `dropped` count; read the last
  snapshot's `tap.hold_max_us` (the monitor's `--record` file, last
  `snap` line); note the Pi's load (`top`) during both.
- **Expected:** least queued motion per device within 5 ms between (a) and
  (b), 0 s below the guarantee in both; no `dropped` snapshots in (b) over
  ssh on a LAN; `tap.hold_max_us` under 500 on the Pi 5; the tap thread
  well under 5 % of one core.
