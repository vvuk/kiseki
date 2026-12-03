---
# ksk-18st
title: 'RP2040 flash: the boot device''s access check can run before udev has applied the rule'
status: todo
type: bug
created_at: 2026-12-02T22:22:28Z
updated_at: 2026-12-02T12:00:00Z
---

Hardware session 2026-12-02 (Eddy USB, re-flash through the running image, rule installed with TAG uaccess): once in about ten flashes the tool stopped with 'the RP2040 boot device on USB 7-1.2 ... cannot be opened by this user: no udev rule gives access to it', exit 3, right after 'RP2040 boot device appeared'. The rule was installed and the node had the user's ACL when looked at seconds later; the same command with --usb-path then flashed. The check in `rpflow.rs` runs as soon as the device shows in sysfs, before udev has set the node's mode or ACL.

- [ ] Retry the access check for a short bounded time (for example 2 s) before refusing with the rule
- [ ] Test with a fake whose node becomes writable after a delay
- [ ] Hardware re-check: twenty re-flashes in a row

## Hardware tests (hwtest beans, 2026-12-02)

- hwtest 233 (ksk-674k, completed)
- hwtest 234 (ksk-de87, completed)
