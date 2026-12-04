---
# ksk-8tv5
title: "hwtest 243: Eddy calibration from the web page on the Ender 3 (ksk-z7rn) (needs the user)"
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-jnvq
---

Hardware test 243 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 243" or "#243" mean this bean).

Implementation: ksk-z7rn

- **Energised:** as 239.
- [ ] **Closes:** slice 2 of `docs/eddy-calibration-daemon-proposal.md`
  (the `#/calibration` page) on hardware.
- **Prerequisites:** as 239 (tests 195 and 190 to 194 first); `web/dist`
  built (`cd web && npm ci && npm run build`).
- **Do:** `kiseki-printer --config configs/printers/ender3-skr-mini-eddy.kdl`;
  open `http://127.0.0.1:8780/#/calibration` (or the printer's address
  with `--listen` and `--allow-origin`); the page since ksk-nbu7 has
  three steps: step 1 "Move the sensor over the bed, then start" (Home X
  Y first if offered), "Start eddy sensor calibration"; step 2 the Z
  button grid (+0.05 to +25 and -0.05 to -25 mm): bring the nozzle just
  down to the bed with them, then "Confirm: the nozzle touches the bed";
  step 3 the calibration runs; then Home Z on the result. Also press
  Abort once in step 2 of a second run.
- **Speed:** each click runs at the force-move default speed, 5 mm/s (DECIDED
  2026-12-02), capped by Z's limits; the small steps near the bed stay
  slow, a 25 mm click takes about 5 s.
- **Expected:** each click is one Z move of its distance (several quick
  clicks all run, in order); Confirm stays grey until the moves sent have
  finished; the sweep's progress advances; the result shows points,
  range, RMS, largest residual and the file; Home Z succeeds at once;
  Abort returns the page to step 1 with the reason.
