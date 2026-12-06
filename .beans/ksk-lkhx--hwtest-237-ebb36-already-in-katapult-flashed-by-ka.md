---
# ksk-lkhx
title: 'hwtest 237: EBB36 already in Katapult, flashed by `--katapult-uuid` (ksk-z91r) (needs the user)'
status: todo
type: task
priority: normal
created_at: 2026-12-02T12:00:00Z
updated_at: 2026-12-06T03:03:05Z
parent: ksk-wfyf
---

Hardware test 237 (moved verbatim from `docs/hardware-test-queue.md`, 2026-12-02; references like "test 237" or "#237" mean this bean).

Implementation: ksk-z91r

- **Energised:** as 236.
- [ ] **Closes:** on hardware, the explicit path for a board waiting in
  Katapult on CAN and the shared rule for an unchecked identity: without
  `--yes` and without a terminal it is refused with nothing sent; with a
  terminal it asks; with `--katapult-uuid` and `--yes` it does not ask.
- **Do:** power-cycle the EBB36 and double-press its reset within 0.5 s
  (Katapult waits); then

  ```sh
  cargo build-fw configs/printers/trident-octopus-ebb36.kdl --device tool --flash --print   # dry run first: read the plan, nothing is sent
  cargo build-fw configs/printers/trident-octopus-ebb36.kdl --device tool --flash          # with the user present; expect: not found, the waiting UUID listed
  cargo build-fw configs/printers/trident-octopus-ebb36.kdl --device tool --flash \
      --katapult-uuid <the UUID listed> < /dev/null                                         # expect: refused, no terminal
  cargo build-fw configs/printers/trident-octopus-ebb36.kdl --device tool --flash \
      --katapult-uuid <the UUID listed>                                                     # answer y
  ```

- **Expected:** step 1 `no Kiseki device with id \`trident-ebb36\` on can0
  ... Katapult nodes waiting without a node id: <uuid>`, exit 2. Step 2
  `the identity is not checked and there is no terminal to ask ... with
  --katapult-uuid <uuid> --yes`, exit 2, no frame on `0x200`. Step 3 the
  IDENTITY NOT CHECKED notice, the question, then as 236, exit 0.


## Observation 2026-12-05 (hwtest 268, ksk-yods)
Steps 1 and 3 seen in part: with the config's id not found and no terminal, the flash exited 2 with 'no Kiseki device with id `trident-ebb36` on can0 (found: none) ... (Katapult nodes waiting without a node id: 7572a3173ee8)'. With --katapult-uuid 7572a3173ee8 --yes (board mode, on toolhead 1, not the config's tool): the IDENTITY NOT CHECKED notice, no question, flashed and came back, exit 0. Step 2 (without --yes and without a terminal) and the question on a terminal were not run.
