---
# ksk-rzgv
title: 'hwtest 255: Z babystep during a real first layer on the Ender 3'
status: todo
type: task
created_at: 2026-12-04T01:01:24Z
updated_at: 2026-12-04T01:01:24Z
parent: ksk-0juz
---

Implementation: ksk-d1rt (docs/gcode-offset-proposal.md). On the Ender 3 (SKR, Eddy USB), print a first-layer test; during the first layer send SET_GCODE_OFFSET Z_ADJUST=+-0.05 from the console, kiseki-cli offset and the web buttons. Pass: visible squish change within ~1 s of each command, M114 logical Z unchanged, offset kept after the job ends and across G28, job summary prints it.
