---
# ksk-67fo
title: 'Exclusive device ownership: a second process''s failed bring-up halts a board a running print owns'
status: todo
type: bug
created_at: 2026-12-02T04:54:35Z
updated_at: 2026-12-02T04:54:35Z
---

Found in the delta review of ksk-qung (fix round 3eadd96e). Device ports are not opened exclusively: no TIOCEXCL or flock on the tty (crates/kiseki-link, kiseki-daemon), and CAN is a shared bus. A second process on the same board (another daemon, `kiseki-cli --config X machine` while the daemon prints) used to destroy a running print only if its own bring-up *succeeded* (configure releases the configured steppers). Since ksk-qung a bring-up that *fails* after pass 1 also halts every started device, clears pin schedules, switches heaters off and releases every motor the image has (`Started::make_safe`), and a failure is the likely outcome when two readers share a tty. Hazard: the print is killed, a belted Z drops onto the bed, the heaters go off mid print. This widens an existing ownership gap; it is not new in kind.

Safety-relevant: build with opus, review with opus.

Candidates (decide in a short design note first):
- advisory lock on the tty (TIOCEXCL, or flock on the device node) taken at open, held for the link's life; the second opener gets a clear "device in use by pid N" error before it sends anything.
- a lock file per device id in the daemon's data directory (covers CAN, where there is no per-device node); cooperative, so a debug CLI must take it too.
- a device-side session owner token: the host sends a random token with the first counted message; the device refuses halt/release/enable from another token until its timeout lapses. Needs a wire change (SCHEMA_HASH), so it is the heavy option.
- optionally narrow `make_safe` to the motors the config names plus any the device reports enabled (`GetPosition.enabled`), so a failed bring-up does less to a board it does not own.

Referenced from docs/daemon-proposal.md section 13 (safety row, residuals) and docs/protocol.md "Host-loss watchdog".
