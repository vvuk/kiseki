---
# ksk-i34q
title: 'hwtest 328: Sovol Zero main board: thermistor readings on ADC1 (TB on PC5, TC on PC4)'
status: todo
type: task
priority: normal
created_at: 2026-12-08T19:44:25Z
updated_at: 2026-12-08T22:11:20Z
parent: ksk-uxtd
blocked_by:
    - ksk-zxbe
    - ksk-eoig
---

Hardware test 328 (Sovol Zero main board). Implementation: ksk-dobv. Blocked by hwtest 325 and hwtest 326.

Closes: ADC1 comes up on the H750 on silicon revision V or Y (the BOOST field written for the revision recorded in 326; calibration and the configuration read-back pass), and the two board thermistors read plausibly with the board file's UNVERIFIED 4.7K pull-ups.

- [ ] **Do:** with the image of 324 and a printer config naming `main:TB` (bed) and `main:TC` (chamber) with the stock sensor types (bed: the stock config's own table, 100K at 25 C; chamber: EPCOS 100K B57560G104F), read both at room temperature; compare with what the stock firmware showed just before (323). Warm the bed thermistor by hand (no heating) and see it rise. Unplug TC: the reading goes to the open-circuit end and the host reports the fault.
- [ ] **Do (pull-up, independent of the stock firmware):** comparing with the stock readings cannot show a wrong pull-up (the stock firmware assumed the same 4.7K and the same table). So, at least one of: (a) power off, thermistor unplugged, measure the resistance from the thermistor pin (PC5 / PC4 side of the connector) to 3V3: the pull-up, 4.7K expected; or (b) with an independent thermometer on the bed plate (contact probe) and in the chamber air: at room temperature, and at one warm point (the bed at about 60 C under the stock firmware before switching, or under Kiseki only once this test has passed at room temperature), Kiseki's reading within 3 C of the thermometer. A reading colder than the thermometer is the overheating direction: then fix the board file's `pullup-ohm` before any heating.
- [ ] **Expected:** both within 2 C of the stock readings at room temperature, and the pull-up check above passes (4.7K within 5 %, or agreement with the thermometer); no ADC1 bring-up error. ADC1's bring-up cause is not visible to the host (bean ksk-1y34): readings are expected on revision V and on revision Y alike. Both channels stale with no other explanation means ADC1 did not come up: check the revision recorded in 326 (only a revision other than V or Y is refused by design; on V or Y it is a bug) and open a bug bean.


Only the bench board's silicon revision (V or Y) runs here; the other revision's BOOST path stays untested on hardware (covered by the fw-support unit test h750_boost_per_revision only).
