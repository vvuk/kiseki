---
# ksk-ymwh
title: 'flash slice 2: own Katapult client over USB serial, USB path matching, read-back'
status: in-progress
type: task
priority: normal
created_at: 2026-12-02T05:27:17Z
updated_at: 2026-12-02T07:39:10Z
parent: ksk-qec4
---

docs/firmware-flash-proposal.md section 8. Design accepted by the user 2026-12-01.

## Required unit-test vectors (docs/katapult-interface.md, user-provided 2026-12-01)

- CRC-16/MCRF4XX of ASCII `123456789` = `0x6F91`.
- Wrong-variant tells that must NOT come out: `0x29B1` (CCITT-FALSE), `0x906E` (X.25).
- COMPLETE frame: `01 88 15 00 91 1B 99 03` (CRC of `15 00` = `0x1B91`).
- protocol.md examples: `01 88 f1 00 68 95 99 03`, `01 88 f2 00 00 bf 99 03`.
- Parser: length outside 8..128, bad start/end or CRC -> drop to next `0x01`, no reply; resend on NACK and on timeout.
- NACK rule (user statement 2026-12-01, `docs/katapult-interface.md` "NACK and resynchronisation"): the first bad frame gets one NACK, further bad frames get no reply until a valid frame was received, then the next bad frame is NACKed again; a corrupted length byte makes the bootloader wait for the wrong number of bytes (looks like no reply). The simulated Katapult must behave so, and tests must cover: one NACK then silence; a resend swallowed as the tail of a frame with a too-long length, accepted on a later resend; retry budget sized for it.
