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
- **Do:** `kiseki-daemon --config configs/printers/ender3-eddy-hwtest.kdl`;
  open `http://127.0.0.1:8780/#/calibration` (or the printer's address
  with `--listen` and `--allow-origin`); Check the probe, Enable motors,
  Home X Y, Start calibration, "Up 1 mm" (watch: the nozzle must go UP;
  answer "Did Z go up on the Up jog?": the Down buttons appear only after
  "Yes"; "No" would end the session without an emergency stop), lower with the Down buttons onto paper, "The paper
  just drags: accept", then Home Z on the result.
- **Expected:** one click moves once (buttons greyed until the answer and
  the reading are in); the budget line counts down; the sweep's progress
  advances; the result shows points, range, RMS, largest residual and the
  file; Home Z succeeds at once.
