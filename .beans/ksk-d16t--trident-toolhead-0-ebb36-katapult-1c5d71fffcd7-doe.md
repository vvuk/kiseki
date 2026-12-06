---
# ksk-d16t
title: Trident toolhead 0 (EBB36, Katapult 1c5d71fffcd7) does not answer the Katapult query after a reset double-tap
status: completed
type: bug
priority: normal
created_at: 2026-12-06T06:26:02Z
updated_at: 2026-12-06T06:59:38Z
parent: ksk-r7oy
---

Seen in hwtest 268 and hwtest 274 (ksk-afs2): after the user double-tapped toolhead 0's reset, the flash step's Katapult query on can0 (0x3F0 [0x00]) got no answer from 1c5d71fffcd7; toolhead 1 (7572a3173ee8) answers normally on the same bus. Raw: ~/proj/kiseki-docs/bench-results/RESULTS-hwtest-274.md (09-t0-find.txt). Possible causes, none checked: the double-tap did not enter Katapult on the old firmware (the user thinks a full power cycle is needed); Katapult already holds a node id (the query is answered only by nodes without one; the flash step never sends the bus-wide clear [0x12], by design); a wiring or termination problem on that toolhead. Next: power-cycle the printer, double-tap toolhead 0, run the find again (kiseki-fwbuild <config> --device tool --flash --elf ... </dev/null lists waiting nodes). If it still does not answer, decide whether the tool should offer an opt-in way to find a node that already has a node id.
- [x] power cycle + double-tap + find again (done 2026-12-05: still not found)
- [x] flash toolhead 0 and finish hwtest 274

## Result 2026-12-05 (bench, hwtest 274 session 2): power cycle + double-tap did NOT help

After the user's full power cycle, the find (kiseki-fwbuild --device tool --flash --elf ... </dev/null) refused both before and
after one double-tap of toolhead 0's reset: no Katapult node answers the query; devices --can can0 lists only trident-ebb36-7572.
can0 stayed ERROR-ACTIVE with every error counter 0. Raw: RESULTS-hwtest-274.md "Session 2" (12-b, 13-b).

Third failure (268, 274 x2). Causes still not distinguished: double-tap does not enter Katapult on this board; Katapult already
holds a node id (query ignored); toolhead 0 not on the bus (wiring/termination/power/bitrate). Suggested next, needs coordinator/user:
a passive frame log on can0 (candump) while the user resets toolhead 0, to see whether it sends anything at all; then decide on an
opt-in node-id clear/find in the tool, or a check of toolhead 0's wiring and Katapult build.

## Result 2026-12-05 (hwtest 274 session 3): resolved

Cause: Katapult on toolhead 0 had to be reflashed. The user reflashed it themselves; afterwards the node waited in Katapult, the find
listed 1c5d71fffcd7, and the flash with --katapult-uuid 1c5d71fffcd7 --yes succeeded (came back as trident-ebb36-1c5d). Raw:
RESULTS-hwtest-274.md "Session 3". No tool change needed.

## Summary of Changes

No code change. Toolhead 0's Katapult was reflashed by the user; it then answered the query and took the Kiseki image (ksk-afs2).
