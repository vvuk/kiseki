---
# ksk-afs2
title: 'hwtest 274: One chip-suffixed EBB36 image on both Trident toolheads, each back under its own id (ksk-mxnz) (needs the user)'
status: completed
type: task
priority: normal
created_at: 2026-12-06T05:46:30Z
updated_at: 2026-12-06T06:59:38Z
parent: ksk-r7oy
blocked_by:
    - ksk-dlhg
    - ksk-lkhx
    - ksk-oho7
---

Closes: the chip-suffixed device id on real boards (ksk-mxnz): one EBB36 image flashed to both Trident toolheads, each comes back under `trident-ebb36-<its chip suffix>`, bring-up finds toolhead 0.

Equipment: the Trident's two EBB36 V1.2 toolheads with Katapult (toolhead 0: Katapult CAN UUID `1c5d71fffcd7`; toolhead 1: `7572a3173ee8`), the CAN adapter as `can0` at 1 Mbit/s, the Manta running Kiseki (or not needed: the toolheads alone), host with `cargo build-fw` or the CM5 with `kiseki-fwbuild` and a prebuilt ELF.

Setup: `sudo ip link set can0 up type can bitrate 1000000`. Both toolheads on the bus, heaters off, drivers off. Read the current state of each board (`kiseki-device devices --can can0`, or Katapult's query if a board waits in Katapult).

Do:
1. `cargo build-fw configs/printers/trident-manta-ebb36.kdl --device tool --print`: note the build hash; `--print` lists `device-id "trident-ebb36"` and `device-id-suffix "chip"`.
2. `cargo build-fw btt-ebb36-v1.2 --board --config-node 'link "can" interface="can0" id="trident-ebb36-7572" id-suffix="chip"' --print`: the same build hash as step 1 (one image).
3. Toolhead 0: `cargo build-fw configs/printers/trident-manta-ebb36.kdl --device tool --flash --print` (the `device id` line), then the same with `--flash` (a board running Kiseki under another id: add `previous-id=` to the config for the run, or flash it from Katapult with `--katapult-uuid 1c5d71fffcd7 --yes`). Expected: comes back as `trident-ebb36-1c5d` with the step 1 hash.
4. Wrong board refused: `cargo build-fw configs/printers/trident-manta-ebb36.kdl --device tool --flash --katapult-uuid 7572a3173ee8 --print` must fail with "wrong board for device `tool`" (nothing touched).
5. Toolhead 1 with the same image: the board-mode command of step 2 with `--flash` (from Katapult: `--katapult-uuid 7572a3173ee8 --yes`). Expected: comes back as `trident-ebb36-7572`, same build hash.
6. `kiseki-device devices --can can0`: both `trident-ebb36-1c5d` and `trident-ebb36-7572` listed; `kiseki-device --can can0 --id trident-ebb36-1c5d identify` prints `Katapult CAN UUID 1c5d71fffcd7 (chip suffix 1c5d)`.
7. `kiseki-printer check` / bring-up with the Trident config: toolhead 0 found by `trident-ebb36-1c5d`; toolhead 1 noted as "not in the config; ignored".

Expected: as in each step; both boards run byte-identical images (same build hash in identify); the suffix equals the first 4 hex digits of each board's Katapult UUID.

Implementation: ksk-mxnz

## Result 2026-12-05 (bench, main 6b2e07c7): PARTIAL, toolhead 1 passes, toolhead 0 not flashed

Raw: `~/proj/kiseki-docs/bench-results/RESULTS-hwtest-274.md` and `hwtest-274/`. The image is the deployed
`fw/trident-manta-ebb36-tool.elf` (deploy wuqpysnk-6b2e07c7), build hash 0xdff0651322b01d1d, sha256 916d7716...fe41, 89,144 bytes.

- Steps 1-2: PASS. Config `--device tool --print` and board mode `link "can" interface="can0" id="trident-ebb36-7572" id-suffix="chip"` `--print`
  resolve the same options (device-id "trident-ebb36", device-id-suffix "chip") and hash 0xdff0651322b01d1d. Both local builds and the
  deployed ELF are byte-identical (same sha256).
- Step 3 (toolhead 0): NOT DONE. `--print` with `--katapult-uuid 1c5d71fffcd7` plans "comes back as `trident-ebb36-1c5d`". The user
  double-tapped its reset, but the find (no UUID, stdin closed) refused: "no Kiseki device with id `trident-ebb36-1c5d` on can0 (found:
  trident-ebb36-7572) ... (no Katapult node waits without a node id)". This matches hwtest 268. The user deferred it: a full power cycle
  is needed. Bug ksk-d16t.
