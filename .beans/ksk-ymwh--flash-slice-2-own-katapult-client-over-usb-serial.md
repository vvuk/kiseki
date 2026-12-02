---
# ksk-ymwh
title: 'flash slice 2: own Katapult client over USB serial, USB path matching, read-back'
status: todo
type: task
created_at: 2026-12-02T05:27:17Z
updated_at: 2026-12-02T05:27:17Z
parent: ksk-qec4
---

docs/firmware-flash-proposal.md section 8. Design accepted by the user 2026-12-01.

## Required unit-test vectors (docs/katapult-interface.md, user-provided 2026-12-01)

- CRC-16/MCRF4XX of ASCII `123456789` = `0x6F91`.
- Wrong-variant tells that must NOT come out: `0x29B1` (CCITT-FALSE), `0x906E` (X.25).
- COMPLETE frame: `01 88 15 00 91 1B 99 03` (CRC of `15 00` = `0x1B91`).
- protocol.md examples: `01 88 f1 00 68 95 99 03`, `01 88 f2 00 00 bf 99 03`.
- Parser: length outside 8..128, bad start/end or CRC -> drop to next `0x01`, no reply; resend on NACK and on timeout.
