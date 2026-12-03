---
# ksk-rsqz
title: "hwtest 104: Thermal drift observation (information only)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-jnvq
---

Hardware test 104 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 104" or "#104" mean this bean).

Implementation: ksk-azb8

- [ ] **Closes:** nothing: information only (temperature compensation is
  not wanted, user decision 2026-12-01; bean ksk-azb8 scrapped).
- **Do:** after calibrating cold, park the nozzle at Z 2 and log the probe
  height while the bed heats to 60 °C and stays there 20 min (hotend cold,
  then hot).
- **Expected:** a record of the apparent height drift against bed and
  hotend temperature; no pass/fail.
- **Also:** home Z cold and hot (bed 60 °C) and compare with a feeler at
  Z 0.2: the error the probe homing makes hot (expected up to about 1 mm,
  undetected and not compensated; docs/eddy-probe.md, "Temperature
  drift"). Optional; no heater is in the first-run config.
