---
# ksk-qewa
title: 'Macros: confirm the modal-state rule (restore G90/G91, M82/M83 at macro end)'
status: completed
type: task
priority: normal
created_at: 2026-12-04T06:31:11Z
updated_at: 2026-12-04T20:14:04Z
parent: ksk-u9b3
---

Built in ksk-iimw as an ASSUMED default (RESTORE_MODES_DEFAULT, restore-modes=#false to opt out). Needs the user's decision (docs/extensions-proposal.md section 12, item 6). Flipping the default is one constant.



## Summary of Changes

User confirmed on 2026-12-04: the built default stands (modal state G90/G91 and M82/M83 restored at macro end, restore-modes=#false to opt out). No code change.
