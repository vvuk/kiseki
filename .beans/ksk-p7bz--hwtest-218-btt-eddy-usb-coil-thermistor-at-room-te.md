---
# ksk-p7bz
title: "hwtest 218: BTT Eddy USB: coil thermistor at room temperature"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-mchu
---

Hardware test 218 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 218" or "#218" mean this bean).

Implementation: none named by a bean id (see "Closes" below)

- [ ] Printer config with `temperature-sensor "coil" sensor="eddy:TH0" {
  sensor-type "ntc-100k-3950" }`: the reported temperature is within 3 °C
  of a room thermometer after 10 min unpowered-coil idle. A reading off
  by more (for example about 10 °C) points at another pull-up than the
  assumed 4.7 kOhm: measure it (power off, resistance from GPIO26's net to
  3.3 V) and fix `pullup-ohm` in the board file. Warming the coil board by
  hand raises the reading.

**Result 2026-12-02, second part (hardware session, Eddy USB on its own USB cable, not mounted, lying on the bench; SKR in the Ender 3 as `main`; `configs/printers/ender3-eddy-usb-hwtest.kdl`, branch eddy-usb-hw1):** coil 34.8..35.8 °C while the SKR's two thermistors in the same room read 23.5 and 24.4 °C: about 11 °C high, powered and running (not after 10 min unpowered). UNDECIDED between self-heating of the small board and another pull-up than 4.7 kOhm (the reading at a true 24 °C would fit about 7.7 kOhm): needs the resistance measurement or a reading right after a cold plug-in. Later the same session: the reading kept rising slowly (37.3..37.9 °C about 40 min after the first flash) and did not fall in 3 min with the probe left unconfigured (whether the LDC1612 still drove the coil then is not known: the session before had configured it). User (2026-12-02): the pull-up should be 4.7 kOhm and the coil, not the board, may be what warms; `pullup-ohm` stays 4700 until shown otherwise.