- Step 4: PASS. `--katapult-uuid 7572a3173ee8 --print` for device tool gave exit 2, "wrong board for device `tool`: ... would come back as
  `trident-ebb36-7572`, not `trident-ebb36-1c5d`. Nothing was touched."
- Step 5: PASS. Board-mode flash of toolhead 1 (it ran Kiseki as `trident-ebb36-t1`, so the node also carried `previous-id="trident-ebb36-t1"`):
  the running image asked itself into Katapult (7572a3173ee8, node 128), 1393 blocks, 0 resends, 0 NACKs, read back ok, "came back as
  trident-ebb36-7572 on can0", hash 0xdff0651322b01d1d, 11.0 s, exit 0.
- Step 6: toolhead 1 only. `devices --can can0` lists one device, `trident-ebb36-7572` (hash dff0...). Identify prints `Katapult CAN UUID
  7572a3173ee8 (chip suffix 7572)`. 13 identify runs over 33 s, about 4 min after boot: no fault, no lock-out.
  can0 ERROR-ACTIVE. error-warn rose 0 -> 2 during the flash (no bus errors, error-passive or bus-off) and stayed at 2 during the watch.
- Step 7: `kiseki-printer --config configs/printers/trident-manta-ebb36.kdl check` exit 0 (tool = `trident-ebb36-1c5d`, hash dff0...).
  Bring-up was not run (not approved for this run).

Still open: steps 3 and 6 for toolhead 0 (two devices, one hash), and step 7 bring-up.

## Result 2026-12-05 session 2 (bench, deploy 6b2e07c7, beans on main f0c759bc): toolhead 0 still NOT FLASHED

After a full power cycle of the printer. Same deployed image (sha256 916d7716...fe41 confirmed on bigfoot, hash 0xdff0651322b01d1d).
Raw: RESULTS-hwtest-274.md "Session 2", hwtest-274/11-b..14-b.

- State before: can0 ERROR-ACTIVE, all error counters 0; devices --can can0 lists only trident-ebb36-7572.
- Find (no UUID, stdin closed) before and after one user double-tap of toolhead 0's reset: both exit 2, "no Kiseki device with id
  trident-ebb36-1c5d on can0 (found: trident-ebb36-7572) ... (no Katapult node waits without a node id)".
- Stopped per brief (one double-tap). No flash, no two-device identify, no check run this session.
- End: can0 ERROR-ACTIVE, error counters all 0, RX 236 / TX 108; toolhead 1 untouched as trident-ebb36-7572; Manta untouched.

Still open: steps 3 and 6 for toolhead 0, step 7 bring-up. Blocked on ksk-d16t.

## Result 2026-12-05 session 3 (bench, deploy 6b2e07c7, beans on main 76464d1b): PASS for toolhead 0

The user reflashed Katapult on toolhead 0; it then waited in Katapult. Raw: RESULTS-hwtest-274.md "Session 3", hwtest-274/15-c..19-c.

- Find listed the waiting node 1c5d71fffcd7 (expected). Plan with --katapult-uuid 1c5d71fffcd7 --print: exit 0, comes back as trident-ebb36-1c5d.
- Step 3: flash with --katapult-uuid 1c5d71fffcd7 --yes: CONNECT stm32g0b1xx, application 0x08002000 (board file offset=0x2000), block 64;
  0x08002000 erased before; 1393 blocks, 1 resend, 0 NACKs, read back ok; came back as trident-ebb36-1c5d, hash 0xdff0651322b01d1d, exit 0.
- Step 6: devices --can can0 lists trident-ebb36-7572 and trident-ebb36-1c5d, both hash dff0651322b01d1d. identify: 1c5d prints
  Katapult CAN UUID 1c5d71fffcd7 (chip suffix 1c5d), 7572 prints 7572a3173ee8 (chip suffix 7572). 28 identify runs over 35 s: no fault.
  can0 ERROR-ACTIVE, every error counter 0 before, after the flash, and after the watch.
- Step 7: kiseki-printer check exit 0 (tool = trident-ebb36-1c5d, hash dff0...). Bring-up not run (outside the brief).

## Summary of Changes

One chip-suffixed EBB36 image (build hash 0xdff0651322b01d1d, sha256 916d7716...fe41) runs on both Trident toolheads, which come back
as trident-ebb36-1c5d and trident-ebb36-7572; the suffixes match each board's Katapult UUID; wrong-board refusal checked (session 1);
config check finds the tool by trident-ebb36-1c5d. Bring-up with the Trident config was not run here (not approved); open for a later
Trident bring-up test.
