---
# ksk-x7kz
title: 'Binaries slice 4: kiseki-device crate (device commands out of kiseki-cli)'
status: completed
type: feature
priority: normal
created_at: 2026-12-03T18:23:26Z
updated_at: 2026-12-03T19:32:43Z
parent: ksk-jlr9
blocked_by:
    - ksk-i0jg
---

docs/binaries-proposal.md section 7, slice 4.

## Summary of Changes

New crate crates/kiseki-device (binary kiseki-device): bench.rs, devices_cmd.rs, can_open.rs moved unchanged; main.rs is the device half of the old kiseki-cli main (all device commands and link options). kiseki-cli keeps --daemon and --config unchanged; moved commands there print a one-line error naming kiseki-device, exit 64. ownership.rs runs the plain --serial refusals through kiseki-device. Docs, READMEs, AGENTS.md, bench agent file, hardware-test-queue ($DEVICE) and the procedures of open beans swapped to kiseki-device. See docs/binaries-proposal.md section 18.
