---
# ksk-h544
title: 'ADXL345: re-check the driver against the current datasheet revision'
status: todo
type: task
created_at: 2026-12-07T17:24:50Z
updated_at: 2026-12-07T17:24:50Z
parent: ksk-2xzs
---

Slice 5 was built against ADXL345 Rev. 0 only (the vendor site failed). Fetch the current revision into ~/proj/kiseki-docs/, check every row of docs/resonance-measurement-proposal.md 14.2 and kiseki_proto::adxl345 (a constant change there may change SCHEMA_HASH only if a wire type changes; the constants do not), and fill in rate tolerance, noise above 100 Hz and output beyond full scale.
