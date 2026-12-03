---
# ksk-ih46
title: Eddy probe calibration through the daemon (API, CLI client, web page)
status: in-progress
type: feature
created_at: 2026-12-02T20:39:34Z
updated_at: 2026-12-02T12:00:00Z
parent: ksk-a7ay
---

User request 2026-12-02: eddy calibration must be drivable through kiseki-daemon; in production it will be driven by a web page. Today `eddy-probe`, `eddy-probe-calibrate start|accept|abort|reset-jog` and `zjog` exist only in `kiseki-cli machine` (crates/kiseki-cli/src/machine_cmd.rs) over `Machine::eddy_probe_*` (crates/kiseki-machine).

- [x] design proposal with staged plan and user decisions (designer): docs/eddy-calibration-daemon-proposal.md; slices ksk-ffhm, ksk-z7rn
- [x] user decisions recorded in docs/decisions.md
- [x] slice 1: kiseki-api methods and state, daemon, `kiseki-cli --daemon` client, virtual-time tests
- [x] slice 2: web calibration page (ksk-z7rn)
- [x] review and fix round (safety-critical: blind Z jog)
- [x] hardware-test-queue entries (239-244)
- [ ] hardware tests 239-244 on the Ender 3 (needs the user; 239 needs the PLACEHOLDERs of ender3-eddy-hwtest.kdl filled first)
- [ ] user confirmation of the PROPOSED rows of slice 2 (confirmation kept per tab, "No" sends eddy.abort, the jog button set, result age) and of slice 1 (no other daemon-side refusals, `calibrating` sub-state)

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 239 (ksk-xdnq, todo)
- hwtest 240 (ksk-6vxs, todo)
- hwtest 241 (ksk-3e16, todo)
- hwtest 242 (ksk-7sz8, todo)
- hwtest 243 (ksk-8tv5, todo)
- hwtest 244 (ksk-8p78, todo)
