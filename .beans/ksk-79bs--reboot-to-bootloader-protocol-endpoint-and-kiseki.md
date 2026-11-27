---
# ksk-79bs
title: Reboot-to-bootloader protocol endpoint and kiseki-cli command
status: todo
type: task
created_at: 2026-11-27T07:13:33Z
updated_at: 2026-11-27T07:13:33Z
---

User decision 2026-11-26: the 1200-baud-close trigger is accepted; also build the protocol endpoint now (safe state, then Katapult request + reset; refused/ignored for non-Katapult bootloader kinds as with the 1200-baud path) and a kiseki-cli command, so flashing does not depend on stty. Part of blt-0fv4; the magic CAN frame remains for the CAN firmware work.
